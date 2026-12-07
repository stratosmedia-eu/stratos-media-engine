// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `theora_header::parse` on Theora identification headers.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::theora_header::{decoder_fields, parse};

fuzz_target!(|data: &[u8]| {
    let _ = parse(data);
    let _ = decoder_fields(data);
});
