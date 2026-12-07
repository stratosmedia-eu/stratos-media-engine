// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2008 Peter Ross
// Copyright (c) Stratos Contributors. Modified: ported to Rust, 2026-10-30.
// Derived from: ffmpeg/libavcodec/ac3tab.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3tab.h @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3_channel_layout_tab.h @ 1041abdc962f
// Derived from: ffmpeg/libavutil/channel_layout.h @ 1041abdc962f
//! Tables taken directly from the AC-3 specification (ATSC A/52), `ac3tab.c`.

use super::bit_alloc_tab;
use super::defs::{
    LEVEL_MINUS_1POINT5DB, LEVEL_MINUS_3DB, LEVEL_MINUS_4POINT5DB, LEVEL_MINUS_6DB, LEVEL_MINUS_9DB, LEVEL_ONE,
    LEVEL_PLUS_1POINT5DB, LEVEL_PLUS_3DB, LEVEL_ZERO,
};

/// Possible frame sizes in 16-bit words per frame size code and sample rate code
/// (ATSC A/52 Table 5.18, `ff_ac3_frame_size_tab`).
pub const FRAME_SIZE_TAB: [[u16; 3]; 38] = [
    [64, 69, 96],
    [64, 70, 96],
    [80, 87, 120],
    [80, 88, 120],
    [96, 104, 144],
    [96, 105, 144],
    [112, 121, 168],
    [112, 122, 168],
    [128, 139, 192],
    [128, 140, 192],
    [160, 174, 240],
    [160, 175, 240],
    [192, 208, 288],
    [192, 209, 288],
    [224, 243, 336],
    [224, 244, 336],
    [256, 278, 384],
    [256, 279, 384],
    [320, 348, 480],
    [320, 349, 480],
    [384, 417, 576],
    [384, 418, 576],
    [448, 487, 672],
    [448, 488, 672],
    [512, 557, 768],
    [512, 558, 768],
    [640, 696, 960],
    [640, 697, 960],
    [768, 835, 1152],
    [768, 836, 1152],
    [896, 975, 1344],
    [896, 976, 1344],
    [1024, 1114, 1536],
    [1024, 1115, 1536],
    [1152, 1253, 1728],
    [1152, 1254, 1728],
    [1280, 1393, 1920],
    [1280, 1394, 1920],
];

/// Full-bandwidth channels per audio coding mode (ATSC A/52 Table 5.8, `ff_ac3_channels_tab`).
pub const CHANNELS_TAB: [u8; 8] = [2, 1, 2, 3, 3, 4, 4, 5];

/// Speaker mask (`AV_CH_*`) of the full-bandwidth channels per audio coding mode (`ff_ac3_channel_layout_tab`):
/// dual mono and stereo are L+R, mono is C, then L+C+R, L+R+S, L+C+R+S, quad (side), 5.0 (side).
pub const CHANNEL_LAYOUT_TAB: [u16; 8] = [3, 4, 3, 7, 0x103, 0x107, 0x603, 0x607];

/// Remaps channels from AC-3 order to the output (SMPTE) order, `[channel_mode][lfe][channel]`
/// (`ff_ac3_dec_channel_map`).
pub const DEC_CHANNEL_MAP: [[[u8; 6]; 2]; 8] = [
    [[0, 1, 0, 0, 0, 0], [0, 1, 2, 0, 0, 0]],
    [[0, 0, 0, 0, 0, 0], [0, 1, 0, 0, 0, 0]],
    [[0, 1, 0, 0, 0, 0], [0, 1, 2, 0, 0, 0]],
    [[0, 2, 1, 0, 0, 0], [0, 2, 1, 3, 0, 0]],
    [[0, 1, 2, 0, 0, 0], [0, 1, 3, 2, 0, 0]],
    [[0, 2, 1, 3, 0, 0], [0, 2, 1, 4, 3, 0]],
    [[0, 1, 2, 3, 0, 0], [0, 1, 4, 2, 3, 0]],
    [[0, 2, 1, 3, 4, 0], [0, 2, 1, 5, 3, 4]],
];

