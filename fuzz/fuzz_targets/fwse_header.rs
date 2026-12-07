// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the the 28-byte header, the version and channel rules, the start offset; no probe yet: the header reader and the probe.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::fwse_header::probe_score(data);
    let _ = sme_media::fwse_header::parse(data);
});
