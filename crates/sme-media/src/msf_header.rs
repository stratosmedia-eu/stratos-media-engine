// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2015 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Sony PS3 MSF probe and 64-byte header reader to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/msf.c @ 1041abdc962f

//! The Sony PS3 MSF header: what `msf_probe` and `msf_read_header` (`libavformat/msf.c`) make of a file.
//! **Not wired** into `sme probe` yet.
//!
//! An MSF file starts with `MSF`, then big-endian words: a value at 4 (the codec), the channel count at 8, a size at 12 and
//! the sample rate at 16. The stream starts at offset 0x40. The codec is 0 (`pcm_s16be`), 1 (`pcm_s16le`), 3 (`adpcm_psx`,
//! block align 16 per channel), 4, 5 or 6 (ATRAC3, block align 96, 152 or 192 per channel, with 14 bytes of extradata; 4 sets
//! joint stereo) or 7 (`mp3`). The packet size is the block align, or 1024 per channel when there is none (`msf_read_packet`).
//!
//! Differences to the reader: the reader reads the four words through `avio`, which gives zeros past the end of the file;
//! the same zeros are used here, so a short header fails the channel check. The reader's duration
//! (`av_get_audio_frame_duration2`) is not ported: the stored size is kept, and no duration is computed.

use crate::malformed::{Error, Malformed, Result};

/// Probe score when the codec is known: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// Probe score when the codec word is above 16: `AVPROBE_SCORE_MAX / 5`.
pub const PROBE_SCORE_UNKNOWN_CODEC: u8 = 20;
/// The magic at offset 0.
pub const MAGIC: &[u8; 3] = b"MSF";
/// Where the stream starts: the reader skips to 0x40 (`avio_skip(s->pb, 0x40 - avio_tell(s->pb))`).
pub const DATA_OFFSET: usize = 0x40;
/// Bytes of extradata of the ATRAC3 codecs (`ff_alloc_extradata(..., 14)`).
pub const ATRAC3_EXTRADATA_SIZE: usize = 14;
/// Channel count above which the reader refuses the header: `INT_MAX / 1024`.
const CHANNEL_LIMIT: u32 = i32::MAX as u32 / 1024;
/// Channel count above which the ATRAC3 codecs are refused: `UINT16_MAX / 2048`.
const ATRAC3_CHANNEL_LIMIT: u32 = u16::MAX as u32 / 2048;
/// Bytes per channel of one packet when the codec has no block align (`1024 * nb_channels`).
const DEFAULT_PACKET_PER_CHANNEL: u32 = 1024;

/// The codec the header names, with the name the reader gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MsfCodec {
    /// Codec 0: `pcm_s16be`.
    PcmS16Be,
    /// Codec 1: `pcm_s16le`.
    PcmS16Le,
    /// Codec 3: `adpcm_psx`.
    AdpcmPsx,
    /// Codecs 4, 5 and 6: `atrac3`.
    Atrac3,
    /// Codec 7: `mp3`.
    Mp3,
}

impl MsfCodec {
    /// The codec name as FFmpeg names it.
    pub const fn name(self) -> &'static str {
        match self {
            Self::PcmS16Be => "pcm_s16be",
            Self::PcmS16Le => "pcm_s16le",
            Self::AdpcmPsx => "adpcm_psx",
            Self::Atrac3 => "atrac3",
            Self::Mp3 => "mp3",
        }
    }
}

/// What the reader makes of an MSF header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MsfHeader {
    /// The codec.
    pub codec: MsfCodec,
    /// Channels, 1 to [`CHANNEL_LIMIT`] exclusive.
    pub channels: u32,
    /// The size word as stored (the reader uses it for the duration, which is not ported).
    pub size: u32,
    /// Sample rate in Hz, positive.
    pub sample_rate: u32,
    /// Block align, or 0 when the codec sets none.
    pub block_align: u32,
    /// The ATRAC3 extradata, when the codec has any.
    pub extradata: Option<[u8; ATRAC3_EXTRADATA_SIZE]>,
    /// Offset of the first byte of the stream: [`DATA_OFFSET`].
    pub data_offset: usize,
}

