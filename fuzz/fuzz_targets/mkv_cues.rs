// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the Matroska `Cues` parser on arbitrary bytes as a `Cues` payload. A panic, hang or runaway
//! allocation is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::matroska::cues::parse_cues;

fuzz_target!(|data: &[u8]| {
    let _ = parse_cues(data, 0);
});
