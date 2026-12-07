// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2013 James Almer
// Copyright (c) Stratos Contributors. Modified: ported the RSD probe and header reader to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/rsd.c @ 1041abdc962f

//! The RSD header: what `rsd_probe` and `rsd_read_header` (`libavformat/rsd.c`) make of a seekable file.
//! **Not wired** into `sme probe` yet.
//!
//! An RSD file starts with `RSD` and a version digit (2 to 6), then a four-byte codec tag, channels, bit depth, sample
//! rate and one unknown word. The data start is `0x800` unless the codec stores its own (version 2 IMA WAV, THP, PCM
//! before version 4). Per codec the reader sets the block align and the extradata (XMA2: 34 zero bytes; THP: a 32-byte
//! coefficient table per channel, 40 bytes apart from `0x1A4`; THP_LE: 32 bytes at offset 28).
//!
//! Durations ported: PCM (`(size - start) / 2 / channels`), THP (`(size - start) / (8 * channels) * 14`) and XMA2 (the
//! sample count stored after the start). **Not ported:** the ADPCM frame-duration rule for PSX, IMA RAD, IMA WAV and THP_LE
//! (`av_get_audio_frame_duration2`), so their duration is `None`.

use crate::malformed::{Error, Malformed, Result};

/// Probe score: `AVPROBE_SCORE_MAX / 8` for the sanity-check failures, `AVPROBE_SCORE_MAX` for a plausible header.
pub const PROBE_SCORE: u8 = 100;
/// The score for a buffer that starts like RSD but has an implausible channel or rate field.
pub const WEAK_PROBE_SCORE: u8 = 12;
/// Default data start when the codec does not store one (`start = 0x800` in `rsd_read_header`).
const DEFAULT_START: i32 = 0x800;
/// Offset of the THP coefficient tables.
const THP_TABLE_START: u64 = 0x1A4;
/// Bytes per THP coefficient table entry: 32 bytes of table and 8 bytes skipped.
const THP_TABLE_STRIDE: u64 = 40;
/// Bytes per channel of THP coefficient table.
const THP_TABLE_BYTES: usize = 32;
/// Bytes of THP_LE extradata after `start` (`ff_get_extradata(..., 32)`).
const THP_LE_EXTRA_BYTES: usize = 32;
/// Extradata length the reader allocates for XMA2.
const XMA2_EXTRA_BYTES: usize = 34;

/// What the reader makes of an RSD file's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RsdHeader {
    /// The version digit after `RSD` (2 to 6 for files the probe accepts).
    pub version: u8,
    /// FFprobe codec name for the four-byte tag.
    pub codec_name: &'static str,
    /// The four tag bytes, in file order.
    pub codec_tag: [u8; 4],
    /// Channel count, always positive.
    pub channels: u32,
    /// Sample rate in Hz, always positive.
    pub sample_rate: u32,
    /// Block align the reader sets for the codec (zero when the reader leaves it unset).
    pub block_align: u32,
    /// Bits per coded sample; only IMA WAV sets it (4), else zero.
    pub bits_per_coded_sample: u16,
    /// Offset of the first packet.
    pub data_offset: u64,
    /// Codec extradata the reader stores (XMA2 zeros, the THP or THP_LE tables); empty otherwise.
    pub extra_data: Vec<u8>,
    /// Duration in samples for PCM, THP and XMA2; `None` for the ADPCM codecs not ported yet, or when the data
    /// start lies beyond the file.
    pub duration_samples: Option<u64>,
}