impl MsfHeader {
    /// The codec name, as [`MsfCodec::name`].
    pub fn codec_name(&self) -> &'static str {
        self.codec.name()
    }

    /// The size of a packet as `msf_read_packet` asks for it: the block align, or `1024 * channels` when there is none.
    pub fn packet_size(&self) -> u64 {
        if self.block_align != 0 {
            u64::from(self.block_align)
        } else {
            u64::from(DEFAULT_PACKET_PER_CHANNEL) * u64::from(self.channels)
        }
    }
}

/// Reads the big-endian word at `at`. A word past the end reads as zero, as the zero-padded probe buffer and the reader's
/// `avio` reads do.
fn be32(data: &[u8], at: usize) -> u32 {
    data.get(at..at + 4)
        .and_then(|b| b.try_into().ok())
        .map_or(0, u32::from_be_bytes)
}

/// The probe score: 0 unless the buffer starts with `MSF` and the words at 8 and 16 are not zero;
/// [`PROBE_SCORE_UNKNOWN_CODEC`] when the codec word at 4 is above 16, else [`PROBE_SCORE`].
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..3) != Some(&MAGIC[..]) {
        return 0;
    }
    if be32(data, 8) == 0 || be32(data, 16) == 0 {
        return 0;
    }
    if be32(data, 4) > 16 {
        PROBE_SCORE_UNKNOWN_CODEC
    } else {
        PROBE_SCORE
    }
}

/// The 14 bytes of ATRAC3 extradata the reader writes: version 1, the unknown size (`2048 * channels`), the joint-stereo
/// flags (1 for codec 4 only, written twice) and 1, all little-endian 16-bit words.
fn atrac3_extradata(unknown_size: u16, joint_stereo: u16) -> [u8; ATRAC3_EXTRADATA_SIZE] {
    let mut out = [0u8; ATRAC3_EXTRADATA_SIZE];
    out[0..2].copy_from_slice(&1u16.to_le_bytes());
    out[2..4].copy_from_slice(&unknown_size.to_le_bytes());
    out[6..8].copy_from_slice(&joint_stereo.to_le_bytes());
    out[8..10].copy_from_slice(&joint_stereo.to_le_bytes());
    out[10..12].copy_from_slice(&1u16.to_le_bytes());
    out
}

