// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for OpusHead extradata.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::opus_head::parse;

fuzz_target!(|data: &[u8]| {
    let _ = parse(Some(data), 0);
});