/// Possible sample rates, indexed by `fscod`; the fourth entry is the reserved code (`ff_ac3_sample_rate_tab`).
pub const SAMPLE_RATE_TAB: [u32; 4] = [48000, 44100, 32000, 0];

/// Possible bit rates in kb/s (`ff_ac3_bitrate_tab`).
pub const BITRATE_TAB: [u16; 19] = [
    32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
];

/// Bin locations of the rematrixing bands (A/52 section 7.5.2, `ff_ac3_rematrix_band_tab`).
pub const REMATRIX_BAND_TAB: [u8; 5] = [13, 25, 37, 61, 253];

/// Default coupling banding structure (E-AC-3 Table E2.16, `ff_eac3_default_cpl_band_struct`).
pub const EAC3_DEFAULT_CPL_BAND_STRUCT: [u8; 18] = [0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 1, 0, 1, 1, 1, 1, 1];

/// Bit allocation pointer for each quantised masking offset (`ff_ac3_bap_tab`).
pub const BAP_TAB: [u8; 64] = [
    0, 1, 1, 1, 1, 1, 2, 2, 3, 3, 3, 4, 4, 5, 5, 6, 6, 6, 6, 7, 7, 7, 7, 8, 8, 8, 8, 9, 9, 9, 9, 10, 10, 10, 10, 11,
    11, 11, 11, 12, 12, 12, 12, 13, 13, 13, 13, 14, 14, 14, 14, 14, 14, 14, 14, 15, 15, 15, 15, 15, 15, 15, 15, 15,
];

/// Slow decay per `sdcycod` (`ff_ac3_slow_decay_tab`).
pub const SLOW_DECAY_TAB: [u8; 4] = [0x0f, 0x11, 0x13, 0x15];

/// Fast decay per `fdcycod` (`ff_ac3_fast_decay_tab`).
pub const FAST_DECAY_TAB: [u8; 4] = [0x3f, 0x53, 0x67, 0x7b];

/// Slow gain per `sgaincod` (`ff_ac3_slow_gain_tab`).
pub const SLOW_GAIN_TAB: [u16; 4] = [0x540, 0x4d8, 0x478, 0x410];

/// Decibels per bit per `dbpbcod` (`ff_ac3_db_per_bit_tab`).
pub const DB_PER_BIT_TAB: [u16; 4] = [0x000, 0x700, 0x900, 0xb00];

/// Noise floor per `floorcod` (`ff_ac3_floor_tab`).
pub const FLOOR_TAB: [i16; 8] = [0x2f0, 0x2b0, 0x270, 0x230, 0x1f0, 0x170, 0x0f0, -0x800];

/// Fast gain per `fgaincod` (`ff_ac3_fast_gain_tab`).
pub const FAST_GAIN_TAB: [u16; 8] = [0x080, 0x100, 0x180, 0x200, 0x280, 0x300, 0x380, 0x400];

/// Adjustments in dB gain (`ff_ac3_gain_levels`).
pub const GAIN_LEVELS: [f32; 9] = [
    LEVEL_PLUS_3DB,
    LEVEL_PLUS_1POINT5DB,
    LEVEL_ONE,
    LEVEL_MINUS_1POINT5DB,
    LEVEL_MINUS_3DB,
    LEVEL_MINUS_4POINT5DB,
    LEVEL_MINUS_6DB,
    LEVEL_ZERO,
    LEVEL_MINUS_9DB,
];

/// Starting frequency coefficient bin for each critical band (`ff_ac3_band_start_tab`).
pub const BAND_START_TAB: [u8; 51] = bit_alloc_tab::BAND_START_TAB;

/// Maps each frequency coefficient bin to the critical band that contains it (`ff_ac3_bin_to_band_tab`).
pub const BIN_TO_BAND_TAB: [u8; 253] = bit_alloc_tab::BIN_TO_BAND_TAB;

