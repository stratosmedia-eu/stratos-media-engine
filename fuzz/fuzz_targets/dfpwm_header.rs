// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the raw DFPWM stream declaration: every pair of 32-bit words in the input is taken as a sample rate
//! and a channel count, and the declaration must return a result, never panic.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::dfpwm_header::header;

fuzz_target!(|data: &[u8]| {
    let words: Vec<u32> = data
        .chunks_exact(4)
        .map(|c| u32::from_le_bytes([c[0], c[1], c[2], c[3]]))
        .collect();
    for pair in words.chunks_exact(2) {
        let _ = header(pair[0], pair[1]);
    }
});
