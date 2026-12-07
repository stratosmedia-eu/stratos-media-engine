// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the RF64 and BW64 `ds64` header: the probe and the parser must return a result for every input,
//! never panic or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::riff::ds64::{parse, probe_score};

fuzz_target!(|data: &[u8]| {
    let _ = probe_score(data);
    let _ = parse(data);
});
