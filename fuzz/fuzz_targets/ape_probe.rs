// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Monkey's Audio probe: the `MAC ` header, the descriptor, the seek table and the APE footer.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::ape_header::parse(data);
    let _ = sme_media::ape_probe::probe(&mut SliceSource::new(data));
});
