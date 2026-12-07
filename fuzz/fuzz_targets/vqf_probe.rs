// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the TwinVQ probe: the `TWIN` header, the chunk loop, the tags and the duration estimate.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::vqf_header::parse(data);
    let _ = sme_media::vqf_probe::probe(&mut SliceSource::new(data));
});
