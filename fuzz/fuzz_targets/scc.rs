// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `subtitles::scc` (A5): line reading, the timecode `sscanf`, the word loop with its split and the
//! queue finalize must not panic or hang on any bytes.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::subtitles::scc;

fuzz_target!(|data: &[u8]| {
    let _ = scc::probe(data);
    let _ = scc::parse(data);
});
