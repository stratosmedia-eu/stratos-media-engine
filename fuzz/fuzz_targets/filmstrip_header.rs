// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Adobe Filmstrip header: the trailer parser and the packet walk must never panic on any input.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::filmstrip_header::parse;

fuzz_target!(|data: &[u8]| {
    let _ = parse(data);
});
