// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2011 Max Horn
// Copyright (c) Stratos Contributors. Modified: ported the xWMA probe and header loop to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/xwma.c @ 1041abdc962f

//! The xWMA header: what `xwma_probe` and `xwma_read_header` (`libavformat/xwma.c`) make of a seekable file.
//! Wired into `sme probe` by [`crate::xwma_probe`].
//!
//! An xWMA file is a RIFF file with the form type `XWMA`: a `fmt ` chunk (WMA version 2 or Pro, read as a WAVEFORMATEX),
//! an optional `dpds` chunk (the cumulative decoded byte count after each packet, as little-endian 32-bit words) and the
//! `data` chunk, which the reader assumes comes last. Chunks are **not** padded to an even size. The bit rate of WMA
//! version 2 is normalised for the fixed combinations the encoder writes with a fake rate. The duration comes from the
//! last `dpds` entry, else from the data size and the bit rate. The `dpds` entries also give the seek index.
//!
//! Differences to the reader: the `fmt ` payload goes through [`crate::riff::wave_format`], which is stricter about
//! malformed fields; chunk sizes 15 to 17 (the reader reads 16 bits past the payload) are read as the payload's own bytes.

use crate::limits::MAX_INDEX_ENTRIES;
use crate::malformed::{Error, Malformed, Result};
use crate::riff::wave_format::{self, WaveFormat};

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// WMA version 2 format tag (`WMAV2`).
const WMAV2_TAG: u16 = 0x0161;
/// WMA Professional format tag (`WMAPRO`).
const WMAPRO_TAG: u16 = 0x0162;
/// Fake extradata length the reader gives WMA version 2 when the file has none.
const WMAV2_FAKE_EXTRADATA: usize = 6;
/// Fake extradata length the reader gives WMA Professional when the file has none.
const WMAPRO_FAKE_EXTRADATA: usize = 18;
/// Offset of the first `fmt ` payload byte: `RIFF`, size, `XWMA`, `fmt `, size.
const FMT_PAYLOAD_START: usize = 20;

/// One seek entry from the `dpds` table: where a packet starts, what it decodes to, and its size.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct IndexEntry {
    /// Byte offset of the packet after it is decoded (`data` offset plus `(i + 1) * block_align`, as the reader stores it).
    pub pos: u64,
    /// Timestamp in samples (`dpds[i] / bytes_per_sample`).
    pub timestamp: u64,
    /// Packet size, the block align.
    pub size: u32,
}

/// What the reader makes of an xWMA file's header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XwmaHeader<'a> {
    /// The `fmt ` chunk's format, as [`wave_format::parse`] reads it.
    pub format: WaveFormat<'a>,
    /// `wmav2` or `wmapro` for the two WMA tags, else `None` (the reader still reads the header).
    pub codec_name: Option<&'static str>,
    /// Bit rate in bits per second: average bytes per second times eight, normalised for WMA version 2.
    pub bit_rate: u64,
    /// The codec extradata: the file's own bytes, or the reader's fake values for WMA when the file has none.
    pub extra_data: Vec<u8>,
    /// Offset of the sample data.
    pub data_offset: u64,
    /// Size of the sample data; zero means "to the end of the file" (the reader's `INT64_MAX`).
    pub data_size: u64,
    /// Duration in samples, from the last `dpds` entry or else from the data size and the bit rate.
    pub duration_samples: Option<u64>,
    /// The seek index built from `dpds`; empty without a `dpds` chunk.
    pub index: Vec<IndexEntry>,
}

/// The probe score: [`PROBE_SCORE`] for `RIFF` at offset 0 and `XWMA` at offset 8, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..4) == Some(&b"RIFF"[..]) && data.get(8..12) == Some(&b"XWMA"[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

fn read_u32(data: &[u8], at: u64) -> Option<u32> {
    let start = usize::try_from(at).ok()?;
    let bytes = data.get(start..start.checked_add(4)?)?;
    Some(u32::from_le_bytes(bytes.try_into().ok()?))
}

