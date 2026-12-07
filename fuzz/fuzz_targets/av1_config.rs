// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `av1_config::parse_av1_config_record` on `av1C` payloads.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::av1_config::parse_av1_config_record;

fuzz_target!(|data: &[u8]| {
    let _ = parse_av1_config_record(data);
});
