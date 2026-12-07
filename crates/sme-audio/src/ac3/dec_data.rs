// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007 Bartlomiej Wolowiec <bartek.wolowiec@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported to Rust, tables built at compile time, 2026-10-30.
// Derived from: ffmpeg/libavcodec/ac3dec_data.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3dec_data.h @ 1041abdc962f
//! Decoder tables taken from the AC-3 specification or derived from it (`ac3dec_data.c`): the ungrouping of
//! mantissas and exponents, the dequantisation values and the default downmix coefficients.

/// `SYMMETRIC_DEQUANT(code, levels)`: `((code - (levels >> 1)) * (1 << 24)) / levels`, C integer division.
fn symmetric_dequant(code: i32, levels: i32) -> i32 {
    ((code - (levels >> 1)) * (1 << 24)) / levels
}

/// Ungroups 3 values stored in 7 bits (exponents and bap=2 mantissas): `[i / 25, (i % 25) / 5, (i % 25) % 5]`
/// (`ff_ac3_ungroup_3_in_7_bits_tab`, which C fills at run time); `None` for a code of 128 or more.
pub fn ungroup_3_in_7_bits(code: usize) -> Option<[u8; 3]> {
    if code >= 128 {
        return None;
    }
    let digit = |v: usize| u8::try_from(v).unwrap_or(0);
    Some([digit(code / 25), digit((code % 25) / 5), digit((code % 25) % 5)])
}

/// Ungroups 3 values stored in 5 bits (bap=1 mantissas and E-AC-3 gain adaptive quantisation): `{ i / 9, (i % 9) / 3,
/// (i % 9) % 3 }` (`ff_ac3_ungroup_3_in_5_bits_tab`); `None` for a code of 32 or more.
pub fn ungroup_3_in_5_bits(code: usize) -> Option<[u8; 3]> {
    if code >= 32 {
        return None;
    }
    let digit = |v: usize| u8::try_from(v).unwrap_or(0);
    Some([digit(code / 9), digit((code % 9) / 3), digit((code % 9) % 3)])
}

/// Most spectral extension bands (`SPX_MAX_BANDS`).
pub const SPX_MAX_BANDS: usize = 17;

/// Hybrid bit allocation pointer table of channels that use AHT (`ff_eac3_hebap_tab`, E-AC-3 Table E3.1).
pub const HEBAP_TAB: [u8; 64] = [
    0, 1, 2, 3, 4, 5, 6, 7, 8, 8, //
    8, 8, 9, 9, 9, 10, 10, 10, 10, 11, //
    11, 11, 11, 12, 12, 12, 12, 13, 13, 13, //
    13, 14, 14, 14, 14, 15, 15, 15, 15, 16, //
    16, 16, 16, 17, 17, 17, 17, 18, 18, 18, //
    18, 18, 18, 18, 18, 19, 19, 19, 19, 19, //
    19, 19, 19, 19,
];

/// Default spectral extension banding structure (`ff_eac3_default_spx_band_struct`, Table E2.15).
pub const DEFAULT_SPX_BAND_STRUCT: [u8; SPX_MAX_BANDS] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 0, 1, 0, 1, 0, 1];

/// The three bap=1 mantissas of a 5-bit group (`ff_ac3_bap1_mantissas`, with `ff_ac3_ungroup_3_in_5_bits_tab[i]` =
/// `{ i / 9, (i % 9) / 3, (i % 9) % 3 }`); `None` for a code of 32 or more.
pub fn bap1_mantissas(code: usize) -> Option<[i32; 3]> {
    if code >= 32 {
        return None;
    }
    let level = |v: usize| symmetric_dequant(i32::try_from(v).unwrap_or(0), 3);
    Some([level(code / 9), level((code % 9) / 3), level((code % 9) % 3)])
}

/// The three bap=2 mantissas of a 7-bit group (`ff_ac3_bap2_mantissas`); `None` for a code of 128 or more.
pub fn bap2_mantissas(code: usize) -> Option<[i32; 3]> {
    let [a, b, c] = ungroup_3_in_7_bits(code)?;
    Some([a, b, c].map(|v| symmetric_dequant(i32::from(v), 5)))
}

/// The bap=3 mantissa of a 3-bit code, Table 7.21 (`ff_ac3_bap3_mantissas`; code 7 is the zero padding entry).
pub fn bap3_mantissa(code: usize) -> i32 {
    if code < 7 {
        symmetric_dequant(i32::try_from(code).unwrap_or(0), 7)
    } else {
        0
    }
}

/// The two bap=4 mantissas of a 7-bit group (`ff_ac3_bap4_mantissas`); `None` for a code of 128 or more.
pub fn bap4_mantissas(code: usize) -> Option<[i32; 2]> {
    if code >= 128 {
        return None;
    }
    let level = |v: usize| symmetric_dequant(i32::try_from(v).unwrap_or(0), 11);
    Some([level(code / 11), level(code % 11)])
}

