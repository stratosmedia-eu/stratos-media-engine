// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `ts_psi::parse_pat` and `parse_pmt` on PSI sections.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::ts_psi::{parse_pat, parse_pmt};

fuzz_target!(|data: &[u8]| {
    let _ = parse_pat(data);
    let _ = parse_pmt(data);
});
