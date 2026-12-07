// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the D-Cinema audio packets: every packet of the input is read until the end, and the walk must
//! never panic or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::daud_header::next_packet;

fuzz_target!(|data: &[u8]| {
    let mut rest = data;
    while let Some((_, used)) = next_packet(rest) {
        rest = &rest[used..];
    }
});
