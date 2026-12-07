// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `dovi_config::parse_dovi_config` on `dvcC`/`dvvC` payloads.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::dovi_config::parse_dovi_config;

fuzz_target!(|data: &[u8]| {
    let _ = parse_dovi_config(data);
});
