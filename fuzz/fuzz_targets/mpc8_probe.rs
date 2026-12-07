// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Musepack SV8 probe: the `MPCK` chunks, the stream header and the APE footer.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::mpc8_header::parse(data);
    let _ = sme_media::mpc8_probe::probe(&mut SliceSource::new(data));
});
