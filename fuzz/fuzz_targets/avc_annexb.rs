// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `avc_annexb::to_length_prefixed` and `avcc_from_annexb` on Annex B byte streams.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::avc_annexb::{avcc_from_annexb, to_length_prefixed};

fuzz_target!(|data: &[u8]| {
    let _ = to_length_prefixed(data);
    let _ = avcc_from_annexb(data);
});
