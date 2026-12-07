// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2020 Zane van Iperen (zane@zanevaniperen.com)
// Copyright (c) Stratos Contributors. Modified: ported the Ubisoft APM probe and header to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/apm.c @ 1041abdc962f

//! The Ubisoft APM header: what `apm_probe`, `apm_read_header` and `apm_parse_extradata` (`libavformat/apm.c`)
//! make of an APM file. **Not wired** into `sme probe` yet. The muxer is out of scope.
//!
//! The file starts with a 20-byte WAVEFORMATEX-like header: the tag `0x2000` (little-endian 16-bit), the channel count, the
//! sample rate, a bit rate the reader skips, the block align, the bits per coded sample (must be 4) and the size of the
//! extradata block (must be 80). The 80-byte block at offset 20 holds the magic `vs12`, the file size, the data size, two
//! unknown words, the decoder state (`has_saved` and six predictor/step/saved words, 28 bytes), seven unknown words and the
//! tag `DATA` at offset 96. The samples start at offset 100. The probe checks the tag, `vs12` at 20 and `DATA` at 96.
//!
//! The reader's function that splits the extradata is `apm_parse_extradata`; there is no `apm_parse_vs12`.
//!
//! Differences to the reader:
//! - A file shorter than 100 bytes is malformed (the reader's `ffio_read_size` fails on it too).
//! - A sample rate of 0 is returned as the file has it; the decoder refuses it later, as with the other headers.
//! - The reader's duration uses 32-bit unsigned arithmetic (`data_size * 2 / channels`); this uses `wrapping_mul` on `u32`
//!   to match it.

use crate::malformed::{Error, Malformed, Result};

/// The codec tag of the file: `0x2000` (`APM_TAG_CODEC`).
const TAG_CODEC: u16 = 0x2000;
/// The magic `vs12` as the bytes are in the file (`APM_TAG_VS12`).
const TAG_VS12: &[u8; 4] = b"vs12";
/// The tag `DATA` as the bytes are in the file (`APM_TAG_DATA`).
const TAG_DATA: &[u8; 4] = b"DATA";
/// Size of the file's fixed header before the extradata block (`APM_FILE_HEADER_SIZE`).
const FILE_HEADER_SIZE: usize = 20;
/// Size of the extradata block that follows the fixed header (`APM_FILE_EXTRADATA_SIZE`).
const FILE_EXTRADATA_SIZE: usize = 80;
/// Offset of the first sample: the fixed header plus the extradata block.
const DATA_OFFSET: u64 = (FILE_HEADER_SIZE + FILE_EXTRADATA_SIZE) as u64;
/// Size of the decoder state the reader keeps as extradata (`APM_EXTRADATA_SIZE`): the state words from `has_saved` on.
const EXTRADATA_SIZE: usize = 28;
/// Probe score: `AVPROBE_SCORE_MAX - 1`.
pub const PROBE_SCORE: u8 = 99;
/// Bits per coded sample the reader accepts (IMA APM is 4-bit).
const BITS_PER_CODED_SAMPLE: u16 = 4;
/// The largest sample rate the reader accepts: `INT_MAX / 8`.
const MAX_SAMPLE_RATE: u32 = i32::MAX.unsigned_abs() / 8;

/// The APM header of a file, as the reader's `apm_read_header` gives it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApmHeader {
    /// The FFmpeg codec name: always `adpcm_ima_apm`.
    pub codec_name: &'static str,
    /// Channel count: 1 or 2.
    pub channels: u16,
    /// Sample rate in hertz, as the file has it (0 is kept).
    pub sample_rate: u32,
    /// Block align from the file (the reader keeps it as it is).
    pub block_align: u16,
    /// Bits per coded sample: always 4.
    pub bits_per_coded_sample: u16,
    /// Bit rate: channels times sample rate times 4 (the reader's computed value, not the file's).
    pub bit_rate: u64,
    /// The data size from the extradata block, in bytes.
    pub data_size: u32,
    /// Duration in samples: `data_size * 2 / channels`, in 32-bit unsigned arithmetic like the reader.
    pub duration_samples: u32,
    /// The decoder state the reader keeps as extradata: `has_saved` and the six state words, little-endian (28 bytes).
    pub extradata: [u8; EXTRADATA_SIZE],
    /// Offset of the first sample: [`DATA_OFFSET`].
    pub data_offset: u64,
}

