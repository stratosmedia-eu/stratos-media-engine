// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Kartikey Mahendra BHATT (bhattkm at gmail dot com)
// Copyright (c) 2007-2008 Bartlomiej Wolowiec <bartek.wolowiec@gmail.com>
// Copyright (c) 2007 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
// Derived from: ffmpeg/libavcodec/ac3dec.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3tab.c @ 1041abdc962f

//! E-AC-3 output channel masks from independent and dependent sync headers.

use crate::ac3_header::Ac3Header;
use crate::malformed::{Malformed, Result};

/// Maximum dependent frames accepted for one independent frame.
const MAX_DEPENDENT_FRAMES: usize = 8;

/// `ff_eac3_custom_channel_map_locations[][1]`, indexed by channel-map bit from MSB to LSB.
const CHANNEL_LOCATIONS: [u64; 16] = [
    1 << 0,                // AV_CH_FRONT_LEFT
    1 << 2,                // AV_CH_FRONT_CENTER
    1 << 1,                // AV_CH_FRONT_RIGHT
    1 << 9,                // AV_CH_SIDE_LEFT
    1 << 10,               // AV_CH_SIDE_RIGHT
    (1 << 6) | (1 << 7),   // AV_CH_FRONT_LEFT_OF_CENTER | AV_CH_FRONT_RIGHT_OF_CENTER
    (1 << 4) | (1 << 5),   // AV_CH_BACK_LEFT | AV_CH_BACK_RIGHT
    1 << 8,                // AV_CH_BACK_CENTER
    1 << 11,               // AV_CH_TOP_CENTER
    (1 << 33) | (1 << 34), // AV_CH_SURROUND_DIRECT_LEFT | AV_CH_SURROUND_DIRECT_RIGHT
    (1 << 31) | (1 << 32), // AV_CH_WIDE_LEFT | AV_CH_WIDE_RIGHT
    (1 << 12) | (1 << 14), // AV_CH_TOP_FRONT_LEFT | AV_CH_TOP_FRONT_RIGHT
    1 << 13,               // AV_CH_TOP_FRONT_CENTER
    (1 << 15) | (1 << 17), // AV_CH_TOP_BACK_LEFT | AV_CH_TOP_BACK_RIGHT
    1 << 35,               // AV_CH_LOW_FREQUENCY_2
    1 << 3,                // AV_CH_LOW_FREQUENCY
];

