// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2020 Zane van Iperen (zane@zanevaniperen.com)
// Copyright (c) Stratos Contributors. Modified: ported the LEGO Racers ALP probe and header to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/alp.c @ 1041abdc962f

//! The LEGO Racers ALP header: what `alp_probe` and `alp_read_header` (`libavformat/alp.c`) make of an `.alp`,
//! `.tun` or `.pcm` file. **Not wired** into `sme probe` yet. The muxer is out of scope.
//!
//! The header is 16 bytes, or 20 for the `.pcm` variant: the magic `ALP ` (4 bytes), the header size (8 or 12, little-endian),
//! the six bytes `ADPCM` and a NUL, one unknown byte, the channel count (1 or 2). The 12-byte variant adds a little-endian
//! sample rate. The `.tun` variant (header size 8) is always 22050 Hz. The audio is 4-bit IMA ADPCM (`adpcm_ima_alp`)
//! starting at `header_size + 8`.
//!
//! Differences to the reader:
//! - A header cut by the end of the file is malformed. The reader reads the missing bytes as zeros from its I/O layer.
//! - The probe reads past the end of its buffer as zeros (FFmpeg pads the buffer), so [`probe_score`] does the same.
//! - A sample rate of 0 is returned as the file has it; the decoder refuses it later (`Invalid sample rate: 0`), as with the
//!   RSO and AST headers.

use crate::malformed::{Error, Malformed, Result};

/// The magic `ALP `, as the bytes are in the file (`ALP_TAG`).
const MAGIC: &[u8; 4] = b"ALP ";
/// The codec name written after the magic: `ADPCM` and the NUL that `strncmp` stops at (six bytes).
const ADPCM_NAME: &[u8; 6] = b"ADPCM\0";
/// The header size of the `.tun` variant (no sample rate).
const TUN_HEADER_SIZE: u32 = 8;
/// The header size of the `.pcm` variant (with a sample rate).
const PCM_HEADER_SIZE: u32 = 12;
/// Bytes read before the sample rate: magic, header size, codec name, unknown byte and channel count.
const FIXED_SIZE: usize = 16;
/// Sample rate of the `.tun` variant (`hdr->sample_rate = 22050`).
const TUN_SAMPLE_RATE: u32 = 22_050;
/// The highest sample rate the reader accepts (`Sample Rate > 44100` is refused).
const MAX_SAMPLE_RATE: u32 = 44_100;
/// Probe score: `AVPROBE_SCORE_MAX - 1`.
pub const PROBE_SCORE: u8 = 99;
/// Bits per coded sample of IMA ADPCM for ALP (`par->bits_per_coded_sample = 4`).
const BITS_PER_CODED_SAMPLE: u32 = 4;

/// The ALP header of a file, as the reader's `alp_read_header` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AlpHeader {
    /// The header size from the file: 8 (`.tun`) or 12 (`.pcm`).
    pub header_size: u32,
    /// The unknown byte at 14 (the reader keeps it and ignores it).
    pub unknown: u8,
    /// Channel count: 1 or 2.
    pub channels: u8,
    /// Sample rate in hertz: 22050 for the `.tun` variant, else the value from the file (up to 44100; 0 is kept).
    pub sample_rate: u32,
    /// The FFmpeg codec name: always `adpcm_ima_alp`.
    pub codec_name: &'static str,
    /// Bits per coded sample: always 4.
    pub bits_per_coded_sample: u32,
    /// Block align: always 1.
    pub block_align: u32,
    /// Bit rate: channels times sample rate times 4.
    pub bit_rate: u64,
    /// Offset of the first sample: `header_size + 8`.
    pub data_offset: u64,
}

/// The byte at `at`, or 0 past the end of `data` (the zero padding of the reader's probe buffer).
fn byte_or_zero(data: &[u8], at: usize) -> u8 {
    data.get(at).copied().unwrap_or(0)
}