/// The little-endian 16-bit word at `at`, or 0 past the end of `data` (every caller checks the length first).
fn le16(data: &[u8], at: usize) -> u16 {
    match data.get(at..at + 2) {
        Some(&[a, b]) => u16::from_le_bytes([a, b]),
        _ => 0,
    }
}

/// The little-endian 32-bit word at `at`, or 0 past the end of `data` (every caller checks the length first).
fn le32(data: &[u8], at: usize) -> u32 {
    match data.get(at..at + 4) {
        Some(&[a, b, c, d]) => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

/// The probe score of `apm_probe`: [`PROBE_SCORE`] for the tag, `vs12` at 20 and `DATA` at 96; else 0. The probe needs
/// 100 bytes.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < DATA_OFFSET as usize {
        return 0;
    }
    let vs12 = data.get(20..24) == Some(TAG_VS12.as_slice());
    let data_tag = data.get(96..100) == Some(TAG_DATA.as_slice());
    if le16(data, 0) == TAG_CODEC && vs12 && data_tag {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the APM header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than 100 bytes, the tag is not `0x2000`, the bits per coded sample are not 4,
/// the extradata size is not 80, the sample rate is above `INT_MAX / 8`, the channel count is not 1 or 2, or the `vs12` or
/// `DATA` tags are missing. [`Error::Unsupported`] when the decoder state says samples were saved (`has_saved`).
pub fn parse(data: &[u8]) -> Result<ApmHeader> {
    if data.len() < DATA_OFFSET as usize {
        return Err(Malformed::new(data.len() as u64, "APM header cut by the end of the file").into());
    }
    if le16(data, 0) != TAG_CODEC {
        return Err(Malformed::new(0, "not an APM file").into());
    }
    let channels = le16(data, 2);
    let sample_rate = le32(data, 4);
    let block_align = le16(data, 12);
    let bits_per_coded_sample = le16(data, 14);
    if le32(data, 16) != FILE_EXTRADATA_SIZE as u32 {
        return Err(Malformed::new(16, "APM extradata size is not 80").into());
    }
    if sample_rate > MAX_SAMPLE_RATE {
        return Err(Malformed::new(4, "APM sample rate too large").into());
    }
    if bits_per_coded_sample != BITS_PER_CODED_SAMPLE {
        return Err(Malformed::new(14, "APM bits per coded sample is not 4").into());
    }
    if channels == 0 || channels > 2 {
        return Err(Malformed::new(2, "APM channel count is not 1 or 2").into());
    }

    // The extradata block at 20 (`apm_parse_extradata`): the `buf` offsets of the reader, plus 20.
    if data.get(20..24) != Some(TAG_VS12.as_slice()) || data.get(96..100) != Some(TAG_DATA.as_slice()) {
        return Err(Malformed::new(20, "APM vs12 or DATA tag missing").into());
    }
    let data_size = le32(data, 28);
    if le32(data, 40) != 0 {
        return Err(Error::Unsupported("APM saved samples"));
    }
    let extradata: [u8; EXTRADATA_SIZE] = data
        .get(40..40 + EXTRADATA_SIZE)
        .and_then(|state| state.try_into().ok())
        .ok_or_else(|| Error::from(Malformed::new(40, "APM decoder state cut by the end of the file")))?;

    Ok(ApmHeader {
        codec_name: "adpcm_ima_apm",
        channels,
        sample_rate,
        block_align,
        bits_per_coded_sample,
        bit_rate: u64::from(channels) * u64::from(sample_rate) * u64::from(bits_per_coded_sample),
        data_size,
        duration_samples: data_size.wrapping_mul(8 / u32::from(BITS_PER_CODED_SAMPLE)) / u32::from(channels),
        extradata,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 100-byte APM header with the given fields, followed by `samples` bytes of audio.
    fn file(channels: u16, rate: u32, data_size: u32, has_saved: u32, samples: usize) -> Vec<u8> {
        let mut out = TAG_CODEC.to_le_bytes().to_vec();
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&1024u16.to_le_bytes());
        out.extend_from_slice(&BITS_PER_CODED_SAMPLE.to_le_bytes());
        out.extend_from_slice(&80u32.to_le_bytes());
        out.extend_from_slice(TAG_VS12);
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(&data_size.to_le_bytes());
        out.extend_from_slice(&[0; 8]);
        out.extend_from_slice(&has_saved.to_le_bytes());
        out.extend_from_slice(&[0; 24]);
        out.extend_from_slice(&[0; 28]);
        out.extend_from_slice(TAG_DATA);
        out.extend(std::iter::repeat_n(0x77u8, samples));
        out
    }

    #[test]
    fn mono_header_gives_the_reader_fields() {
        // ffprobe -f apm: codec_name=adpcm_ima_apm sample_rate=22050 channels=1 bit_rate=88200 duration_ts=11026 pos=100
        let header = parse(&file(1, 22_050, 11_026 / 2, 0, 16)).unwrap();
        assert_eq!(header.codec_name, "adpcm_ima_apm");
        assert_eq!(header.bit_rate, 88_200);
        assert_eq!(header.duration_samples, 11_026 / 2 * 2);
        assert_eq!(header.bits_per_coded_sample, 4);
        assert_eq!(header.data_offset, 100);
    }

    #[test]
    fn stereo_duration_is_the_data_size_in_samples() {
        // ffprobe -f apm: channels=2 sample_rate=44100 duration_ts=13230 for data_size 13230
        let header = parse(&file(2, 44_100, 13_230, 0, 16)).unwrap();
        assert_eq!(header.duration_samples, 13_230);
        assert_eq!(header.bit_rate, 352_800);
    }

    #[test]
    fn saved_samples_are_unsupported_like_the_reader() {
        // The reference: "Not yet implemented in FFmpeg, patches welcome" for has_saved = 1.
        assert!(matches!(parse(&file(1, 22_050, 10, 1, 16)), Err(Error::Unsupported(_))));
    }

    #[test]
    fn zero_sample_rate_is_kept_like_the_reference_header() {
        assert_eq!(parse(&file(1, 0, 10, 0, 16)).unwrap().sample_rate, 0);
    }

    #[test]
    fn bad_fields_are_malformed_like_the_reference() {
        // The reference: "Invalid data found when processing input" for each of these
        let mut bits8 = file(1, 22_050, 10, 0, 16);
        bits8[14..16].copy_from_slice(&8u16.to_le_bytes());
        assert!(matches!(parse(&bits8), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(3, 22_050, 10, 0, 16)), Err(Error::Malformed(_))));
        assert!(matches!(parse(&file(0, 22_050, 10, 0, 16)), Err(Error::Malformed(_))));
        assert!(matches!(
            parse(&file(1, MAX_SAMPLE_RATE + 1, 10, 0, 16)),
            Err(Error::Malformed(_))
        ));
        let mut tag = file(1, 22_050, 10, 0, 16);
        tag[0] = 0x01;
        assert!(matches!(parse(&tag), Err(Error::Malformed(_))));
        let mut data = file(1, 22_050, 10, 0, 16);
        data[96..100].copy_from_slice(b"XXXX");
        assert!(matches!(parse(&data), Err(Error::Malformed(_))));
        let mut size = file(1, 22_050, 10, 0, 16);
        size[16..20].copy_from_slice(&81u32.to_le_bytes());
        assert!(matches!(parse(&size), Err(Error::Malformed(_))));
    }

    #[test]
    fn file_shorter_than_100_bytes_is_malformed() {
        let full = file(1, 22_050, 10, 0, 0);
        for end in 0..100 {
            assert!(
                matches!(parse(&full[..end]), Err(Error::Malformed(_))),
                "truncated at {end}"
            );
        }
    }

    #[test]
    fn probe_needs_the_tag_vs12_and_data() {
        assert_eq!(probe_score(&file(1, 22_050, 10, 0, 16)), PROBE_SCORE);
        let mut no_vs12 = file(1, 22_050, 10, 0, 16);
        no_vs12[20] = b'x';
        assert_eq!(probe_score(&no_vs12), 0);
        assert_eq!(probe_score(&file(1, 22_050, 10, 0, 16)[..99]), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..160)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
