// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Xilam DERF probe: the magic, the channel count and the data size against the file.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::derf_header::probe_score(data);
    let _ = sme_media::derf_probe::probe(&mut SliceSource::new(data));
});
