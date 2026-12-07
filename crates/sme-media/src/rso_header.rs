// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard (original AU code)
// Copyright (c) 2010 Rafael Carre
// Copyright (c) Stratos Contributors. Modified: ported the RSO header and its codec tags to Rust (H262), 2026-11-01.
// Derived from: ffmpeg/libavformat/rsodec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/rso.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/rso.c @ 1041abdc962f

//! The RSO header (H262): what `rso_read_header` (`libavformat/rsodec.c`, codec tags in `rso.c`) makes of a Lego
//! Mindstorms `.rso` file. **Not wired** into `sme probe` yet.
//!
//! The file starts with an 8-byte header of four big-endian 16-bit words: the codec tag, the data size in bytes, the sample
//! rate and a play mode word (the reader reads it and ignores it). The samples follow at offset 8. The reader serves only tag
//! `0x0100`, unsigned 8-bit PCM: mono, one byte per sample, block align 1. The duration is the data size in samples. The
//! reader has no probe function; the file is found by its extension.
//!
//! Differences to the reader:
//! - A file shorter than 8 bytes is malformed. The reader reads the missing bytes as zeros from its I/O layer and goes on.
//! - A sample rate of 0 is returned as the file has it. The reader then ignores the time base and fails in the decoder
//!   (`Invalid sample rate: 0`); that check belongs to the caller, as the header itself is read fine.
//! - A data size larger than the file is kept as the header says it; the reader does not check it either.

use crate::malformed::{Error, Malformed, Result};

/// Size of the header in bytes (`RSO_HEADER_SIZE`, `rso.h`).
pub const HEADER_SIZE: usize = 8;
/// The codec tag of unsigned 8-bit PCM, the only tag the reader serves (`ff_codec_rso_tags`, `rso.c`).
const PCM_U8_TAG: u16 = 0x0100;
/// The IMA ADPCM tag: the reader names it and refuses it (`ADPCM in RSO`, not implemented).
const ADPCM_IMA_WAV_TAG: u16 = 0x0101;
/// Bits per sample of unsigned 8-bit PCM, the duration's divisor in the reader (`av_get_bits_per_sample`).
const BITS_PER_SAMPLE: u32 = 8;

/// The RSO header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct RsoHeader {
    /// The codec tag from the file (`0x0100`).
    pub codec_tag: u16,
    /// The FFmpeg codec name: always `pcm_u8`.
    pub codec_name: &'static str,
    /// Sample rate in hertz, as the file has it (0 is kept, see the module doc).
    pub sample_rate: u32,
    /// Channel count: always 1 (the reader's mono layout).
    pub channels: u32,
    /// Bits per sample: always 8.
    pub bits_per_sample: u32,
    /// Block align: always 1.
    pub block_align: u32,
    /// The data size from the header, in bytes.
    pub data_size: u16,
    /// The play mode word from the header; the reader ignores it (0 means "do not loop").
    pub play_mode: u16,
    /// Length in samples: the data size, one sample per byte.
    pub duration_samples: u64,
    /// Offset of the first sample: the header size.
    pub data_offset: u64,
}

/// Parses the RSO header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than [`HEADER_SIZE`] bytes. [`Error::Unsupported`] for the ADPCM tag
/// (`0x0101`, not implemented) and for any other tag, as the reader gives those no codec.
pub fn parse(data: &[u8]) -> Result<RsoHeader> {
    let bytes: [u8; HEADER_SIZE] = data
        .get(..HEADER_SIZE)
        .and_then(|head| head.try_into().ok())
        .ok_or_else(|| {
            Error::from(Malformed::new(
                data.len() as u64,
                "RSO header cut by the end of the file",
            ))
        })?;
    let [t0, t1, s0, s1, r0, r1, p0, p1] = bytes;

    let codec_tag = u16::from_be_bytes([t0, t1]);
    let codec_name = match codec_tag {
        PCM_U8_TAG => "pcm_u8",
        ADPCM_IMA_WAV_TAG => return Err(Error::Unsupported("ADPCM in RSO")),
        _ => return Err(Error::Unsupported("RSO codec tag without a codec")),
    };
    let data_size = u16::from_be_bytes([s0, s1]);

    Ok(RsoHeader {
        codec_tag,
        codec_name,
        sample_rate: u32::from(u16::from_be_bytes([r0, r1])),
        channels: 1,
        bits_per_sample: BITS_PER_SAMPLE,
        block_align: 1,
        data_size,
        play_mode: u16::from_be_bytes([p0, p1]),
        duration_samples: u64::from(data_size) * 8 / u64::from(BITS_PER_SAMPLE),
        data_offset: HEADER_SIZE as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pcm_u8_header_gives_the_reader_fields() {
        // ffprobe on the same bytes: codec_name=pcm_u8 sample_rate=8000 channels=1 duration_ts=4000 pos=8
        let header = parse(&[0x01, 0x00, 0x0f, 0xa0, 0x1f, 0x40, 0x00, 0x00]).unwrap();
        assert_eq!(header.codec_tag, 0x0100);
        assert_eq!(header.codec_name, "pcm_u8");
        assert_eq!(header.sample_rate, 8000);
        assert_eq!(header.channels, 1);
        assert_eq!(header.bits_per_sample, 8);
        assert_eq!(header.block_align, 1);
        assert_eq!(header.data_size, 4000);
        assert_eq!(header.play_mode, 0);
        assert_eq!(header.duration_samples, 4000);
        assert_eq!(header.data_offset, 8);
    }

    #[test]
    fn adpcm_and_unknown_tags_are_unsupported() {
        // ffprobe: "Not yet implemented in FFmpeg, patches welcome" for both
        let adpcm = [0x01, 0x01, 0x00, 0x10, 0x1f, 0x40, 0x00, 0x00];
        let unknown = [0x02, 0x00, 0x00, 0x10, 0x1f, 0x40, 0x00, 0x00];
        assert!(matches!(parse(&adpcm), Err(Error::Unsupported("ADPCM in RSO"))));
        assert!(matches!(parse(&unknown), Err(Error::Unsupported(_))));
    }

    #[test]
    fn header_cut_by_the_end_of_the_file_is_malformed() {
        let full = [0x01, 0x00, 0x00, 0x04, 0x1f, 0x40, 0x00, 0x00];
        for end in 0..HEADER_SIZE {
            match parse(&full[..end]) {
                Err(Error::Malformed(m)) => assert_eq!(m.offset, end as u64),
                other => panic!("truncated at {end} gave {other:?}"),
            }
        }
    }

    #[test]
    fn sample_rate_zero_and_data_size_past_the_file_are_kept() {
        // The reference reads both fine; it fails later, at the decoder (rate 0) or not at all (size).
        let zero_rate = parse(&[0x01, 0x00, 0x00, 0x04, 0x00, 0x00, 0x00, 0x00]).unwrap();
        assert_eq!(zero_rate.sample_rate, 0);
        let big = parse(&[0x01, 0x00, 0x10, 0x00, 0x1f, 0x40, 0x00, 0x00]).unwrap();
        assert_eq!(big.duration_samples, 4096);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = parse(&bytes);
        }
    }
}
