// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `ts_pes::parse_pes_header` on PES headers.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::ts_pes::parse_pes_header;

fuzz_target!(|data: &[u8]| {
    let _ = parse_pes_header(data);
});
