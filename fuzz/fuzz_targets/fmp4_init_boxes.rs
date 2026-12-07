// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the child-box walk that locates `esds` in an fMP4 audio sample entry.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::fmp4::init::{mp4a_object_type, with_es_id};

fuzz_target!(|data: &[u8]| {
    let _ = mp4a_object_type(data);
    let _ = with_es_id(data, 1);
});
