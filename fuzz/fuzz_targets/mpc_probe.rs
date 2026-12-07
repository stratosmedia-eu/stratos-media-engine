// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Musepack SV7 probe: the `MP+` header, the frame count and the end-of-file tags.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::mpc_header::parse(data);
    let _ = sme_media::mpc_probe::probe(&mut SliceSource::new(data));
});
