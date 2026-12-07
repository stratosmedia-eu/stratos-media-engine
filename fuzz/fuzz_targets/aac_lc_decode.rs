// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz one AAC-LC raw block, including its overlap state when the block is played twice.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_audio::aac_dec::AacDecoder;

fuzz_target!(|data: &[u8]| {
    let Some((&config, frame)) = data.split_first() else {
        return;
    };
    let Some(mut decoder) = AacDecoder::new(48_000, config % 7) else {
        return;
    };
    for _ in 0..2 {
        if let Some(pcm) = decoder.decode(frame) {
            assert!((1..=6).contains(&pcm.len()));
            assert!(
                pcm.iter()
                    .all(|plane| plane.len() == 1024 && plane.iter().all(|s| s.is_finite()))
            );
        }
    }
});
