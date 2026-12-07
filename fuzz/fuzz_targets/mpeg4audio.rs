// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the MPEG-4 AudioSpecificConfig reader on arbitrary bytes. `Ok` or `Malformed` only;
//! a panic, hang or runaway allocation is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::mpeg4audio::parse;

fuzz_target!(|data: &[u8]| {
    if let Ok(config) = parse(data) {
        let _ = (config.profile_name(), config.rfc6381_codec());
    }
});
