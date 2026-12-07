// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz STREAMINFO parameters and frame bytes for the bounded FLAC PCM decoder.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_audio::flac::{StreamFormat, decode_frame};

fuzz_target!(|data: &[u8]| {
    let Some((&[r3, r2, r1, r0, channels, depth, hi, lo], packet)) = data.split_first_chunk::<8>() else {
        return;
    };
    let format = StreamFormat {
        sample_rate: u32::from_be_bytes([r3, r2, r1, r0]),
        channels,
        bits_per_sample: depth,
        max_block_size: u16::from_be_bytes([hi, lo]),
    };
    if let Some(frame) = decode_frame(packet, format) {
        assert!(frame.consumed > 0 && frame.consumed <= packet.len());
        assert_eq!(frame.planes.len(), usize::from(channels));
        for plane in frame.planes {
            assert_eq!(plane.len(), frame.samples_per_channel);
        }
    }
});
