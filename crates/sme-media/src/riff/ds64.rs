// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) 2009 Daniel Verkamp
// Copyright (c) Stratos Contributors. Modified: ported the RF64 and BW64 `ds64` header to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/wavdec.c @ 1041abdc962f

//! The RF64 and BW64 header: the `ds64` chunk and the 64-bit data size and sample count it carries
//! (`libavformat/wavdec.c`, `wav_read_header`, and the probe). Sits beside [`crate::riff::wave_format`]. **Not wired** into
//! `wav_probe.rs` yet.
//!
//! An RF64 or BW64 file starts with the tag, a 32-bit size that is `0xFFFFFFFF` when the real size is in `ds64`, `WAVE`, and
//! a `ds64` chunk first: a 64-bit RIFF size, a 64-bit data size, a 64-bit sample count and an optional table, which the
//! reader skips. The `data` chunk's own 32-bit size is then ignored and the data ends at `data_offset + data_size`.
//!
//! Duration: for PCM the reader recomputes the sample count from the data size and the codec's bits per sample when the data
//! ends inside the file; other codecs keep the `ds64` count after the reader's sanity rules. Not ported: the reader's G.729
//! rule, the `fact` chunk after `data`, and the bits rule of compressed codecs (their duration is the count as stored).

use crate::limits::MAX_BOXES;
use crate::malformed::{Error, Malformed, Result};
use crate::riff::wave_format::{self, WaveFormat};

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// Smallest `ds64` payload: RIFF size, data size and sample count (`size < 24` is refused).
const DS64_MIN_BYTES: u64 = 24;

/// The 64-bit fields of the `ds64` chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ds64 {
    /// The RIFF size, as stored (the reader skips it).
    pub riff_size: u64,
    /// The data size, as stored; the sample data ends at `data_offset + data_size`.
    pub data_size: u64,
    /// The sample count, as stored; zero when the file has none.
    pub sample_count: u64,
}

/// What the reader makes of an RF64 or BW64 file's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Rf64Header<'a> {
    /// `true` for `BW64`, `false` for `RF64`.
    pub bw64: bool,
    /// The `ds64` chunk.
    pub ds64: Ds64,
    /// The `fmt ` chunk's format, as [`wave_format::parse`] reads it.
    pub format: WaveFormat<'a>,
    /// Offset of the first sample byte.
    pub data_offset: u64,
    /// Offset just past the sample data, `data_offset + data_size` saturated (the reader's `av_sat_add64`).
    pub data_end: u64,
    /// Duration in samples; `None` when neither the data size nor the stored count gives one.
    pub duration_samples: Option<u64>,
}

