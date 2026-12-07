// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Sony PS3 MSF probe: header, codecs, duration, and payload.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::msf_header::probe_score(data);
    let _ = sme_media::msf_probe::probe(&mut SliceSource::new(data));
});
