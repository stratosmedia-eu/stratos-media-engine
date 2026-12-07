// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Microsoft xWMA probe: RIFF chunks, the fmt payload, the `dpds` table and durations.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::xwma_header::parse(data);
    let _ = sme_media::xwma_probe::probe(&mut SliceSource::new(data));
});