fn read_u32(data: &[u8], at: u64) -> Option<u32> {
    let start = usize::try_from(at).ok()?;
    let bytes = data.get(start..start.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The reader's `int` view of a header word: a value above `INT_MAX` is negative there, and so refused.
fn signed(value: u32) -> i64 {
    i64::from(i32::try_from(value).unwrap_or(-1))
}

fn read_u32_be(data: &[u8], at: u64) -> Option<u32> {
    let start = usize::try_from(at).ok()?;
    let bytes = data.get(start..start.checked_add(4)?)?;
    Some(u32::from_be_bytes(bytes.try_into().ok()?))
}

fn read_bytes(data: &[u8], at: u64, len: usize) -> Option<&[u8]> {
    let start = usize::try_from(at).ok()?;
    data.get(start..start.checked_add(len)?)
}

/// The codec for a tag, from `rsd_tags` in `rsd.c`.
fn codec_for_tag(tag: &[u8]) -> Option<&'static str> {
    match tag {
        b"VAG " => Some("adpcm_psx"),
        b"GADP" => Some("adpcm_thp_le"),
        b"WADP" => Some("adpcm_thp"),
        b"RADP" => Some("adpcm_ima_rad"),
        b"XADP" => Some("adpcm_ima_wav"),
        b"PCMB" => Some("pcm_s16be"),
        b"PCM " => Some("pcm_s16le"),
        b"XMA " => Some("xma2"),
        _ => None,
    }
}

/// The probe score, as `rsd_probe`: `RSD` and a version digit 2 to 6, then plausible channel and rate fields.
///
/// A buffer shorter than 20 bytes scores 0 (the reader reads the fields from a padded probe buffer).
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..3) != Some(&b"RSD"[..]) {
        return 0;
    }
    let digit = data.get(3).map_or(-1, |&b| i32::from(b) - i32::from(b'0'));
    if !(2..=6).contains(&digit) {
        return 0;
    }
    let (Some(channels), Some(rate)) = (read_u32(data, 8), read_u32(data, 16)) else {
        return 0;
    };
    if channels > 256 || channels == 0 {
        return WEAK_PROBE_SCORE;
    }
    if rate > 8 * 48000 || rate == 0 {
        return WEAK_PROBE_SCORE;
    }
    PROBE_SCORE
}

/// Parses the RSD header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file does not start with `RSD`, a header field is cut by the end of the file, the codec tag
/// is unknown, the channel count is zero or above `i32::MAX / 36`, the sample rate is zero, the data start is negative (the
/// reader's `int`), or a THP or THP_LE table is cut by the end of the file. [`Error::Unsupported`] for the `OGG ` tag, which
/// FFmpeg does not decode either.
pub fn parse(data: &[u8]) -> Result<RsdHeader> {
    let len = data.len() as u64;
    let bad = |at: u64, why: &'static str| Error::from(Malformed::new(at.min(len), why));
    let field = |at: u64| read_u32(data, at).ok_or_else(|| bad(at, "RSD header cut by the end of the file"));
    if data.get(..3) != Some(&b"RSD"[..]) {
        return Err(bad(0, "not an RSD file"));
    }
    let version = data.get(3).map_or(0, |&b| b.wrapping_sub(b'0'));
    let tag: [u8; 4] = read_bytes(data, 4, 4)
        .and_then(|t| t.try_into().ok())
        .ok_or_else(|| bad(4, "RSD header cut by the end of the file"))?;
    let codec_name = match codec_for_tag(&tag) {
        Some(name) => name,
        None if tag == *b"OGG " => {
            return Err(Error::Unsupported("RSD codec tag OGG (not yet implemented in FFmpeg)"));
        }
        None => return Err(bad(4, "unknown RSD codec tag")),
    };
    let channels = field(8)?;
    if signed(channels) <= 0 || signed(channels) > i64::from(i32::MAX / 36) {
        return Err(bad(8, "RSD channel count out of range"));
    }
    let sample_rate = field(16)?;
    if sample_rate == 0 {
        return Err(bad(16, "RSD sample rate is zero"));
    }

    let mut start = i64::from(DEFAULT_START);
    let mut block_align = 0u32;
    let mut bits_per_coded_sample = 0u16;
    let mut extra_data = Vec::new();
    match codec_name {
        "xma2" => {
            block_align = 2048;
            extra_data = vec![0; XMA2_EXTRA_BYTES];
        }
        "adpcm_psx" => block_align = 16 * channels,
        "adpcm_ima_rad" => block_align = 20 * channels,
        "adpcm_ima_wav" => {
            if version == 2 {
                start = signed(field(24)?);
            }
            bits_per_coded_sample = 4;
            block_align = 36 * channels;
        }
        "adpcm_thp_le" => {
            start = signed(field(24)?);
            let table = read_bytes(data, 28, THP_LE_EXTRA_BYTES)
                .ok_or_else(|| bad(28, "RSD THP_LE extradata cut by the end of the file"))?;
            extra_data = table.to_vec();
        }
        "adpcm_thp" => {
            block_align = 8 * channels;
            for channel in 0..u64::from(channels) {
                let at = THP_TABLE_START + channel * THP_TABLE_STRIDE;
                let table = read_bytes(data, at, THP_TABLE_BYTES)
                    .ok_or_else(|| bad(at, "RSD THP coefficient table cut by the end of the file"))?;
                extra_data.extend_from_slice(table);
            }
        }
        "pcm_s16le" | "pcm_s16be" if version != 4 => start = signed(field(24)?),
        _ => {}
    }
    let data_offset = u64::try_from(start).map_err(|_| bad(24, "RSD data start is negative"))?;

    let duration_samples = match codec_name {
        "pcm_s16le" | "pcm_s16be" => size_after_start(len, data_offset).map(|size| size / 2 / u64::from(channels)),
        "adpcm_thp" => size_after_start(len, data_offset).map(|size| size / (8 * u64::from(channels)) * 14),
        "xma2" => {
            let a = read_u32_be(data, data_offset)
                .ok_or_else(|| bad(data_offset, "RSD XMA2 header cut by the end of the file"))?;
            let b = read_u32_be(data, data_offset + 4)
                .ok_or_else(|| bad(data_offset + 4, "RSD XMA2 header cut by the end of the file"))?;
            let at = data_offset + 8 + u64::from(a) + u64::from(b);
            let samples =
                read_u32_be(data, at).ok_or_else(|| bad(at, "RSD XMA2 sample count cut by the end of the file"))?;
            Some(u64::from(samples))
        }
        _ => None,
    };

    Ok(RsdHeader {
        version,
        codec_name,
        codec_tag: tag,
        channels,
        sample_rate,
        block_align,
        bits_per_coded_sample,
        data_offset,
        extra_data,
        duration_samples,
    })
}

