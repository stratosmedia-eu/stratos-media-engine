// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the raw AC-3/E-AC-3 probe (TS-01): the seven-frame check and the analysis over the file's frames.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::ac3_raw_probe::is_raw_ac3(&mut SliceSource::new(data));
    let _ = sme_media::ac3_raw_probe::probe(&mut SliceSource::new(data));
});
