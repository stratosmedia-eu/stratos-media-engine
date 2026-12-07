// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the DTS core decoder (`dca::DcaDecoder`): a packet, then the same decoder again (history carries over).

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_audio::dca::DcaDecoder;

fuzz_target!(|data: &[u8]| {
    if let Ok(mut decoder) = DcaDecoder::new() {
        let _ = decoder.decode(data);
        let _ = decoder.decode(data);
    }
});
