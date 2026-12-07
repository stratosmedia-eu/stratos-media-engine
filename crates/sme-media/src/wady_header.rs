// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2023 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Marble WADY header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/wady.c @ 1041abdc962f

//! The Marble WADY header: what `wady_probe` and `wady_read_header` (`libavformat/wady.c`) make of a WADY file.
//! **Not wired** into `sme probe` yet.
//!
//! The header is little-endian: the tag `WADY`, a zero byte at 4, one byte of extradata at 5 (the reader reads one byte
//! with `ff_get_extradata`), the channel count (16 bits) at 6, the sample rate at 8, four unused bytes and the duration
//! in samples at 16. The audio is `wady_dpcm` with 16-bit samples and a block align of one sample per channel; the
//! reader seeks to byte 0x30 for the data.
//!
//! **Differences** from the reader:
//! - A file shorter than six bytes is refused: the reader fails to read the extradata byte.
//! - Every other read past the end of the input gives zero, as `avio_rl16` does at end of file, and is refused by the
//!   same checks that refuse zeros.
//! - The probe compares the rate as a C `int` (`(int32_t)` of the value), so a rate above `i32::MAX` is not a probe
//!   match; the parser refuses it the same way.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 3 * 2`.
pub const PROBE_SCORE: u8 = 66;
/// The tag at bytes 0 to 4: `WADY`.
pub const MAGIC: [u8; 4] = *b"WADY";
/// Where the data starts (`avio_seek(pb, 0x30, SEEK_SET)`).
pub const DATA_OFFSET: u64 = 0x30;
/// The codec name.
pub const CODEC_NAME: &str = "wady_dpcm";
/// The sample format the reader sets: 16-bit signed.
pub const SAMPLE_FORMAT: &str = "s16";

/// The header as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct WadyHeader {
    /// The one byte of extradata at byte 5.
    pub extradata: u8,
    /// Channels, 1 to 65535 (a 16-bit field, zero refused).
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// The duration in samples as the header states it (`st->duration`, no check).
    pub duration: u32,
    /// Block align: one sample per channel, the reader's `par->block_align = channels`.
    pub block_align: u32,
    /// Where the data starts: [`DATA_OFFSET`].
    pub data_offset: u64,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_r8` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = data.get(at..) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn le16(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(read_bytes::<2>(data, at))
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// A rate the reader keeps in a C `int` and requires to be positive: 1 to `i32::MAX`.
fn positive_rate(raw: u32) -> bool {
    i32::try_from(raw).is_ok_and(|rate| rate > 0)
}

/// The probe score: [`PROBE_SCORE`] when the tag is `WADY`, byte 4 is zero, byte 5 is not, the channels are 1 or 2 and
/// the rate is positive; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) != MAGIC {
        return 0;
    }
    let channels = le16(data, 6);
    let matches = read_bytes::<1>(data, 4)[0] == 0
        && read_bytes::<1>(data, 5)[0] != 0
        && (1..=2).contains(&channels)
        && positive_rate(le32(data, 8));
    if matches { PROBE_SCORE } else { 0 }
}

/// Parses the WADY header.
///
/// # Errors
///
/// [`Malformed`] when the file ends before the extradata byte (under six bytes), the channel count is zero, or the rate
/// is not 1 to `i32::MAX`. A file cut after the extradata gives zeros for the cut fields, which the same checks refuse.
pub fn parse(data: &[u8]) -> Result<WadyHeader, Malformed> {
    let extradata = *data
        .get(5)
        .ok_or(Malformed::new(5, "WADY file ends before the extradata byte"))?;
    let channels = u32::from(le16(data, 6));
    if channels == 0 {
        return Err(Malformed::new(6, "WADY channel count is zero"));
    }
    let sample_rate = le32(data, 8);
    if !positive_rate(sample_rate) {
        return Err(Malformed::new(8, "WADY sample rate not positive"));
    }
    Ok(WadyHeader {
        extradata,
        channels,
        sample_rate,
        duration: le32(data, 16),
        block_align: channels,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A WADY header with the given fields and the extradata byte, padded to the data offset.
    fn file(extradata: u8, channels: u16, rate: u32, duration: u32) -> Vec<u8> {
        let mut out = Vec::new();
        out.extend_from_slice(b"WADY");
        out.push(0);
        out.push(extradata);
        out.extend_from_slice(&channels.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&duration.to_le_bytes());
        out.resize(0x30, 0);
        out
    }

    #[test]
    fn header_reads_every_field() {
        let header = parse(&file(0x5A, 2, 22_050, 12_345)).expect("header");
        assert_eq!(header.extradata, 0x5A);
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.duration, 12_345);
        assert_eq!(header.block_align, 2);
        assert_eq!(header.data_offset, 0x30);
    }

    #[test]
    fn probe_needs_the_tag_the_zero_byte_the_extradata_and_a_sane_header() {
        assert_eq!(probe_score(&file(1, 2, 22_050, 0)), PROBE_SCORE);
        assert_eq!(probe_score(&file(0, 2, 22_050, 0)), 0, "extradata byte zero");
        assert_eq!(probe_score(&file(1, 3, 22_050, 0)), 0, "three channels");
        assert_eq!(probe_score(&file(1, 2, 0x8000_0000, 0)), 0, "rate above i32::MAX");
        let mut nonzero_4 = file(1, 2, 22_050, 0);
        nonzero_4[4] = 1;
        assert_eq!(probe_score(&nonzero_4), 0, "byte 4 not zero");
        assert_eq!(probe_score(&[]), 0);
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(1, 0, 22_050, 0)).is_err(), "zero channels");
        assert!(parse(&file(1, 2, 0, 0)).is_err(), "rate zero");
        assert!(parse(&file(1, 2, 0x8000_0000, 0)).is_err(), "rate negative as a C int");
        assert!(parse(&file(1, 2, 0x7FFF_FFFF, 0)).is_ok(), "rate i32::MAX");
    }

    #[test]
    fn a_file_shorter_than_the_extradata_byte_is_refused() {
        let bytes = file(1, 2, 22_050, 0);
        assert!(parse(&bytes[..5]).is_err(), "five bytes: no extradata byte");
        assert!(parse(&bytes[..6]).is_err(), "six bytes: the channel field is zeros");
    }

    #[test]
    fn duration_is_the_header_value_even_when_large() {
        let header = parse(&file(1, 1, 8_000, u32::MAX)).expect("header");
        assert_eq!(header.duration, u32::MAX);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