/// The reader's bit-rate fix for WMA version 2: the encoder writes some fake rates for identical streams.
fn normalise_wmav2_bit_rate(channels: u16, sample_rate: u32, bit_rate: u64) -> u64 {
    match channels {
        1 => match sample_rate {
            22050 | 32000 if bit_rate == 48000 || bit_rate == 192000 => 20000,
            44100 if bit_rate == 96000 || bit_rate == 192000 => 48000,
            _ => bit_rate,
        },
        2 => match sample_rate {
            22050 if bit_rate == 48000 || bit_rate == 192000 => 32000,
            32000 if bit_rate == 192000 => 48000,
            _ => bit_rate,
        },
        _ => bit_rate,
    }
}

/// `av_rescale(a, b, c)` with round-to-nearest for non-negative values.
fn rescale(a: u128, b: u128, c: u128) -> u128 {
    (a * b + c / 2) / c
}

/// Parses the xWMA header of a file.
///
/// # Errors
///
/// [`Error::Malformed`] when the file does not start with `RIFF` and `XWMA`, the first chunk is not `fmt ` or is cut by the
/// end of the file, the `fmt ` payload is rejected by [`wave_format::parse`], the channel count is zero or the bits per
/// sample are zero or above 64, a second `dpds` chunk is present, a `dpds` chunk is empty or larger than
/// [`MAX_INDEX_ENTRIES`] or cut by the end of the file, the duration's bytes per sample are zero, or there is no `data`
/// chunk before the end of the file.
pub fn parse(data: &[u8]) -> Result<XwmaHeader<'_>> {
    let len = data.len() as u64;
    let bad = |at: u64, why: &'static str| Error::from(Malformed::new(at.min(len), why));
    if probe_score(data) == 0 {
        return Err(bad(0, "not an xWMA file"));
    }
    if data.get(12..16) != Some(&b"fmt "[..]) {
        return Err(bad(12, "xWMA file without a fmt chunk first"));
    }
    let fmt_size = u64::from(read_u32(data, 16).ok_or_else(|| bad(16, "xWMA fmt size cut by the end of the file"))?);
    let fmt_start = FMT_PAYLOAD_START as u64;
    let fmt_end = fmt_start + fmt_size;
    let payload = usize::try_from(fmt_end)
        .ok()
        .and_then(|end| data.get(FMT_PAYLOAD_START..end))
        .ok_or_else(|| bad(fmt_start, "xWMA fmt chunk cut by the end of the file"))?;
    let format = wave_format::parse(payload).map_err(Error::from)?;
    if format.channels == 0 {
        return Err(bad(fmt_start + 2, "xWMA channel count out of range"));
    }
    if format.bits_per_sample == 0 || format.bits_per_sample > 64 {
        return Err(bad(fmt_start + 14, "xWMA bits per sample out of range"));
    }

    let (codec_name, fake_extra_len) = match format.format_tag {
        WMAV2_TAG => (Some("wmav2"), WMAV2_FAKE_EXTRADATA),
        WMAPRO_TAG => (Some("wmapro"), WMAPRO_FAKE_EXTRADATA),
        _ => (None, 0),
    };
    let mut bit_rate = u64::from(format.byte_rate) * 8;
    if codec_name == Some("wmav2") {
        bit_rate = normalise_wmav2_bit_rate(format.channels, format.sample_rate, bit_rate);
    }
    let extra_data = if !format.extra_data.is_empty() || fake_extra_len == 0 {
        format.extra_data.to_vec()
    } else {
        fake_extra_data(format.format_tag, format.bits_per_sample, fake_extra_len)
    };

    let mut pos = fmt_end;
    let mut dpds: Option<Vec<u32>> = None;
    let (data_offset, data_size) = loop {
        let body = pos
            .checked_add(8)
            .filter(|&b| b <= len)
            .ok_or_else(|| bad(len, "xWMA file without a data chunk"))?;
        let tag = usize::try_from(pos)
            .ok()
            .and_then(|p| data.get(p..p + 4))
            .unwrap_or(&[]);
        let size = u64::from(read_u32(data, pos + 4).unwrap_or(0));
        if tag == b"data" {
            break (body, size);
        }
        if tag == b"dpds" {
            if dpds.is_some() {
                return Err(bad(pos, "xWMA file with two dpds chunks"));
            }
            let entries = size / 4;
            if entries == 0 || entries > MAX_INDEX_ENTRIES {
                return Err(bad(pos + 4, "xWMA dpds chunk size invalid"));
            }
            let table_end = body + entries * 4;
            if table_end > len {
                return Err(bad(body, "xWMA dpds table cut by the end of the file"));
            }
            dpds = Some(
                (0..entries)
                    .map(|i| read_u32(data, body + i * 4).unwrap_or(0))
                    .collect(),
            );
        }
        pos = body
            .checked_add(size)
            .ok_or_else(|| bad(pos, "xWMA chunk size out of range"))?;
    };

    let bytes_per_sample = (u64::from(format.channels) * u64::from(format.bits_per_sample)) >> 3;
    let (duration_samples, index) = match dpds.as_deref() {
        Some(table) => {
            if bytes_per_sample == 0 {
                return Err(bad(
                    fmt_start + 14,
                    "xWMA bits per sample too small for the channel count",
                ));
            }
            let last = u64::from(table.last().copied().unwrap_or(0));
            let block_align = u32::from(format.block_align);
            let index = table
                .iter()
                .enumerate()
                .map(|(i, &decoded)| IndexEntry {
                    pos: data_offset + (i as u64 + 1) * u64::from(block_align),
                    timestamp: u64::from(decoded) / bytes_per_sample,
                    size: block_align,
                })
                .collect();
            (Some(last / bytes_per_sample), index)
        }
        None if bit_rate != 0 => {
            let samples = rescale(
                u128::from(data_size) * 8,
                u128::from(format.sample_rate),
                u128::from(bit_rate),
            );
            (u64::try_from(samples).ok(), Vec::new())
        }
        None => (None, Vec::new()),
    };

    Ok(XwmaHeader {
        format,
        codec_name,
        bit_rate,
        extra_data,
        data_offset,
        data_size,
        duration_samples,
        index,
    })
}

