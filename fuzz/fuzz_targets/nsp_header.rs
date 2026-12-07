// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the NSP header and chunk walk: the probe and the header parser must never panic on any input.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::nsp_header::{parse, probe_score};

fuzz_target!(|data: &[u8]| {
    let _ = probe_score(data);
    let _ = parse(data);
});
