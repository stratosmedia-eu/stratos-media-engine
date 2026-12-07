// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) 2012 James Almer
// Copyright (c) Stratos Contributors. Modified: ported the AST probe, header and codec tags to Rust (H263), 2026-11-01.
// Derived from: ffmpeg/libavformat/astdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/ast.c @ 1041abdc962f

//! The AST header (H263): what `ast_probe` and `ast_read_header` (`libavformat/astdec.c`, codec tags in `ast.c`) make of an
//! Audio Stream file. **Not wired** into `sme probe` yet.
//!
//! The file starts with the magic `STRM` (probe only). The header fields are big-endian: a size word at 4 (not read), the codec
//! tag at 8 (`0` is ADPCM AFC, `1` is 16-bit planar big-endian PCM, any other tag gives no codec), the bits per sample at 10
//! (must be 16), the channel count at 12, two bytes of padding, the sample rate at 16 (a positive 32-bit value) and the
//! duration in samples at 20. The header is 64 bytes; its packets (`BLCK` chunks) start at 64, read by the packet reader.
//!
//! Differences to the reader:
//! - The reader reads the header fields as zeros past the end of the file. This header needs the first 24 bytes, so a shorter
//!   file is malformed; the reader accepts some of them (a 20-byte file with a rate reads as duration 0).
//! - A bits-per-sample value other than 16 is [`Error::Unsupported`]: the reader asks for a sample and fails with
//!   "Invalid data", which SME cannot tell from a broken file yet.
//! - The reader's probe reads past the probe buffer as zeros (FFmpeg pads it); [`probe_score`] does the same.

use crate::malformed::{Error, Malformed, Result};

/// The magic: `STRM`, as the bytes are in the file (`ast_probe` checks it, `AV_RL32`).
const MAGIC: &[u8; 4] = b"STRM";
/// Bytes the header fields need: up to the duration word at 20 (the reader reads them in order).
const FIELDS_SIZE: usize = 24;
/// Offset of the first packet: the header is 64 bytes (`ast_read_header` skips 40 bytes after the duration).
pub const DATA_OFFSET: u64 = 64;
/// Probe score for a file with the magic and fields the probe does not like: `AVPROBE_SCORE_MAX / 8`.
pub const PROBE_WEAK: u8 = 12;
/// Probe score for a file with the magic and plausible fields: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_STRONG: u8 = 66;
/// Bits per sample the reader serves: 16.
const SERVED_DEPTH: u16 = 16;
/// The most channels the probe accepts (`> 256` is refused by the probe, not by the header).
const PROBE_MAX_CHANNELS: u16 = 256;
/// The longest sample rate the probe accepts: `8 * 48000`.
const PROBE_MAX_RATE: u32 = 8 * 48_000;

/// The AST header of a file, as the reader's `ast_read_header` gives it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AstHeader {
    /// The codec tag from the file (`0`, `1`, or any other value).
    pub codec_tag: u16,
    /// The FFmpeg codec name: `adpcm_afc` for tag 0, `pcm_s16be_planar` for tag 1, `None` for any other tag (the reader
    /// has no codec for it and returns the header anyway).
    pub codec_name: Option<&'static str>,
    /// Bits per sample: always 16.
    pub bits_per_sample: u16,
    /// Channel count, 1 to 65535 (the reader accepts any non-zero count).
    pub channels: u16,
    /// Sample rate in hertz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// Duration in samples, as the header says it (the reader does not check it).
    pub duration_samples: u32,
    /// Offset of the first packet: [`DATA_OFFSET`].
    pub data_offset: u64,
}

/// Reads a big-endian 16-bit word, or 0 past the end of `data` (the zero padding of the reader's probe buffer).
fn be16(data: &[u8], at: usize) -> u16 {
    match data.get(at..at + 2) {
        Some(&[a, b]) => u16::from_be_bytes([a, b]),
        _ => 0,
    }
}

/// Reads a big-endian 32-bit word, or 0 past the end of `data`.
fn be32(data: &[u8], at: usize) -> u32 {
    match data.get(at..at + 4) {
        Some(&[a, b, c, d]) => u32::from_be_bytes([a, b, c, d]),
        _ => 0,
    }
}

/// The probe score of `ast_probe`: 0 without the `STRM` magic, [`PROBE_WEAK`] when the depth, channel or rate fields
/// are not plausible, else [`PROBE_STRONG`].
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) != Some(MAGIC.as_slice()) {
        return 0;
    }
    let depth = be16(data, 10);
    let channels = be16(data, 12);
    let rate = be32(data, 16);
    if depth == 0 || channels == 0 || channels > PROBE_MAX_CHANNELS || rate == 0 || rate > PROBE_MAX_RATE {
        PROBE_WEAK
    } else {
        PROBE_STRONG
    }
}