/// The reader's `remaining >= start && remaining - start <= INT_MAX` guard, with `remaining` the file size.
fn size_after_start(len: u64, start: u64) -> Option<u64> {
    let size = len.checked_sub(start)?;
    (size <= u64::from(i32::MAX as u32)).then_some(size)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An RSD file: the header fields, the codec's own `start` word when `start_word` is set, and `body` bytes after
    /// `start`. The whole file is padded to `start` first.
    fn file(version: u8, tag: &[u8; 4], channels: u32, rate: u32, start_word: Option<u32>, body: &[u8]) -> Vec<u8> {
        let mut out = b"RSD".to_vec();
        out.push(b'0' + version);
        out.extend_from_slice(tag);
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        if let Some(word) = start_word {
            out.extend_from_slice(&word.to_le_bytes());
        }
        out.resize(0x800, 0);
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn probe_scores_as_the_reader() {
        assert_eq!(probe_score(&file(2, b"PCM ", 2, 44100, None, &[])), PROBE_SCORE);
        assert_eq!(probe_score(&file(7, b"PCM ", 2, 44100, None, &[])), 0);
        assert_eq!(probe_score(&file(2, b"PCM ", 0, 44100, None, &[])), WEAK_PROBE_SCORE);
        assert_eq!(probe_score(&file(2, b"PCM ", 2, 0, None, &[])), WEAK_PROBE_SCORE);
        assert_eq!(probe_score(b"RSD2"), 0);
    }

    #[test]
    fn pcm_version_two_reads_the_start_word() {
        // ffprobe: codec_name=pcm_s16le sample_rate=44100 channels=2 duration_ts=1024
        let bytes = file(2, b"PCM ", 2, 44100, Some(0x800), &[0u8; 4096]);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.codec_name, "pcm_s16le");
        assert_eq!(header.data_offset, 0x800);
        assert_eq!(header.duration_samples, Some(1024));
        assert!(header.extra_data.is_empty());
    }

    #[test]
    fn pcm_version_four_uses_the_default_start() {
        // ffprobe: codec_name=pcm_s16le sample_rate=22050 channels=1 duration_ts=4096
        let bytes = file(4, b"PCM ", 1, 22050, None, &[0u8; 8192]);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.data_offset, 0x800);
        assert_eq!(header.duration_samples, Some(4096));
    }

    #[test]
    fn big_endian_pcm_has_the_same_duration() {
        // ffprobe: codec_name=pcm_s16be sample_rate=48000 channels=2 duration_ts=1024
        let bytes = file(3, b"PCMB", 2, 48000, Some(0x800), &[0u8; 4096]);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.codec_name, "pcm_s16be");
        assert_eq!(header.duration_samples, Some(1024));
    }

    #[test]
    fn thp_collects_the_coefficient_tables_and_duration() {
        // ffprobe: codec_name=adpcm_thp channels=2 sample_rate=32000 duration_ts=2226
        let mut bytes = file(6, b"WADP", 2, 32000, None, &[]);
        bytes.resize(THP_TABLE_START as usize, 0);
        for channel in 0..2u8 {
            bytes.extend(std::iter::repeat_n(0x11 + channel, 32));
            bytes.extend(std::iter::repeat_n(0u8, 8));
        }
        bytes.resize(0x800 + 2548, 0);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.block_align, 16);
        assert_eq!(header.extra_data.len(), 64);
        assert_eq!(header.extra_data.get(32), Some(&0x12));
        assert_eq!(header.duration_samples, Some(2226));
    }

    #[test]
    fn thp_le_stores_a_32_byte_table_and_no_duration() {
        // ffprobe: codec_name=adpcm_thp_le channels=1 sample_rate=32000 (duration left to the ADPCM rule, not ported)
        let mut body = vec![0x07u8; 32];
        body.resize(4096, 0);
        let bytes = file(3, b"GADP", 1, 32000, Some(0x800), &body);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.extra_data.len(), 32);
        assert_eq!(header.duration_samples, None);
    }

    #[test]
    fn ima_wav_version_two_sets_four_bits_and_block_align() {
        // ffprobe: codec_name=adpcm_ima_wav channels=2 sample_rate=22050
        let bytes = file(2, b"XADP", 2, 22050, Some(0x800), &[0u8; 4096]);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.bits_per_coded_sample, 4);
        assert_eq!(header.block_align, 72);
        assert_eq!(header.data_offset, 0x800);
    }

    #[test]
    fn psx_and_rad_set_block_align_from_channels() {
        let psx = parse(&file(2, b"VAG ", 2, 32000, None, &[0u8; 4096])).unwrap();
        assert_eq!(psx.codec_name, "adpcm_psx");
        assert_eq!(psx.block_align, 32);
        let rad = parse(&file(2, b"RADP", 2, 32000, None, &[0u8; 4096])).unwrap();
        assert_eq!(rad.block_align, 40);
    }

    #[test]
    fn xma2_gets_zero_extradata_and_the_header_sample_count() {
        let mut body = Vec::new();
        body.extend_from_slice(&4u32.to_be_bytes());
        body.extend_from_slice(&4u32.to_be_bytes());
        body.extend_from_slice(&[0u8; 8]);
        body.extend_from_slice(&96_000u32.to_be_bytes());
        body.resize(4096, 0);
        let header = parse(&file(3, b"XMA ", 2, 48000, None, &body)).unwrap();
        assert_eq!(header.codec_name, "xma2");
        assert_eq!(header.block_align, 2048);
        assert_eq!(header.extra_data, vec![0u8; 34]);
        assert_eq!(header.duration_samples, Some(96_000));
    }

    #[test]
    fn ogg_is_unsupported_and_unknown_tags_are_malformed() {
        assert!(matches!(
            parse(&file(2, b"OGG ", 2, 32000, None, &[])),
            Err(Error::Unsupported(_))
        ));
        assert!(matches!(
            parse(&file(2, b"ZZZZ", 2, 32000, None, &[])),
            Err(Error::Malformed(_))
        ));
    }

    #[test]
    fn zero_channels_zero_rate_and_truncated_headers_are_malformed() {
        assert!(parse(&file(2, b"PCM ", 0, 44100, None, &[])).is_err());
        assert!(parse(&file(2, b"PCM ", 2, 0, None, &[])).is_err());
        let full = file(2, b"PCM ", 2, 44100, Some(0x800), &[0u8; 4096]);
        for end in 0..24 {
            assert!(parse(&full[..end]).is_err(), "truncated at {end} must fail");
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
