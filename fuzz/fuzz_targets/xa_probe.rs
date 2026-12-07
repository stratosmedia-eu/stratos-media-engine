// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Maxis XA probe: the tag, the header and the audio size against the file.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::xa_header::probe_score(data);
    let _ = sme_media::xa_probe::probe(&mut SliceSource::new(data));
});
