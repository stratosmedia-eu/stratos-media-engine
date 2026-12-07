// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Yamaha SMAF probe: the magic, the header chunks and the data size against the file.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::mmf_header::probe_score(data);
    let _ = sme_media::mmf_probe::probe(&mut SliceSource::new(data));
});
