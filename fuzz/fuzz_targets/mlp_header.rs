// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `mlp_header::parse` on MLP and TrueHD access-unit headers.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::mlp_header::parse;

fuzz_target!(|data: &[u8]| {
    let _ = parse(data);
});