/// The reader's fake codec extradata for WMA when the file has none (`xwma.c`).
fn fake_extra_data(format_tag: u16, bits_per_sample: u16, len: usize) -> Vec<u8> {
    let mut extra = vec![0u8; len];
    if format_tag == WMAPRO_TAG {
        if let Some(first) = extra.get_mut(0) {
            *first = u8::try_from(bits_per_sample).unwrap_or(0);
        }
        if let Some(byte) = extra.get_mut(14) {
            *byte = 224;
        }
    } else if let Some(byte) = extra.get_mut(4) {
        *byte = 31;
    }
    extra
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WMA xWMA file with the given fmt fields, optional `dpds` entries and a data chunk of `data_len` bytes.
    fn file(
        (tag, channels, rate, avg, block_align, bits): (u16, u16, u32, u32, u16, u16),
        dpds: Option<&[u32]>,
        data_len: u32,
    ) -> Vec<u8> {
        let mut fmt = Vec::new();
        fmt.extend_from_slice(&tag.to_le_bytes());
        fmt.extend_from_slice(&channels.to_le_bytes());
        fmt.extend_from_slice(&rate.to_le_bytes());
        fmt.extend_from_slice(&avg.to_le_bytes());
        fmt.extend_from_slice(&block_align.to_le_bytes());
        fmt.extend_from_slice(&bits.to_le_bytes());
        let mut body = b"XWMAfmt ".to_vec();
        body.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
        body.extend_from_slice(&fmt);
        if let Some(table) = dpds {
            body.extend_from_slice(b"dpds");
            body.extend_from_slice(&((table.len() * 4) as u32).to_le_bytes());
            for v in table {
                body.extend_from_slice(&v.to_le_bytes());
            }
        }
        body.extend_from_slice(b"data");
        body.extend_from_slice(&data_len.to_le_bytes());
        body.extend(std::iter::repeat_n(0u8, data_len as usize));
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(&body);
        out
    }

    #[test]
    fn probe_needs_riff_and_xwma() {
        assert_eq!(
            probe_score(&file((0x161, 2, 44100, 16000, 2230, 16), None, 4)),
            PROBE_SCORE
        );
        assert_eq!(probe_score(b"RIFF\0\0\0\0WAVE"), 0);
        assert_eq!(probe_score(b"RIFF"), 0);
    }

    #[test]
    fn wmav2_without_dpds_uses_the_bit_rate_duration() {
        // ffprobe on the same bytes: codec_name=wmav2 sample_rate=44100 channels=2 bit_rate=128000 duration=0.278753
        let bytes = file((0x161, 2, 44100, 16000, 2230, 16), None, 4460);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.codec_name, Some("wmav2"));
        assert_eq!(header.bit_rate, 128_000);
        assert_eq!(header.duration_samples, Some(12_293));
        assert!(header.index.is_empty());
        assert_eq!(header.extra_data, vec![0, 0, 0, 0, 31, 0]);
        assert_eq!(header.data_offset, 44);
    }

    #[test]
    fn dpds_gives_duration_and_index() {
        // ffprobe: codec_name=wmav2 channels=2 duration_ts=2230 duration=0.050567
        let bytes = file((0x161, 2, 44100, 16000, 2230, 16), Some(&[4460, 8920, 8920]), 8920);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.duration_samples, Some(2230));
        assert_eq!(header.index.len(), 3);
        assert_eq!(
            header.index[0],
            IndexEntry {
                pos: header.data_offset + 2230,
                timestamp: 1115,
                size: 2230
            }
        );
    }

    #[test]
    fn wmapro_six_channels_uses_dpds_and_fake_extradata() {
        // ffprobe: codec_name=wmapro channels=6 sample_rate=48000 bit_rate=192000 duration_ts=2500
        let bytes = file((0x162, 6, 48000, 24000, 2230, 16), Some(&[9000, 18000, 30000]), 30000);
        let header = parse(&bytes).unwrap();
        assert_eq!(header.codec_name, Some("wmapro"));
        assert_eq!(header.bit_rate, 192_000);
        assert_eq!(header.duration_samples, Some(2500));
        assert_eq!(header.extra_data.len(), 18);
        assert_eq!(header.extra_data[0], 16);
        assert_eq!(header.extra_data[14], 224);
    }

    #[test]
    fn wmav2_bit_rate_normalisation_follows_the_reader() {
        assert_eq!(normalise_wmav2_bit_rate(1, 22050, 48_000), 20_000);
        assert_eq!(normalise_wmav2_bit_rate(1, 44100, 96_000), 48_000);
        assert_eq!(normalise_wmav2_bit_rate(2, 22050, 192_000), 32_000);
        assert_eq!(normalise_wmav2_bit_rate(2, 32000, 192_000), 48_000);
        assert_eq!(normalise_wmav2_bit_rate(2, 44100, 192_000), 192_000);
    }

    #[test]
    fn dpds_size_zero_is_refused_like_the_reader() {
        // ffprobe: "dpds chunk size 0 invalid" and "Invalid data found when processing input"
        let mut bytes = file((0x161, 2, 44100, 16000, 2230, 16), None, 4);
        bytes.splice(36..36, b"dpds\0\0\0\0".iter().copied());
        let len = bytes.len() as u32 - 8;
        bytes[4..8].copy_from_slice(&len.to_le_bytes());
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn two_dpds_chunks_and_truncated_tables_are_malformed() {
        let mut bytes = file((0x161, 2, 44100, 16000, 2230, 16), Some(&[4, 8]), 4);
        let copy = bytes[36..52].to_vec();
        bytes.splice(52..52, copy);
        assert!(parse(&bytes).is_err());
        // The data payload may be cut: the reader does not check it, so only the header prefixes must fail.
        let cut = file((0x161, 2, 44100, 16000, 2230, 16), Some(&[4, 8]), 4);
        for end in 0..cut.len() - 4 {
            assert!(parse(&cut[..end]).is_err(), "truncated at {end} must fail");
        }
    }

    #[test]
    fn zero_channels_and_wide_samples_are_refused() {
        assert!(parse(&file((0x161, 0, 44100, 16000, 2230, 16), None, 4)).is_err());
        assert!(parse(&file((0x161, 2, 44100, 16000, 2230, 65), None, 4)).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
