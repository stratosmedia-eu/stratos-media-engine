// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001, 2002 Fabrice Bellard
// Copyright (c) 2009 Daniel Verkamp
// Copyright (c) Stratos Contributors. Modified: ported the Sony Wave64 probe and header loop to Rust (S33), 2026-10-31.
// Derived from: ffmpeg/libavformat/wavdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/w64.c @ 1041abdc962f

//! The Sony Wave64 header (S33): what `w64_probe` and `w64_read_header` (`libavformat/wavdec.c`) make of a seekable file.
//! **Wired** into `sme probe` by `w64_probe`.
//!
//! A Wave64 file is a list of chunks, each a 16-byte GUID and a 64-bit little-endian size that counts the 24 header bytes;
//! chunks are padded to 8 bytes (the `data` chunk is not). The first chunk is `riff`, its payload starts with the `wave`
//! GUID. `fmt ` is read through [`crate::riff::wave_format`], `fact` gives the duration, `data` the sample data; the
//! `summarylist` text is checked for the sizes the reader refuses but its tags are not kept.
//!
//! Differences to the reader, all on files the reader reads past their end: a `fmt ` chunk cut by the end of the file is
//! malformed here (the reader decodes zeros). Bits per sample for the block-align repair are the container's.

use crate::malformed::{Error, Malformed, Result};
use crate::riff::wave_format::{self, WaveFormat};

const GUID_RIFF: [u8; 16] = [
    b'r', b'i', b'f', b'f', 0x2E, 0x91, 0xCF, 0x11, 0xA5, 0xD6, 0x28, 0xDB, 0x04, 0xC1, 0x00, 0x00,
];
const GUID_WAVE: [u8; 16] = [
    b'w', b'a', b'v', b'e', 0xF3, 0xAC, 0xD3, 0x11, 0x8C, 0xD1, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];
const GUID_FMT: [u8; 16] = [
    b'f', b'm', b't', b' ', 0xF3, 0xAC, 0xD3, 0x11, 0x8C, 0xD1, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];
const GUID_FACT: [u8; 16] = [
    b'f', b'a', b'c', b't', 0xF3, 0xAC, 0xD3, 0x11, 0x8C, 0xD1, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];
const GUID_DATA: [u8; 16] = [
    b'd', b'a', b't', b'a', 0xF3, 0xAC, 0xD3, 0x11, 0x8C, 0xD1, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];
const GUID_SUMMARYLIST: [u8; 16] = [
    0xBC, 0x94, 0x5F, 0x92, 0x5A, 0x52, 0xD2, 0x11, 0x86, 0xDC, 0x00, 0xC0, 0x4F, 0x8E, 0xDB, 0x8A,
];
/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The smallest `riff` chunk size: riff + wave + fmt + sizes (`16 + 8 + 16 + 8 + 16 + 8`).
const MIN_RIFF_SIZE: u64 = 72;
/// The reader's sane channel limit (`FF_SANE_NB_CHANNELS`).
const SANE_CHANNELS: u32 = 512;

/// What the reader makes of a Wave64 file's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct W64Header<'a> {
    /// The `fmt ` chunk's format.
    pub format: WaveFormat<'a>,
    /// Block align after the reader's repair (`max(block_align, ceil(bits / 8) * channels)`).
    pub block_align: u32,
    /// Duration in samples from `fact`, when it was positive.
    pub duration: Option<i64>,
    /// Offset of the sample data.
    pub data_offset: u64,
    /// Offset just past the sample data, as the reader computes it (may lie beyond the file).
    pub data_end: u64,
}

/// The probe score: [`PROBE_SCORE`] for a buffer of more than 40 bytes that starts with the `riff` GUID and has the `wave`
/// GUID at offset 24, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() > 40 && data.starts_with(&GUID_RIFF) && data.get(24..40) == Some(&GUID_WAVE[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Whether the bytes hold a `summarylist` chunk GUID. This port does not read that chunk's text tags, so a probe
/// that cannot tell them apart leaves such a file to ffprobe.
pub fn has_summarylist(data: &[u8]) -> bool {
    data.windows(GUID_SUMMARYLIST.len())
        .any(|window| window == GUID_SUMMARYLIST)
}

fn read_u64(data: &[u8], at: u64) -> u64 {
    let bytes = usize::try_from(at)
        .ok()
        .and_then(|s| data.get(s..s.checked_add(8)?))
        .and_then(|b| <[u8; 8]>::try_from(b).ok());
    bytes.map_or(0, u64::from_le_bytes)
}

