// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Parse virtual concatenation script bytes in both safe modes without opening any paths.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::concat::parse(data, true);
    let _ = sme_media::concat::parse(data, false);
});
