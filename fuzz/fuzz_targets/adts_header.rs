// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `adts_header::parse` on ADTS (AAC) frame headers.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::adts_header::parse;

fuzz_target!(|data: &[u8]| {
    let _ = parse(data);
});