fn read_u32(data: &[u8], at: u64) -> u32 {
    let bytes = usize::try_from(at)
        .ok()
        .and_then(|s| data.get(s..s.checked_add(4)?))
        .and_then(|b| <[u8; 4]>::try_from(b).ok());
    bytes.map_or(0, u32::from_le_bytes)
}

/// `FFALIGN(size, 8)`; `None` on overflow (the reader refused such sizes already).
fn align8(size: u64) -> Option<u64> {
    size.checked_add(7).map(|s| s & !7)
}

/// Parses the Wave64 header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file does not start with the `riff` GUID and a `wave` GUID, the `riff` size is below 72, a
/// chunk size is 24 or less before the data chunk (or too large for an offset), the `fmt ` chunk is malformed, truncated or
/// reports no usable rate, a `summarylist` tag size is `u32::MAX` or beyond the file, or there is no `fmt ` or no `data` chunk (the reader accepts a
/// file without `fmt ` and reports zeroed parameters).
pub fn parse(data: &[u8]) -> Result<W64Header<'_>> {
    let len = data.len() as u64;
    let bad = |at: u64, why: &'static str| Error::from(Malformed::new(at.min(len), why));
    if data.get(..16) != Some(&GUID_RIFF[..]) {
        return Err(bad(0, "not a Wave64 file"));
    }
    if read_u64(data, 16) < MIN_RIFF_SIZE {
        return Err(bad(16, "Wave64 riff chunk too small"));
    }
    if data.get(24..40) != Some(&GUID_WAVE[..]) {
        return Err(bad(24, "Wave64 file without the wave GUID"));
    }
    let mut pos = 40u64;
    let mut format: Option<(WaveFormat<'_>, u32)> = None;
    let mut duration = None;
    let mut data_chunk: Option<(u64, u64)> = None;
    while pos.saturating_add(16) <= len {
        let start = pos;
        let guid = usize::try_from(start)
            .ok()
            .and_then(|s| data.get(s..s + 16))
            .unwrap_or(&[]);
        let raw = read_u64(data, start + 16);
        let after_header = start + 24;
        let end_fits = raw
            .checked_add(7)
            .and_then(|v| v.checked_add(after_header))
            .is_some_and(|v| i64::try_from(v).is_ok());
        if raw <= 24 || !end_fits {
            if data_chunk.is_some() {
                break;
            }
            return Err(bad(start, "Wave64 chunk size out of range"));
        }
        let size = raw;
        let next = start + align8(size).ok_or_else(|| bad(start, "Wave64 chunk size out of range"))?;
        if guid == GUID_FMT {
            let end = after_header + (size - 24);
            let payload = usize::try_from(after_header)
                .ok()
                .zip(usize::try_from(end).ok())
                .and_then(|(s, e)| data.get(s..e))
                .ok_or_else(|| bad(after_header, "Wave64 fmt chunk cut by the end of the file"))?;
            let fmt = wave_format::parse(payload).map_err(Error::from)?;
            let mut block_align = u32::from(fmt.block_align);
            if block_align != 0 && u32::from(fmt.channels) < SANE_CHANNELS && fmt.bits_per_sample < 128 {
                let wanted = u32::from(fmt.bits_per_sample).div_ceil(8) * u32::from(fmt.channels);
                block_align = block_align.max(wanted);
            }
            format = Some((fmt, block_align));
        } else if guid == GUID_FACT {
            let samples = read_u64(data, after_header) as i64;
            if samples > 0 {
                duration = Some(samples);
            }
        } else if guid == GUID_DATA {
            data_chunk = Some((after_header, start + size));
            pos = start + size;
            continue;
        } else if guid == GUID_SUMMARYLIST {
            let end = next;
            let mut cur = after_header + 4;
            for _ in 0..read_u32(data, after_header) {
                if cur > end.saturating_sub(8) || cur + 8 > len {
                    break;
                }
                let tag_size = read_u32(data, cur + 4);
                if tag_size == u32::MAX || u64::from(tag_size) > len {
                    return Err(bad(cur + 4, "Wave64 summarylist tag too large"));
                }
                cur += 8 + u64::from(tag_size);
            }
        }
        pos = next;
    }
    let (data_offset, data_end) = data_chunk.ok_or_else(|| bad(len, "Wave64 file without a data chunk"))?;
    let (format, block_align) = format.ok_or_else(|| bad(len, "Wave64 file without a fmt chunk"))?;
    Ok(W64Header {
        format,
        block_align,
        duration,
        data_offset,
        data_end,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(guid: &[u8; 16], body: &[u8]) -> Vec<u8> {
        let mut out = guid.to_vec();
        out.extend_from_slice(&(body.len() as u64 + 24).to_le_bytes());
        out.extend_from_slice(body);
        while out.len() % 8 != 0 {
            out.push(0);
        }
        out
    }

    fn fmt(channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let align = channels * bits / 8;
        let mut b = 1u16.to_le_bytes().to_vec();
        b.extend_from_slice(&channels.to_le_bytes());
        b.extend_from_slice(&rate.to_le_bytes());
        b.extend_from_slice(&(rate * u32::from(align)).to_le_bytes());
        b.extend_from_slice(&align.to_le_bytes());
        b.extend_from_slice(&bits.to_le_bytes());
        chunk(&GUID_FMT, &b)
    }

    fn file(chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = GUID_RIFF.to_vec();
        out.extend_from_slice(&0u64.to_le_bytes());
        out.extend_from_slice(&GUID_WAVE);
        for c in chunks {
            out.extend_from_slice(c);
        }
        let size = out.len() as u64;
        out[16..24].copy_from_slice(&size.to_le_bytes());
        out
    }

    #[test]
    fn a_plain_file_is_read() {
        let mut fact = 100u64.to_le_bytes().to_vec();
        fact.resize(8, 0);
        let bytes = file(&[
            fmt(2, 44100, 16),
            chunk(&GUID_FACT, &fact),
            chunk(&GUID_DATA, &[0; 400]),
        ]);
        let h = parse(&bytes).unwrap();
        assert_eq!((h.format.channels, h.format.sample_rate, h.block_align), (2, 44100, 4));
        assert_eq!((h.duration, h.data_end - h.data_offset), (Some(100), 400));
        assert_eq!(probe_score(&bytes), PROBE_SCORE);
    }

    #[test]
    fn block_align_is_repaired_upwards() {
        let mut f = fmt(2, 8000, 16);
        f[24 + 12] = 1; // block_align 1
        f[24 + 13] = 0;
        let bytes = file(&[f, chunk(&GUID_DATA, &[0; 8])]);
        let h = parse(&bytes).unwrap();
        assert_eq!(h.block_align, 4);
    }

    #[test]
    fn bad_files_are_malformed() {
        assert!(parse(&[]).is_err());
        assert!(parse(&file(&[fmt(1, 8000, 16)])).is_err()); // no data
        assert!(parse(&file(&[chunk(&GUID_DATA, &[0; 8])])).is_err()); // no fmt
        let mut small = file(&[fmt(1, 8000, 16), chunk(&GUID_DATA, &[0; 8])]);
        small[16] = 10;
        assert!(parse(&small).is_err());
        let mut tiny = file(&[fmt(1, 8000, 16)]);
        tiny.extend_from_slice(&GUID_DATA);
        tiny.extend_from_slice(&24u64.to_le_bytes());
        assert!(parse(&tiny).is_err());
    }

    #[test]
    fn a_summarylist_tag_beyond_the_file_is_refused() {
        let mut list = 1u32.to_le_bytes().to_vec();
        list.extend_from_slice(b"INAM");
        list.extend_from_slice(&u32::MAX.to_le_bytes());
        let bytes = file(&[
            fmt(1, 8000, 16),
            chunk(&GUID_SUMMARYLIST, &list),
            chunk(&GUID_DATA, &[0; 8]),
        ]);
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn a_chunk_size_near_the_top_of_the_range_is_refused() {
        // Found by the fuzz target (S33): `INT64_MAX - size - 7` underflowed for sizes above `i64::MAX - 7`.
        for size in [i64::MAX as u64 - 6, i64::MAX as u64, u64::MAX] {
            let mut bytes = file(&[fmt(1, 8000, 16)]);
            bytes.extend_from_slice(&GUID_DATA);
            bytes.extend_from_slice(&size.to_le_bytes());
            assert!(parse(&bytes).is_err(), "{size}");
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..256)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
        }

        #[test]
        fn a_prefix_of_a_good_file_never_panics(cut in 0usize..300) {
            let bytes = file(&[fmt(2, 44100, 16), chunk(&GUID_DATA, &[0; 64])]);
            let _ = parse(&bytes[..cut.min(bytes.len())]);
        }
    }
}
