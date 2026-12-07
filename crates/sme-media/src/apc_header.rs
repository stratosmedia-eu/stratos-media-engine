// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Anssi Hannula <anssi.hannula@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported the CRYO APC probe and 32-byte header reader to Rust, 2026-11-01.
// Derived from: ffmpeg/libavformat/apc.c @ 1041abdc962f

//! The CRYO APC header: what `apc_probe` and `apc_read_header` (`libavformat/apc.c`) make of a file.
//! **Not wired** into `sme probe` yet.
//!
//! An APC file starts with `CRYO_APC` (the probe reads the first eight bytes; the reader then reads `CRYO`, `_APC` and
//! `1.20`). The header is 32 bytes of little-endian words: the sample count (not kept by the reader), the sample rate, the
//! eight bytes of ADPCM predictor values (kept as extradata), and a flag word that makes the stream stereo when set. The
//! audio is IMA APC ADPCM: 4 bits per sample, block align 1, bit rate `bits * channels * sample_rate`. The reader sets no
//! duration, so none is computed here. Packets (`apc_read_packet`, 4096 bytes at a time) are not read here.
//!
//! Differences to the reader: the sample rate is kept as the C `int` it is, and zero or negative values are not refused by
//! the reader either; a header cut by the end of the file is malformed.

use crate::malformed::{Malformed, Result};

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The magic the probe checks: `CRYO_APC`.
pub const MAGIC: &[u8; 8] = b"CRYO_APC";
/// Bytes in the header read by the reader.
pub const HEADER_SIZE: usize = 32;
/// Bytes of ADPCM predictor values the reader keeps as extradata.
const EXTRADATA_BYTES: usize = 8;
/// Bits per sample of IMA APC.
const BITS_PER_SAMPLE: u32 = 4;

/// What the reader makes of an APC header.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApcHeader {
    /// Sample count as stored (not kept by the reader; reported for the caller).
    pub sample_count: u32,
    /// Sample rate in Hz, kept as the C `int` the reader stores.
    pub sample_rate: i32,
    /// 1 for mono, 2 when the flag word is non-zero.
    pub channels: u32,
    /// Bits per coded sample: always 4.
    pub bits_per_coded_sample: u32,
    /// Block align: always 1.
    pub block_align: u32,
    /// Bit rate: `4 * channels * sample_rate`, in 64-bit signed arithmetic.
    pub bit_rate: i64,
    /// The predictor values, kept as extradata.
    pub extra_data: [u8; EXTRADATA_BYTES],
    /// Offset of the first packet: the end of the header.
    pub data_offset: u64,
}

/// The probe score: [`PROBE_SCORE`] when the buffer starts with `CRYO_APC`, else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..MAGIC.len()) == Some(&MAGIC[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

fn word(data: &[u8], at: usize) -> Option<[u8; 4]> {
    data.get(at..at.checked_add(4)?)?.try_into().ok()
}

/// Parses the 32-byte APC header.
///
/// # Errors
///
/// [`Malformed`] when `data` is shorter than 32 bytes.
pub fn parse(data: &[u8]) -> Result<ApcHeader> {
    let cut = |at: usize| Malformed::new(at.min(data.len()) as u64, "APC header cut by the end of the file");
    let sample_count = u32::from_le_bytes(word(data, 12).ok_or_else(|| cut(12))?);
    let sample_rate = i32::from_le_bytes(word(data, 16).ok_or_else(|| cut(16))?);
    let extra_data: [u8; EXTRADATA_BYTES] = data
        .get(20..20 + EXTRADATA_BYTES)
        .and_then(|b| b.try_into().ok())
        .ok_or_else(|| cut(20))?;
    let flag = u32::from_le_bytes(word(data, 28).ok_or_else(|| cut(28))?);
    let channels = if flag != 0 { 2 } else { 1 };
    let bit_rate = i64::from(BITS_PER_SAMPLE) * i64::from(channels) * i64::from(sample_rate);
    Ok(ApcHeader {
        sample_count,
        sample_rate,
        channels,
        bits_per_coded_sample: BITS_PER_SAMPLE,
        block_align: 1,
        bit_rate,
        extra_data,
        data_offset: HEADER_SIZE as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An APC header with the given rate and channel flag, followed by `body`.
    fn file(rate: i32, flag: u32, body: &[u8]) -> Vec<u8> {
        let mut out = b"CRYO".to_vec();
        out.extend_from_slice(b"_APC");
        out.extend_from_slice(b"1.20");
        out.extend_from_slice(&8000u32.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.extend_from_slice(&[1, 2, 3, 4, 5, 6, 7, 8]);
        out.extend_from_slice(&flag.to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    #[test]
    fn mono_header_matches_the_reference() {
        // ffprobe on a hand-built file: adpcm_ima_apc, sample_rate=22050, channels=1, bit_rate=88200, bits_per_sample=4
        let header = parse(&file(22050, 0, &[0; 4000])).unwrap();
        assert_eq!(header.channels, 1);
        assert_eq!(header.sample_rate, 22050);
        assert_eq!(header.bit_rate, 88_200);
        assert_eq!(header.extra_data, [1, 2, 3, 4, 5, 6, 7, 8]);
        assert_eq!(header.data_offset, 32);
        assert_eq!(header.block_align, 1);
    }

    #[test]
    fn stereo_flag_gives_two_channels() {
        // ffprobe: sample_rate=32000 channels=2 bit_rate=256000
        let header = parse(&file(32000, 1, &[0; 4000])).unwrap();
        assert_eq!(header.channels, 2);
        assert_eq!(header.bit_rate, 256_000);
        assert_eq!(parse(&file(32000, 0x8000_0000, &[])).unwrap().channels, 2);
    }

    #[test]
    fn probe_needs_the_full_magic() {
        assert_eq!(probe_score(&file(22050, 0, &[])), PROBE_SCORE);
        assert_eq!(probe_score(b"CRYO_AP"), 0);
        assert_eq!(probe_score(b"CRYO_ABC"), 0);
    }

    #[test]
    fn truncated_headers_are_malformed() {
        let full = file(22050, 0, &[]);
        for end in 0..HEADER_SIZE {
            assert!(parse(&full[..end]).is_err(), "truncated at {end} must fail");
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..64)) {
            let _ = probe_score(&bytes);
            let _ = parse(&bytes);
        }
    }
}