/// Combines the independent frame's layout with channel locations from dependent frames.
pub fn layout_mask(independent: &Ac3Header, dependents: &[Ac3Header]) -> Result<u64> {
    if dependents.len() > MAX_DEPENDENT_FRAMES {
        return Err(Malformed::new(0, "too many E-AC-3 dependent frames").into());
    }
    // Each dependent frame's layout is the independent frame's plus its own map (`ac3_decode_frame` starts from
    // `ich_layout` per dependent frame): the last dependent frame's is the one the decoder reports.
    let base = u64::from(independent.channel_layout_mask);
    let mut layout = base;
    for dependent in dependents {
        layout = base;
        if dependent.frame_type != Some(1) {
            return Err(Malformed::new(0, "E-AC-3 channel map is not from a dependent frame").into());
        }
        if let Some(channel_map) = dependent.channel_map {
            for (index, location) in CHANNEL_LOCATIONS.iter().enumerate() {
                let shift = 15_usize
                    .checked_sub(index)
                    .ok_or(Malformed::new(0, "invalid E-AC-3 map index"))?;
                if u32::from(channel_map) & (1_u32 << shift) != 0 {
                    layout |= location;
                }
            }
        }
    }
    if layout.count_ones() > 16 {
        return Err(Malformed::new(0, "E-AC-3 layout exceeds 16 channels").into());
    }
    Ok(layout)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ac3_header;
    use crate::channel_layout::named;

    const EAC3_51: &[u8] = include_bytes!("../tests/fixtures/ac3/eac3_51.eac3");

    struct Bits(Vec<bool>);
    impl Bits {
        fn put(&mut self, value: u32, width: usize) {
            for bit in (0..width).rev() {
                self.0.push((value >> bit) & 1 != 0);
            }
        }
        fn bytes(mut self) -> Vec<u8> {
            while self.0.len() < 96 {
                self.0.push(false);
            }
            self.0
                .chunks(8)
                .map(|chunk| chunk.iter().fold(0_u8, |value, bit| (value << 1) | u8::from(*bit)))
                .collect()
        }
    }

    fn dependent_lrs_rrs() -> Vec<u8> {
        let mut bits = Bits(Vec::new());
        bits.put(0x0b77, 16);
        bits.put(1, 2); // dependent frame
        bits.put(0, 3); // substream 0
        bits.put(5, 11); // 12-byte frame
        bits.put(0, 2); // 48 kHz
        bits.put(3, 2); // six blocks
        bits.put(7, 3); // 5.1 coding mode
        bits.put(1, 1); // LFE
        bits.put(11, 5); // E-AC-3
        bits.put(0, 5); // dialog normalization
        bits.put(0, 1); // no compression gain
        bits.put(1, 1); // custom channel map present
        bits.put(0x0200, 16); // Lrs and Rrs locations
        bits.bytes()
    }

    #[test]
    fn fixture_independent_51_matches_ffprobe_layout_name() {
        let independent = ac3_header::parse(EAC3_51).expect("fixture independent frame parses");
        assert_eq!(layout_mask(&independent, &[]).expect("layout is valid"), 0x60f);
        assert_eq!(named(0x60f), Some("5.1(side)"));
    }

    #[test]
    fn dependent_lrs_rrs_extend_51_to_71() {
        let independent = ac3_header::parse(EAC3_51).expect("fixture independent frame parses");
        let dependent = ac3_header::parse(&dependent_lrs_rrs()).expect("dependent frame parses");
        assert_eq!(dependent.channel_map, Some(0x0200));
        let layout = layout_mask(&independent, &[dependent]).expect("7.1 layout is valid");
        assert_eq!(layout, 0x63f);
        assert_eq!(named(layout), Some("7.1"));
    }

    #[test]
    fn height_and_wide_locations_use_ffmpegs_channel_bits() {
        // Map bit 4 is location 11 (Lvh/Rvh): AV_CH_TOP_FRONT_LEFT (12) | AV_CH_TOP_FRONT_RIGHT (14); bit 5 is location
        // 10 (Lw/Rw): AV_CH_WIDE_LEFT (31) | AV_CH_WIDE_RIGHT (32) (`ff_eac3_custom_channel_map_locations`).
        let independent = ac3_header::parse(EAC3_51).expect("fixture independent frame parses");
        let mut dependent = ac3_header::parse(&dependent_lrs_rrs()).expect("dependent frame parses");
        dependent.channel_map = Some(0x0010);
        assert_eq!(
            layout_mask(&independent, &[dependent.clone()]).expect("valid"),
            0x60f | (1 << 12) | (1 << 14)
        );
        dependent.channel_map = Some(0x0020);
        assert_eq!(
            layout_mask(&independent, &[dependent.clone()]).expect("valid"),
            0x60f | (1 << 31) | (1 << 32)
        );
        // Each dependent frame starts from the independent layout: the last one is reported.
        let mut first = dependent.clone();
        first.channel_map = Some(0x0200);
        assert_eq!(
            layout_mask(&independent, &[first, dependent]).expect("valid"),
            0x60f | (1 << 31) | (1 << 32)
        );
    }

    #[test]
    fn excessive_dependent_count_and_wrong_frame_types_are_rejected() {
        let independent = ac3_header::parse(EAC3_51).expect("fixture independent frame parses");
        let too_many = (0..=MAX_DEPENDENT_FRAMES)
            .map(|_| independent.clone())
            .collect::<Vec<_>>();
        assert!(layout_mask(&independent, &too_many).is_err());
        assert!(layout_mask(&independent, std::slice::from_ref(&independent)).is_err());
    }

    proptest::proptest! {
        #[test]
        fn random_headers_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..128)) {
            if let Ok(independent) = ac3_header::parse(EAC3_51) {
                if let Ok(dependent) = ac3_header::parse(&data) {
                    let _ = layout_mask(&independent, &[dependent]);
                }
            }
        }
    }
}
