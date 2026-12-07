// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `ogg_page::parse_page` on Ogg pages.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::ogg_page::parse_page;

fuzz_target!(|data: &[u8]| {
    let _ = parse_page(data);
});