fn read_u32(data: &[u8], at: u64) -> Option<u32> {
    let start = usize::try_from(at).ok()?;
    let bytes = data.get(start..start.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

fn read_u64(data: &[u8], at: u64) -> Option<u64> {
    let start = usize::try_from(at).ok()?;
    let bytes = data.get(start..start.checked_add(8)?)?;
    Some(u64::from_le_bytes(bytes.try_into().ok()?))
}

/// The probe score: [`PROBE_SCORE`] for `RF64` or `BW64` at offset 0 with `ds64` at offset 12, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let riff64 = data.get(..4) == Some(&b"RF64"[..]) || data.get(..4) == Some(&b"BW64"[..]);
    if riff64 && data.get(12..16) == Some(&b"ds64"[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Bits per sample of a PCM codec name, as `av_get_bits_per_sample` gives them; `None` for other codecs.
fn pcm_bits(codec_name: Option<&str>) -> Option<u64> {
    match codec_name? {
        "pcm_u8" => Some(8),
        "pcm_s16le" => Some(16),
        "pcm_s24le" => Some(24),
        "pcm_s32le" | "pcm_f32le" => Some(32),
        "pcm_s64le" | "pcm_f64le" => Some(64),
        _ => None,
    }
}

/// Parses the RF64 or BW64 header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file does not start with `RF64` or `BW64`, the form is not `WAVE`, the first chunk is not
/// `ds64` or is shorter than 24 bytes or cut by the end of the file, the data size or sample count has the top bit set
/// (negative to the reader), the `fmt ` chunk before `data` is cut or rejected, there is no `fmt ` before the `data` chunk,
/// the chunk walk exceeds [`MAX_BOXES`] chunks, or there is no `data` chunk before the end of the file.
pub fn parse(data: &[u8]) -> Result<Rf64Header<'_>> {
    let len = data.len() as u64;
    let bad = |at: u64, why: &'static str| Error::from(Malformed::new(at.min(len), why));
    let bw64 = if data.get(..4) == Some(&b"BW64"[..]) {
        true
    } else if data.get(..4) == Some(&b"RF64"[..]) {
        false
    } else {
        return Err(bad(0, "not an RF64 or BW64 file"));
    };
    if data.get(8..12) != Some(&b"WAVE"[..]) {
        return Err(bad(8, "RF64 file without the WAVE form"));
    }
    if data.get(12..16) != Some(&b"ds64"[..]) {
        return Err(bad(12, "RF64 file without a ds64 chunk first"));
    }
    let ds64_size = u64::from(read_u32(data, 16).ok_or_else(|| bad(16, "ds64 size cut by the end of the file"))?);
    if ds64_size < DS64_MIN_BYTES {
        return Err(bad(16, "ds64 chunk shorter than 24 bytes"));
    }
    let ds64_end = 20 + ds64_size;
    if ds64_end > len {
        return Err(bad(20, "ds64 chunk cut by the end of the file"));
    }
    let short = |at: u64| bad(at, "ds64 field cut by the end of the file");
    let ds64 = Ds64 {
        riff_size: read_u64(data, 20).ok_or_else(|| short(20))?,
        data_size: read_u64(data, 28).ok_or_else(|| short(28))?,
        sample_count: read_u64(data, 36).ok_or_else(|| short(36))?,
    };
    // The reader stores these as int64, so a value with the top bit set is negative and refused.
    if ds64.data_size >> 63 != 0 || ds64.sample_count >> 63 != 0 {
        return Err(bad(28, "negative data size or sample count in ds64"));
    }

    let mut pos = ds64_end;
    let mut format: Option<WaveFormat<'_>> = None;
    let mut chunks = 0usize;
    let data_offset = loop {
        chunks += 1;
        if chunks > MAX_BOXES {
            return Err(bad(pos, "too many RF64 chunks before data"));
        }
        let body = pos
            .checked_add(8)
            .filter(|&b| b <= len)
            .ok_or_else(|| bad(len, "RF64 file without a data chunk"))?;
        let tag = usize::try_from(pos)
            .ok()
            .and_then(|p| data.get(p..p + 4))
            .unwrap_or(&[]);
        let size = u64::from(read_u32(data, pos + 4).unwrap_or(0));
        if tag == &b"data"[..] {
            break body;
        }
        if tag == &b"fmt "[..] && format.is_none() {
            let payload = usize::try_from(body)
                .ok()
                .zip(usize::try_from(body.saturating_add(size)).ok())
                .and_then(|(start, end)| data.get(start..end))
                .ok_or_else(|| bad(body, "RF64 fmt chunk cut by the end of the file"))?;
            format = Some(wave_format::parse(payload).map_err(Error::from)?);
        }
        // The reader seeks to `tell + size + (size & 1)`: chunks are padded to an even size.
        pos = body
            .checked_add(size)
            .and_then(|end| end.checked_add(size & 1))
            .ok_or_else(|| bad(body, "RF64 chunk size out of range"))?;
    };
    let format = format.ok_or_else(|| bad(data_offset, "RF64 file without a fmt chunk before data"))?;

    let data_end = data_offset_saturating(data_offset, ds64.data_size);
    let duration_samples = duration(&format, ds64, data_end, len);
    Ok(Rf64Header {
        bw64,
        ds64,
        format,
        data_offset,
        data_end,
        duration_samples,
    })
}

/// `av_sat_add64(data_offset, data_size)`: the sum, saturated at `i64::MAX`.
fn data_offset_saturating(data_offset: u64, data_size: u64) -> u64 {
    data_offset.saturating_add(data_size).min(i64::MAX as u64)
}

/// The reader's duration rule for PCM and for the stored count of other codecs (`wav_read_header`).
fn duration(format: &WaveFormat<'_>, ds64: Ds64, data_end: u64, len: u64) -> Option<u64> {
    let channels = u64::from(format.channels);
    if let Some(bits) = pcm_bits(format.codec_name) {
        if ds64.data_size > 0 && channels > 0 && data_end <= len {
            // The reader recomputes the count for PCM from the data size whatever the stored count says.
            let samples = ds64.data_size.saturating_mul(8) / (channels * bits);
            return Some(samples);
        }
    }
    let stored = ds64.sample_count;
    if stored > 0 {
        return Some(stored);
    }
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A BW64 or RF64 file: `ds64` with the given fields, then a PCM `fmt ` and a `data` chunk with `data_len` sample bytes.
    fn file(tag: &[u8; 4], data_size: u64, sample_count: u64, channels: u16, bits: u16, data_len: usize) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        out.extend_from_slice(b"WAVEds64");
        out.extend_from_slice(&28u32.to_le_bytes());
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&data_size.to_le_bytes());
        out.extend_from_slice(&sample_count.to_le_bytes());
        out.extend_from_slice(&0u32.to_le_bytes());
        out.extend_from_slice(b"fmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        out.extend_from_slice(&1u16.to_le_bytes());
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&22050u32.to_le_bytes());
        let block = u32::from(channels) * u32::from(bits) / 8;
        out.extend_from_slice(&(22050 * block).to_le_bytes());
        out.extend_from_slice(&(block as u16).to_le_bytes());
        out.extend_from_slice(&bits.to_le_bytes());
        out.extend_from_slice(b"data");
        out.extend_from_slice(&0xFFFF_FFFFu32.to_le_bytes());
        out.extend(std::iter::repeat_n(0u8, data_len));
        out
    }

    #[test]
    fn bw64_duration_comes_from_the_data_size_for_pcm() {
        // ffprobe on the same bytes: codec_name=pcm_s16le channels=1 sample_rate=22050 duration_ts=4410 duration=0.200000
        let bytes = file(b"BW64", 8820, 4410, 1, 16, 8820);
        let header = parse(&bytes).unwrap();
        assert!(header.bw64);
        assert_eq!(header.format.codec_name, Some("pcm_s16le"));
        assert_eq!(header.duration_samples, Some(4410));
        assert_eq!(header.data_end, header.data_offset + 8820);
    }

    #[test]
    fn stored_sample_count_is_ignored_for_pcm_when_the_data_fits() {
        // ffprobe: a sample count of 4000 with 8820 bytes still prints duration_ts=4410
        let bytes = file(b"BW64", 8820, 4000, 1, 16, 8820);
        assert_eq!(parse(&bytes).unwrap().duration_samples, Some(4410));
    }

    #[test]
    fn rf64_with_no_stored_count_still_has_a_duration() {
        // ffprobe: pcm_s16le, two channels of 24 bits: duration_ts=11025 for a 0.5 s file at 22050 Hz
        let bytes = file(b"RF64", 2 * 3 * 11025, 0, 2, 24, 2 * 3 * 11025);
        let header = parse(&bytes).unwrap();
        assert!(!header.bw64);
        assert_eq!(header.duration_samples, Some(11025));
    }

    #[test]
    fn data_end_saturates_and_truncated_data_keeps_the_stored_count() {
        let bytes = file(b"BW64", u64::MAX >> 1, 4410, 1, 16, 16);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.data_end, i64::MAX as u64);
        assert_eq!(header.duration_samples, Some(4410));
    }

    #[test]
    fn negative_fields_and_short_ds64_are_malformed() {
        assert!(parse(&file(b"BW64", 1u64 << 63, 4410, 1, 16, 8)).is_err());
        assert!(parse(&file(b"BW64", 8820, 1u64 << 63, 1, 16, 8)).is_err());
        let mut short = file(b"BW64", 8820, 4410, 1, 16, 8820);
        short[16..20].copy_from_slice(&20u32.to_le_bytes());
        assert!(parse(&short).is_err());
    }

    #[test]
    fn truncated_headers_are_malformed() {
        let full = file(b"BW64", 8820, 4410, 1, 16, 8820);
        for end in 0..(12 + 8 + 28 + 8 + 16) {
            assert!(parse(&full[..end]).is_err(), "truncated at {end} must fail");
        }
    }

    #[test]
    fn probe_needs_the_tag_and_ds64() {
        assert_eq!(probe_score(&file(b"BW64", 8820, 4410, 1, 16, 8)), PROBE_SCORE);
        assert_eq!(probe_score(&file(b"RF64", 8820, 4410, 1, 16, 8)), PROBE_SCORE);
        assert_eq!(probe_score(b"RIFF\0\0\0\0WAVEfmt "), 0);
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
