// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `vpcc::parse_vpcc_record` on `vpcC` payloads.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::vpcc::parse_vpcc_record;

fuzz_target!(|data: &[u8]| {
    let _ = parse_vpcc_record(data);
});