/// Parses the AST header of a file. As the reader does, the magic is not checked here (only [`probe_score`] does).
///
/// # Errors
///
/// [`Error::Malformed`] when the file is shorter than 24 bytes, the channel count is zero, or the sample rate is zero or
/// not a positive 32-bit value. [`Error::Unsupported`] when the bits per sample are not 16.
pub fn parse(data: &[u8]) -> Result<AstHeader> {
    if data.len() < FIELDS_SIZE {
        return Err(Malformed::new(data.len() as u64, "AST header cut by the end of the file").into());
    }
    let codec_tag = be16(data, 8);
    let codec_name = match codec_tag {
        0 => Some("adpcm_afc"),
        1 => Some("pcm_s16be_planar"),
        _ => None,
    };
    let depth = be16(data, 10);
    if depth != SERVED_DEPTH {
        return Err(Error::Unsupported("AST depth other than 16 bits"));
    }
    let channels = be16(data, 12);
    if channels == 0 {
        return Err(Malformed::new(12, "AST channel count is zero").into());
    }
    // The reader keeps the rate in an `int` and refuses it when it is not positive.
    let sample_rate = be32(data, 16);
    if sample_rate == 0 || sample_rate > i32::MAX.unsigned_abs() {
        return Err(Malformed::new(16, "AST sample rate is not a positive 32-bit value").into());
    }

    Ok(AstHeader {
        codec_tag,
        codec_name,
        bits_per_sample: depth,
        channels,
        sample_rate,
        duration_samples: be32(data, 20),
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A 64-byte AST header with the given fields (the rest zero), as the reference muxer writes it.
    fn header(codec: u16, depth: u16, channels: u16, rate: u32, duration: u32) -> Vec<u8> {
        let mut out = b"STRM".to_vec();
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(&codec.to_be_bytes());
        out.extend_from_slice(&depth.to_be_bytes());
        out.extend_from_slice(&channels.to_be_bytes());
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&rate.to_be_bytes());
        out.extend_from_slice(&duration.to_be_bytes());
        out.resize(64, 0);
        out
    }

    #[test]
    fn pcm_planar_header_gives_the_reader_fields() {
        // ffprobe on `ffmpeg -f ast` output (mono, 48000 Hz, 0.5 s): codec_name=pcm_s16be_planar sample_rate=48000
        // channels=1 duration_ts=24000
        let parsed = parse(&header(1, 16, 1, 48_000, 24_000)).unwrap();
        assert_eq!(parsed.codec_tag, 1);
        assert_eq!(parsed.codec_name, Some("pcm_s16be_planar"));
        assert_eq!(parsed.bits_per_sample, 16);
        assert_eq!(parsed.channels, 1);
        assert_eq!(parsed.sample_rate, 48_000);
        assert_eq!(parsed.duration_samples, 24_000);
        assert_eq!(parsed.data_offset, 64);
    }

    #[test]
    fn adpcm_afc_and_unknown_tags_keep_the_codec_name_optional() {
        // ffprobe: codec_name=adpcm_afc for tag 0; codec_name=unknown for tag 2 (the header is read)
        assert_eq!(
            parse(&header(0, 16, 1, 48_000, 1)).unwrap().codec_name,
            Some("adpcm_afc")
        );
        assert_eq!(parse(&header(2, 16, 1, 48_000, 1)).unwrap().codec_name, None);
    }

    #[test]
    fn bad_fields_are_refused_like_the_reader() {
        // ffprobe: "Invalid data found when processing input" for depth 8, channels 0, rate 0 and rate 0x80000000
        assert!(matches!(parse(&header(1, 8, 1, 48_000, 1)), Err(Error::Unsupported(_))));
        assert!(matches!(parse(&header(1, 16, 0, 48_000, 1)), Err(Error::Malformed(_))));
        assert!(matches!(parse(&header(1, 16, 1, 0, 1)), Err(Error::Malformed(_))));
        assert!(matches!(
            parse(&header(1, 16, 1, 0x8000_0000, 1)),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn zero_duration_and_many_channels_are_kept() {
        // ffprobe: duration_ts=0 for the zero duration; channels=256 for 256 channels (the probe refuses them, not the header)
        assert_eq!(parse(&header(1, 16, 1, 48_000, 0)).unwrap().duration_samples, 0);
        assert_eq!(parse(&header(1, 16, 256, 48_000, 1)).unwrap().channels, 256);
    }

    #[test]
    fn file_shorter_than_the_fields_is_malformed() {
        let full = header(1, 16, 1, 48_000, 24_000);
        for end in 0..FIELDS_SIZE {
            assert!(
                matches!(parse(&full[..end]), Err(Error::Malformed(_))),
                "truncated at {end}"
            );
        }
        assert!(parse(&full[..FIELDS_SIZE]).is_ok());
    }

    #[test]
    fn probe_scores_follow_the_magic_and_the_fields() {
        assert_eq!(probe_score(&header(1, 16, 1, 48_000, 1)), PROBE_STRONG);
        assert_eq!(probe_score(&header(1, 0, 1, 48_000, 1)), PROBE_WEAK);
        assert_eq!(probe_score(&header(1, 16, 257, 48_000, 1)), PROBE_WEAK);
        assert_eq!(probe_score(&header(1, 16, 1, 384_001, 1)), PROBE_WEAK);
        assert_eq!(probe_score(b"STRM"), PROBE_WEAK);
        assert_eq!(probe_score(b"RIFF"), 0);
        assert_eq!(probe_score(b""), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