/// `ff_eac3_custom_channel_map_locations`: for each bit of a dependent substream's 16-bit custom channel map
/// (MSB first) whether it names a single channel (`true`) or a pair or group (`false`), and the speaker mask
/// (`AV_CH_*`) it adds to the layout.
pub const EAC3_CUSTOM_CHANNEL_MAP_LOCATIONS: [(bool, u64); 16] = [
    (true, 1 << 0),                 // AV_CH_FRONT_LEFT
    (true, 1 << 2),                 // AV_CH_FRONT_CENTER
    (true, 1 << 1),                 // AV_CH_FRONT_RIGHT
    (true, 1 << 9),                 // AV_CH_SIDE_LEFT
    (true, 1 << 10),                // AV_CH_SIDE_RIGHT
    (false, (1 << 6) | (1 << 7)),   // AV_CH_FRONT_LEFT_OF_CENTER | AV_CH_FRONT_RIGHT_OF_CENTER
    (false, (1 << 4) | (1 << 5)),   // AV_CH_BACK_LEFT | AV_CH_BACK_RIGHT
    (false, 1 << 8),                // AV_CH_BACK_CENTER
    (false, 1 << 11),               // AV_CH_TOP_CENTER
    (false, (1 << 33) | (1 << 34)), // AV_CH_SURROUND_DIRECT_LEFT | AV_CH_SURROUND_DIRECT_RIGHT
    (false, (1 << 31) | (1 << 32)), // AV_CH_WIDE_LEFT | AV_CH_WIDE_RIGHT
    (false, (1 << 12) | (1 << 14)), // AV_CH_TOP_FRONT_LEFT | AV_CH_TOP_FRONT_RIGHT
    (false, 1 << 13),               // AV_CH_TOP_FRONT_CENTER
    (false, (1 << 15) | (1 << 17)), // AV_CH_TOP_BACK_LEFT | AV_CH_TOP_BACK_RIGHT
    (false, 1 << 35),               // AV_CH_LOW_FREQUENCY_2
    (true, 1 << 3),                 // AV_CH_LOW_FREQUENCY
];

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ac3::bit_alloc_tab::{HEARING_THRESHOLD_TAB, LOG_ADD_TAB};
    use crate::ac3::defs::AC3_CRITICAL_BANDS;
    use crate::ac3::eac3_data::{BITS_VS_HEBAP, FRM_EXPSTR, GAQ_REMAP_1, SPX_ATTEN_TAB, VQ_HEBAP4, mantissa_vq};

    #[test]
    fn frame_sizes_follow_the_bit_rates() {
        // A/52 Table 5.18: at 48 kHz a frame of W words carries 1536 samples, so bit rate = W * 16 * 48000 / 1536.
        for (code, row) in FRAME_SIZE_TAB.iter().enumerate() {
            let kbps = u32::from(BITRATE_TAB[code / 2]);
            assert_eq!(
                u32::from(row[0]) * 16 * 48000 / 1536,
                kbps * 1000,
                "code {code} at 48 kHz"
            );
            // 32 kHz frames are 3/2 as long; 44.1 kHz frames are rounded down, odd codes one word longer.
            assert_eq!(u32::from(row[2]), u32::from(row[0]) * 3 / 2, "code {code} at 32 kHz");
            let words_441 = u64::from(kbps) * 1000 * 1536 / (44100 * 16) + (code as u64 % 2);
            assert_eq!(u64::from(row[1]), words_441, "code {code} at 44.1 kHz");
        }
    }

    #[test]
    fn band_tables_are_consistent_with_each_other() {
        assert_eq!(BAND_START_TAB.len(), AC3_CRITICAL_BANDS + 1);
        assert_eq!(usize::from(BAND_START_TAB[AC3_CRITICAL_BANDS]), BIN_TO_BAND_TAB.len());
        for band in 0..AC3_CRITICAL_BANDS {
            for bin in BAND_START_TAB[band]..BAND_START_TAB[band + 1] {
                assert_eq!(usize::from(BIN_TO_BAND_TAB[usize::from(bin)]), band, "bin {bin}");
            }
        }
    }

    #[test]
    fn spec_values_spot_check() {
        assert_eq!(SAMPLE_RATE_TAB, [48000, 44100, 32000, 0]);
        assert_eq!(CHANNELS_TAB[7], 5);
        assert_eq!(BAP_TAB[0], 0);
        assert_eq!(BAP_TAB[63], 15);
        assert_eq!(FLOOR_TAB[7], -2048);
        assert_eq!(REMATRIX_BAND_TAB, [13, 25, 37, 61, 253]);
        assert_eq!(DEC_CHANNEL_MAP[7][1], [0, 2, 1, 5, 3, 4]);
        assert_eq!(GAIN_LEVELS[2], 1.0);
        assert_eq!(GAIN_LEVELS[7], 0.0);
        assert_eq!(GAIN_LEVELS[6], 0.5);
        for (a, b) in GAIN_LEVELS.iter().zip([
            2.0_f64.sqrt(),
            1.1892071150027209,
            1.0,
            0.8408964152537145,
            0.5_f64.sqrt(),
        ]) {
            assert_eq!(*a, b as f32);
        }
    }

    #[test]
    fn channel_map_locations_name_at_most_the_documented_speakers() {
        let singles: Vec<_> = EAC3_CUSTOM_CHANNEL_MAP_LOCATIONS
            .iter()
            .filter(|(single, _)| *single)
            .collect();
        assert_eq!(singles.len(), 6);
        assert!(singles.iter().all(|(_, mask)| mask.count_ones() == 1));
        assert!(
            EAC3_CUSTOM_CHANNEL_MAP_LOCATIONS
                .iter()
                .all(|(single, mask)| *single || mask.count_ones() >= 1)
        );
    }

    #[test]
    fn generated_tables_have_the_counts_and_the_edges_of_the_c_source() {
        assert_eq!(LOG_ADD_TAB[0], 0x40);
        assert_eq!(LOG_ADD_TAB[259], 0);
        assert!(
            LOG_ADD_TAB.windows(2).all(|w| w[0] >= w[1]),
            "log-add must not increase"
        );
        assert_eq!(HEARING_THRESHOLD_TAB[0], [0x04d0, 0x04f0, 0x0580]);
        assert_eq!(HEARING_THRESHOLD_TAB[49], [0x0840, 0x0840, 0x04e0]);
        assert_eq!(BITS_VS_HEBAP[19], 16);
        assert_eq!(GAQ_REMAP_1[0], 4681);
        // vq_hebap4 lists 31 of its 32 rows in the C source; the last stays zero.
        assert_eq!(VQ_HEBAP4[30], [7788, 1462, 18395, 15296, -15763, -1131]);
        assert_eq!(VQ_HEBAP4[31], [0; 6]);
        assert_eq!(FRM_EXPSTR[0], [1, 0, 0, 0, 0, 0]);
        assert_eq!(FRM_EXPSTR[31], [3; 6]);
        assert_eq!(mantissa_vq(5).map(<[_]>::len), Some(128));
        assert_eq!(mantissa_vq(7).map(<[_]>::len), Some(512));
        assert!(mantissa_vq(0).is_none() && mantissa_vq(8).is_none());
        // pow(2, (bin + 1) * (code + 1) / -15)
        for (code, row) in SPX_ATTEN_TAB.iter().enumerate() {
            for (bin, value) in row.iter().enumerate() {
                let expected = 2.0_f64.powf(((bin + 1) * (code + 1)) as f64 / -15.0) as f32;
                assert!(
                    (value - expected).abs() <= f32::EPSILON * expected,
                    "code {code} bin {bin}"
                );
            }
        }
    }
}
