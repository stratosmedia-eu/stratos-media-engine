// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `flv_tag::parse` on FLV files: the header and the tag list.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::flv_tag::parse;

fuzz_target!(|data: &[u8]| {
    let _ = parse(data);
});
