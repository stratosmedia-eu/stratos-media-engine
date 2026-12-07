// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Argonaut CVG header: the probe and the parser must return a result for every input, never panic
//! or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::argo_cvg_header::{parse, probe_score};

fuzz_target!(|data: &[u8]| {
    let _ = probe_score(data, true);
    let _ = probe_score(data, false);
    let _ = parse(data, "SELECT1.CVG");
});
