// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the AQTitle and STL readers: each parser must return a result for every input, never panic or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::subtitles::{aqtitle, stl};

fuzz_target!(|data: &[u8]| {
    let _ = aqtitle::parse_aqtitle(data);
    let _ = stl::parse_stl(data);
});