/// The probe score of `alp_probe`: [`PROBE_SCORE`] for the magic, a header size of 8 or 12 and the `ADPCM` name, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) != Some(MAGIC.as_slice()) {
        return 0;
    }
    let header_size = u32::from_le_bytes([
        byte_or_zero(data, 4),
        byte_or_zero(data, 5),
        byte_or_zero(data, 6),
        byte_or_zero(data, 7),
    ]);
    let name_ok = ADPCM_NAME
        .iter()
        .enumerate()
        .all(|(i, &want)| byte_or_zero(data, 8 + i) == want);
    if (header_size == TUN_HEADER_SIZE || header_size == PCM_HEADER_SIZE) && name_ok {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the ALP header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is cut before the header ends, the magic or the `ADPCM` name is wrong, the header size is
/// not 8 or 12, or the channel count is 0 or above 2. [`Error::Unsupported`] when the sample rate is above 44100 (the reader
/// asks for a sample).
pub fn parse(data: &[u8]) -> Result<AlpHeader> {
    let head: [u8; FIXED_SIZE] = data.get(..FIXED_SIZE).and_then(|h| h.try_into().ok()).ok_or_else(|| {
        Error::from(Malformed::new(
            data.len() as u64,
            "ALP header cut by the end of the file",
        ))
    })?;
    let [
        m0,
        m1,
        m2,
        m3,
        h0,
        h1,
        h2,
        h3,
        a0,
        a1,
        a2,
        a3,
        a4,
        a5,
        unknown,
        channels,
    ] = head;
    if [m0, m1, m2, m3] != *MAGIC {
        return Err(Malformed::new(0, "not an ALP file").into());
    }
    let header_size = u32::from_le_bytes([h0, h1, h2, h3]);
    if header_size != TUN_HEADER_SIZE && header_size != PCM_HEADER_SIZE {
        return Err(Malformed::new(4, "ALP header size is not 8 or 12").into());
    }
    if [a0, a1, a2, a3, a4, a5] != *ADPCM_NAME {
        return Err(Malformed::new(8, "ALP codec name is not ADPCM").into());
    }
    let sample_rate = if header_size == TUN_HEADER_SIZE {
        TUN_SAMPLE_RATE
    } else {
        let rate: [u8; 4] = data
            .get(FIXED_SIZE..FIXED_SIZE + 4)
            .and_then(|r| r.try_into().ok())
            .ok_or_else(|| {
                Error::from(Malformed::new(
                    FIXED_SIZE as u64,
                    "ALP sample rate cut by the end of the file",
                ))
            })?;
        u32::from_le_bytes(rate)
    };
    if sample_rate > MAX_SAMPLE_RATE {
        return Err(Error::Unsupported("ALP sample rate above 44100"));
    }
    if channels == 0 || channels > 2 {
        return Err(Malformed::new(15, "ALP channel count is not 1 or 2").into());
    }

    Ok(AlpHeader {
        header_size,
        unknown,
        channels,
        sample_rate,
        codec_name: "adpcm_ima_alp",
        bits_per_coded_sample: BITS_PER_CODED_SAMPLE,
        block_align: 1,
        bit_rate: u64::from(channels) * u64::from(sample_rate) * u64::from(BITS_PER_CODED_SAMPLE),
        data_offset: u64::from(header_size) + 8,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ALP header of the given header size, codec name and fields, followed by `body`.
    fn file(header_size: u32, name: &[u8; 6], channels: u8, rate: u32, body: &[u8]) -> Vec<u8> {
        let mut out = MAGIC.to_vec();
        out.extend_from_slice(&header_size.to_le_bytes());
        out.extend_from_slice(name);
        out.extend_from_slice(&[0, channels]);
        if header_size == PCM_HEADER_SIZE {
            out.extend_from_slice(&rate.to_le_bytes());
        }
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn tun_header_is_22050_hz_with_data_at_16() {
        // ffprobe -f alp on the .tun: codec_name=adpcm_ima_alp sample_rate=22050 channels=1 bit_rate=88200, pos=16
        let header = parse(&file(8, ADPCM_NAME, 1, 0, &[0; 8])).unwrap();
        assert_eq!(header.header_size, 8);
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.channels, 1);
        assert_eq!(header.codec_name, "adpcm_ima_alp");
        assert_eq!(header.bits_per_coded_sample, 4);
        assert_eq!(header.block_align, 1);
        assert_eq!(header.bit_rate, 88_200);
        assert_eq!(header.data_offset, 16);
    }

    #[test]
    fn pcm_header_reads_the_sample_rate_and_data_at_20() {
        // ffprobe -f alp on the .pcm: sample_rate=44100 channels=1 bit_rate=176400, pos=20
        let header = parse(&file(12, ADPCM_NAME, 1, 44_100, &[0; 8])).unwrap();
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.bit_rate, 176_400);
        assert_eq!(header.data_offset, 20);
        // ffprobe: channels=2 bit_rate=256000 at 32000 Hz
        let stereo = parse(&file(12, ADPCM_NAME, 2, 32_000, &[0; 8])).unwrap();
        assert_eq!(stereo.bit_rate, 256_000);
    }

    #[test]
    fn sample_rate_above_44100_is_unsupported_like_the_reader() {
        // The reference: "Not yet implemented in FFmpeg, patches welcome" for 48000 Hz.
        assert!(matches!(
            parse(&file(12, ADPCM_NAME, 1, 48_000, &[0; 8])),
            Err(Error::Unsupported(_))
        ));
    }

    #[test]
    fn zero_sample_rate_is_kept_like_the_reference_header() {
        // The reference accepts the header and fails in the decoder ("Invalid sample rate: 0").
        assert_eq!(parse(&file(12, ADPCM_NAME, 1, 0, &[0; 8])).unwrap().sample_rate, 0);
    }

    #[test]
    fn bad_channels_magic_size_and_name_are_malformed() {
        // The reference: "Invalid data found when processing input" for each of these
        assert!(matches!(
            parse(&file(8, ADPCM_NAME, 0, 0, &[0; 8])),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(8, ADPCM_NAME, 3, 0, &[0; 8])),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(9, ADPCM_NAME, 1, 0, &[0; 8])),
            Err(Error::Malformed(_))
        ));
        assert!(matches!(
            parse(&file(8, b"ADPCMx", 1, 0, &[0; 8])),
            Err(Error::Malformed(_))
        ));
        let mut magic = file(8, ADPCM_NAME, 1, 0, &[0; 8]);
        magic[3] = b'X';
        assert!(matches!(parse(&magic), Err(Error::Malformed(_))));
    }

    #[test]
    fn header_cut_by_the_end_of_the_file_is_malformed() {
        let tun = file(8, ADPCM_NAME, 1, 0, &[]);
        for end in 0..FIXED_SIZE {
            assert!(
                matches!(parse(&tun[..end]), Err(Error::Malformed(_))),
                "truncated at {end}"
            );
        }
        let pcm = file(12, ADPCM_NAME, 1, 44_100, &[]);
        for end in FIXED_SIZE..FIXED_SIZE + 4 {
            assert!(
                matches!(parse(&pcm[..end]), Err(Error::Malformed(_))),
                "truncated at {end}"
            );
        }
    }

    #[test]
    fn probe_needs_magic_size_and_name() {
        assert_eq!(probe_score(&file(8, ADPCM_NAME, 1, 0, &[])), PROBE_SCORE);
        assert_eq!(probe_score(&file(12, ADPCM_NAME, 2, 44_100, &[])), PROBE_SCORE);
        assert_eq!(probe_score(&file(9, ADPCM_NAME, 1, 0, &[])), 0);
        assert_eq!(probe_score(&file(8, b"ADPCMx", 1, 0, &[])), 0);
        assert_eq!(probe_score(b"ALP "), 0);
        assert_eq!(probe_score(b"RIFF"), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
