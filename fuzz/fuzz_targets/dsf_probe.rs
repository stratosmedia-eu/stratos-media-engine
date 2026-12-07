// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the DSD Stream File (DSF) probe: chunks, headers, layouts and durations.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::dsf_header::probe(data);
    let _ = sme_media::dsf_probe::probe(&mut SliceSource::new(data));
});
