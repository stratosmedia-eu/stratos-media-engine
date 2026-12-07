// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the AC-3 / E-AC-3 frame header of `sme_audio::ac3::header`: the syncword search and the
//! header parser must return a result for every input, never panic or hang. Seeded by `fuzz/seeds/ac3/`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_audio::ac3::header::{find_syncword, parse_header};

fuzz_target!(|data: &[u8]| {
    // the syncword search returns an offset inside the input, and the header is parsed from there
    if let Some(offset) = find_syncword(data) {
        if let Some(frame) = data.get(offset..) {
            let _ = parse_header(frame);
        }
    }
    let _ = parse_header(data);
});
