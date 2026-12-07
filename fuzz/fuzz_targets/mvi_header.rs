// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Motion Pixels MVI header: the header parser must never panic on any input.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::mvi_header::parse;

fuzz_target!(|data: &[u8]| {
    let _ = parse(data);
});