/// Parses the MSF header (`msf_read_header`).
///
/// # Errors
///
/// [`Malformed`] when the channel count is 0 or at least `INT_MAX / 1024`, when the sample rate is 0 or above `INT_MAX`,
/// or when an ATRAC3 header has more than 31 channels; [`Error::Unsupported`] for a codec the reader does not know.
pub fn parse(data: &[u8]) -> Result<MsfHeader> {
    let codec = be32(data, 4);
    let channels = be32(data, 8);
    if channels == 0 || channels >= CHANNEL_LIMIT {
        return Err(Malformed::new(8, "MSF channel count out of range").into());
    }
    let size = be32(data, 12);
    let sample_rate = be32(data, 16);
    if sample_rate == 0 || sample_rate > i32::MAX as u32 {
        return Err(Malformed::new(16, "MSF sample rate is not positive").into());
    }
    let (codec, block_align, extradata) = match codec {
        0 => (MsfCodec::PcmS16Be, 0, None),
        1 => (MsfCodec::PcmS16Le, 0, None),
        3 => (MsfCodec::AdpcmPsx, 16 * channels, None),
        4..=6 => {
            if channels > ATRAC3_CHANNEL_LIMIT {
                return Err(Malformed::new(8, "MSF ATRAC3 channel count too large").into());
            }
            let (per_channel, joint_stereo) = match codec {
                4 => (96, 1),
                5 => (152, 0),
                _ => (192, 0),
            };
            let unknown_size =
                u16::try_from(2048 * channels).map_err(|_| Malformed::new(8, "MSF ATRAC3 channel count too large"))?;
            (
                MsfCodec::Atrac3,
                per_channel * channels,
                Some(atrac3_extradata(unknown_size, joint_stereo)),
            )
        }
        7 => (MsfCodec::Mp3, 0, None),
        _ => return Err(Error::Unsupported("MSF codec")),
    };
    Ok(MsfHeader {
        codec,
        channels,
        size,
        sample_rate,
        block_align,
        extradata,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An MSF header with the given words, padded to 0x40 bytes.
    fn header(codec: u32, channels: u32, size: u32, rate: u32) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.push(0);
        out.extend_from_slice(&codec.to_be_bytes());
        out.extend_from_slice(&channels.to_be_bytes());
        out.extend_from_slice(&size.to_be_bytes());
        out.extend_from_slice(&rate.to_be_bytes());
        out.resize(DATA_OFFSET, 0);
        out
    }

    #[test]
    fn pcm_packets_match_the_reference() {
        // ffprobe -show_packets: mono s16be at 22050 has 1024-byte packets, stereo s16le at 44100 has 2048-byte packets
        let mono = parse(&header(0, 1, 0x400, 22_050)).unwrap();
        assert_eq!((mono.codec_name(), mono.packet_size()), ("pcm_s16be", 1024));
        let stereo = parse(&header(1, 2, 0x400, 44_100)).unwrap();
        assert_eq!((stereo.codec_name(), stereo.packet_size()), ("pcm_s16le", 2048));
    }

    #[test]
    fn adpcm_psx_block_align_matches_the_reference() {
        // ffprobe -show_packets: stereo adpcm_psx at 32000 has 512 packets of 32 bytes
        let parsed = parse(&header(3, 2, 0x400, 32_000)).unwrap();
        assert_eq!(parsed.codec_name(), "adpcm_psx");
        assert_eq!(parsed.packet_size(), 32);
    }

    #[test]
    fn atrac3_block_align_matches_the_reference() {
        // ffprobe -show_packets: stereo atrac3 codecs 4, 5, 6 have packets of 192, 304 and 384 bytes; extradata_size=14
        for (codec, expected, joint) in [(4u32, 192u64, 1u16), (5, 304, 0), (6, 384, 0)] {
            let parsed = parse(&header(codec, 2, 0x400, 44_100)).unwrap();
            assert_eq!(parsed.codec, MsfCodec::Atrac3);
            assert_eq!(parsed.packet_size(), expected, "codec {codec}");
            let extradata = parsed.extradata.unwrap();
            assert_eq!(extradata.len(), 14);
            assert_eq!(&extradata[6..8], &joint.to_le_bytes());
            assert_eq!(&extradata[8..10], &joint.to_le_bytes());
            assert_eq!(&extradata[2..4], &4096u16.to_le_bytes());
        }
    }

    #[test]
    fn mp3_and_unknown_codecs() {
        assert_eq!(parse(&header(7, 2, 0x400, 44_100)).unwrap().codec_name(), "mp3");
        assert!(matches!(
            parse(&header(9, 2, 0x400, 44_100)),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn invalid_fields_are_malformed() {
        assert!(parse(&header(1, 0, 0x400, 44_100)).is_err());
        assert!(parse(&header(1, CHANNEL_LIMIT, 0x400, 44_100)).is_err());
        assert!(parse(&header(1, 2, 0x400, 0)).is_err());
        assert!(parse(&header(1, 2, 0x400, 0x8000_0000)).is_err());
        assert!(parse(&header(4, 32, 0x400, 44_100)).is_err());
        assert!(parse(&header(4, 31, 0x400, 44_100)).is_ok());
        assert!(parse(&[]).is_err());
    }

    #[test]
    fn probe_scores_follow_the_reader() {
        assert_eq!(probe_score(&header(1, 2, 0x400, 44_100)), PROBE_SCORE);
        assert_eq!(probe_score(&header(17, 2, 0x400, 44_100)), PROBE_SCORE_UNKNOWN_CODEC);
        assert_eq!(probe_score(&header(1, 0, 0x400, 44_100)), 0);
        assert_eq!(probe_score(&header(1, 2, 0x400, 0)), 0);
        assert_eq!(probe_score(b"RIFF"), 0);
        assert_eq!(probe_score(&header(1, 2, 0x400, 44_100)[..19]), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..96)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
