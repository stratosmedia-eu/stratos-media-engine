// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the AC-3 and E-AC-3 decoder (AC3-02, AC3-03): every frame of the input is decoded by the float and
//! the fixed-point decoder (which refuses E-AC-3, as FFmpeg has none), with and without a downmix; nothing may panic,
//! hang or allocate without bound.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_audio::ac3::decoder::{Ac3Decoder, DecoderOptions, Downmix, Precision};

fn run(opts: DecoderOptions, data: &[u8]) {
    let Ok(mut decoder) = Ac3Decoder::new(opts) else { return };
    let mut offset = 0;
    // a frame is at most 4 KiB and at most 6 are looked at: enough to reach state carried between frames
    for _ in 0..6 {
        let Some(rest) = data.get(offset..).filter(|r| !r.is_empty()) else { return };
        match decoder.decode(rest) {
            Ok(out) if out.consumed > 0 => offset += out.consumed,
            _ => return,
        }
    }
}

fuzz_target!(|data: &[u8]| {
    for precision in [Precision::Float, Precision::Fixed] {
        for downmix in [None, Some(Downmix::Stereo), Some(Downmix::Mono)] {
            run(DecoderOptions { precision, downmix, ..DecoderOptions::default() }, data);
        }
    }
});
