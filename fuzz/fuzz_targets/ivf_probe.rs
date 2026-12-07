// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the IVF probe: the file header, the frame walk and the first frame's VP8, VP9 or AV1 header.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::ivf_probe::probe(&mut SliceSource::new(data));
});
