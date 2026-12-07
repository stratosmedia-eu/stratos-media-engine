// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Bound the work to discover PGS and VobSub dimensions from untrusted bytes.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::subtitles::bitmap::{pgs_canvas, vobsub_canvas};

fuzz_target!(|data: &[u8]| {
    let _ = pgs_canvas(data);
    let _ = vobsub_canvas(data);
});
