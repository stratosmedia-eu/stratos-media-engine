// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2019 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Macintosh HCOM header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/hcom.c @ 1041abdc962f

//! The Macintosh HCOM header: what `hcom_probe` and `hcom_read_header` (`libavformat/hcom.c`) make of an HCOM
//! file, a Huffman-compressed mono stream. **Not wired** into `sme probe` yet, and **not served**: the reference's
//! `ffprobe` 8.1.3 fails on every HCOM stream ("Decoder requires channel layout to be set", measured on seven variants
//! and five divisors), because the reader sets a channel count but no layout. So the header is ported as the reader
//! reads it, and a file is never answered from it: the fallback handles every HCOM file.
//!
//! The probe needs 132 bytes, `FSSD` at 65 and `HCOM` at 128 (score 100). The header is big-endian: the data size at 83
//! and the resource size at 87 (both unused), the compression type at 140 (0 or 1), the divisor at 144 (1 to 4; the
//! rate is `22050 / divisor`), and the dictionary entry count at 148 (16 bits). The dictionary is `4 * entries` bytes at
//! 150, then one byte is skipped and the last byte of the dictionary block (`entries * 4 + 6` in the extradata) is read.
//! The extradata is `entries * 4 + 7` bytes: the entry count, the compression type, the dictionary and that last byte.
//! The audio is mono, 8 bits, with a block align of 4, starting after the last byte read.
//!
//! **Differences** from the reader:
//! - A dictionary cut short is refused: the reader's `ffio_read_size` fails.
//! - Every read past the end of the input gives zero, as `avio_rb32` does at end of file, for the fields and the last byte.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The shortest input the probe accepts (`buf_size < 132` is refused).
pub const MIN_PROBE_LEN: usize = 132;
/// The tag at 65: `FSSD`.
pub const FSSD: [u8; 4] = *b"FSSD";
/// The tag at 128: `HCOM`.
pub const HCOM: [u8; 4] = *b"HCOM";
/// The sample rate the divisor scales: `22050 / divisor`.
pub const BASE_RATE: u32 = 22_050;
/// The block align the reader sets.
pub const BLOCK_ALIGN: u32 = 4;
/// The dictionary entry size in bytes.
pub const ENTRY_LEN: usize = 4;

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HcomHeader {
    /// Channels: 1.
    pub channels: u32,
    /// Sample rate: `22050 / divisor`.
    pub sample_rate: u32,
    /// The compression type (0 or 1).
    pub compress_type: u32,
    /// The dictionary entry count (16 bits).
    pub dict_entries: u16,
    /// The extradata the reader builds: the entry count, the compression type, the dictionary and the last byte.
    pub extradata: Vec<u8>,
    /// Where the audio starts: after the last byte read.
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

fn be16(data: &[u8], at: usize) -> u16 {
    u16::from_be_bytes(read_bytes::<2>(data, at))
}

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the input is at least [`MIN_PROBE_LEN`] bytes, `FSSD` is at 65 and `HCOM` at
/// 128; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.len() < MIN_PROBE_LEN {
        return 0;
    }
    if read_bytes::<4>(data, 65) == FSSD && read_bytes::<4>(data, 128) == HCOM {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the HCOM header.
///
/// # Errors
///
/// [`Malformed`] when the compression type is above 1, the divisor is 0 or above 4, or the file ends inside the
/// dictionary.
pub fn parse(data: &[u8]) -> Result<HcomHeader, Malformed> {
    let compress_type = be32(data, 140);
    if compress_type > 1 {
        return Err(Malformed::new(140, "HCOM compression type above 1"));
    }
    let divisor = be32(data, 144);
    if divisor == 0 || divisor > 4 {
        return Err(Malformed::new(144, "HCOM divisor out of range 1 to 4"));
    }
    let dict_entries = be16(data, 148);
    let dict_len = usize::from(dict_entries) * ENTRY_LEN;
    let dict_end = 150usize
        .checked_add(dict_len)
        .ok_or_else(|| Malformed::new(150, "HCOM dictionary offset overflows"))?;
    if dict_end > data.len() {
        return Err(Malformed::new(150, "HCOM dictionary cut short"));
    }
    let mut extradata = Vec::with_capacity(dict_len + 7);
    extradata.extend_from_slice(&dict_entries.to_be_bytes());
    extradata.extend_from_slice(&compress_type.to_be_bytes());
    extradata.extend_from_slice(data.get(150..dict_end).unwrap_or(&[]));
    // The reader skips one byte after the dictionary and then reads the next.
    extradata.push(read_bytes::<1>(data, dict_end + 1)[0]);
    Ok(HcomHeader {
        channels: 1,
        sample_rate: BASE_RATE / divisor,
        compress_type,
        dict_entries,
        extradata,
        data_offset: (dict_end + 2) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An HCOM file of `len` bytes with the given divisor, compression type and dictionary entries.
    fn file(divisor: u32, compress: u32, entries: u16, len: usize) -> Vec<u8> {
        let mut out = vec![0x91u8; len.max(MIN_PROBE_LEN)];
        out[65..69].copy_from_slice(&FSSD);
        out[128..132].copy_from_slice(&HCOM);
        out[140..144].copy_from_slice(&compress.to_be_bytes());
        out[144..148].copy_from_slice(&divisor.to_be_bytes());
        out[148..150].copy_from_slice(&entries.to_be_bytes());
        out
    }

    #[test]
    fn header_reads_the_rate_from_the_divisor_and_builds_the_extradata() {
        let header = parse(&file(2, 1, 8, 0x200)).expect("header");
        assert_eq!(header.channels, 1);
        assert_eq!(header.sample_rate, 11_025);
        assert_eq!(header.compress_type, 1);
        assert_eq!(header.dict_entries, 8);
        assert_eq!(header.extradata.len(), 8 * 4 + 7);
        assert_eq!(&header.extradata[0..2], &8u16.to_be_bytes());
        assert_eq!(header.data_offset, 150 + 32 + 2);
    }

    #[test]
    fn every_divisor_from_one_to_four_is_accepted() {
        for (divisor, rate) in [(1u32, 22_050u32), (2, 11_025), (3, 7_350), (4, 5_512)] {
            assert_eq!(parse(&file(divisor, 0, 4, 0x200)).expect("header").sample_rate, rate);
        }
    }

    #[test]
    fn divisor_zero_or_above_four_and_compression_above_one_are_refused() {
        assert!(parse(&file(0, 0, 4, 0x200)).is_err(), "divisor zero");
        assert!(parse(&file(5, 0, 4, 0x200)).is_err(), "divisor five");
        assert!(parse(&file(1, 2, 4, 0x200)).is_err(), "compression type two");
    }

    #[test]
    fn a_dictionary_cut_short_is_refused() {
        assert!(parse(&file(1, 0, 16, 150 + 10)).is_err(), "dictionary cut");
        assert!(
            parse(&file(1, 0, 0, 150)).is_ok(),
            "no dictionary: the last byte reads zero"
        );
    }

    #[test]
    fn probe_needs_both_tags_and_the_minimum_length() {
        assert_eq!(probe_score(&file(1, 0, 4, 0x200)), PROBE_SCORE);
        assert_eq!(probe_score(&file(1, 0, 4, 0x200)[..131]), 0, "shorter than 132");
        let mut no_hcom = file(1, 0, 4, 0x200);
        no_hcom[128] = b'X';
        assert_eq!(probe_score(&no_hcom), 0, "HCOM missing");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
