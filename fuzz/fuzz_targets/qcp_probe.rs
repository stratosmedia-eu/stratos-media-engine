// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the QCP probe: the RIFF `QLCMfmt ` header, the codec GUIDs, the rate map and the size estimate.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::qcp_header::parse(data);
    let _ = sme_media::qcp_probe::probe(&mut SliceSource::new(data));
});
