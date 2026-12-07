// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the TAK probe: the `tBaK` metadata blocks, the STREAMINFO and the frame header.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::tak_header::parse(data);
    let _ = sme_media::tak_probe::probe(&mut SliceSource::new(data));
});