/// The bap=5 mantissa of a 4-bit code, Table 7.23 (`ff_ac3_bap5_mantissas`; code 15 is the zero padding entry).
pub fn bap5_mantissa(code: usize) -> i32 {
    if code < 15 {
        symmetric_dequant(i32::try_from(code).unwrap_or(0), 15)
    } else {
        0
    }
}

/// Quantizer per bap: levels for symmetric, bits for asymmetric (Table 7.18, `ff_ac3_quantization_tab`).
pub const QUANTIZATION_TAB: [u8; 16] = [0, 3, 5, 7, 11, 15, 5, 6, 7, 8, 9, 10, 11, 12, 14, 16];

/// Default stereo downmix coefficients as indices into `GAIN_LEVELS`, per channel mode and channel
/// (A/52 section 7.8.2, `ff_ac3_default_coeffs`); unused entries are zero.
pub const DEFAULT_COEFFS: [[[u8; 2]; 5]; 8] = [
    [[2, 7], [7, 2], [0, 0], [0, 0], [0, 0]],
    [[4, 4], [0, 0], [0, 0], [0, 0], [0, 0]],
    [[2, 7], [7, 2], [0, 0], [0, 0], [0, 0]],
    [[2, 7], [5, 5], [7, 2], [0, 0], [0, 0]],
    [[2, 7], [7, 2], [6, 6], [0, 0], [0, 0]],
    [[2, 7], [5, 5], [7, 2], [8, 8], [0, 0]],
    [[2, 7], [7, 2], [6, 7], [7, 6], [0, 0]],
    [[2, 7], [5, 5], [7, 2], [6, 7], [7, 6]],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn ungroup_3_in_5_bits_is_ffmpegs_table() {
        // `ff_ac3_ungroup_3_in_5_bits_tab` rows 0, 8, 9, 17, 26, 27 and 31 of ac3dec_data.c
        let expect = [
            (0, [0, 0, 0]),
            (8, [0, 2, 2]),
            (9, [1, 0, 0]),
            (17, [1, 2, 2]),
            (26, [2, 2, 2]),
            (27, [3, 0, 0]),
            (31, [3, 1, 1]),
        ];
        for (code, row) in expect {
            assert_eq!(ungroup_3_in_5_bits(code), Some(row), "code {code}");
        }
        assert_eq!(ungroup_3_in_5_bits(32), None);
    }

    #[test]
    fn hebap_table_is_monotonic_and_ends_at_19() {
        assert!(HEBAP_TAB.windows(2).all(|w| w[0] <= w[1]));
        assert_eq!(HEBAP_TAB[63], 19);
        assert_eq!(HEBAP_TAB[8], 8);
        assert_eq!(HEBAP_TAB[54], 18);
        assert_eq!(HEBAP_TAB[55], 19);
        assert_eq!(DEFAULT_SPX_BAND_STRUCT.len(), SPX_MAX_BANDS);
    }

    #[test]
    fn ungroup_covers_every_code() {
        assert_eq!(ungroup_3_in_7_bits(124), Some([4, 4, 4]));
        assert_eq!(
            ungroup_3_in_7_bits(127),
            Some([5, 0, 2]),
            "codes above 124 are never used but the table has them"
        );
        assert_eq!(ungroup_3_in_7_bits(128), None);
        for code in 0..125 {
            let [a, b, c] = ungroup_3_in_7_bits(code).unwrap();
            assert_eq!(usize::from(a) * 25 + usize::from(b) * 5 + usize::from(c), code);
        }
    }

    #[test]
    fn symmetric_dequantisation_values() {
        // Table 7.19: three levels -1/3, 0, +1/3 of full scale 2^24, truncated toward zero like C
        assert_eq!(bap1_mantissas(0), Some([-(1 << 24) / 3; 3]));
        assert_eq!(bap1_mantissas(13), Some([0; 3]));
        // code 31 = 3, 1, 1 in base 3 digits (the leading 3 is outside the valid range but the table has it)
        assert_eq!(bap1_mantissas(31).unwrap()[0], 2 * (1 << 24) / 3);
        assert_eq!(bap1_mantissas(32), None);
        assert_eq!(bap3_mantissa(3), 0);
        assert_eq!(bap3_mantissa(0), -3 * (1 << 24) / 7);
        assert_eq!(bap3_mantissa(7), 0, "padding entry");
        assert_eq!(bap5_mantissa(7), 0);
        assert_eq!(bap5_mantissa(15), 0, "padding entry");
        assert_eq!(bap4_mantissas(5 * 11 + 5), Some([0, 0]));
        assert_eq!(bap4_mantissas(128), None);
        assert_eq!(bap2_mantissas(62).unwrap()[1], 0);
    }
}
