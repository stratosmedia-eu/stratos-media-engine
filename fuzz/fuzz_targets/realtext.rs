// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `subtitles::realtext` (A4): the SMIL chunk loop, `read_ts`, the queue finalize and the decoder's
//! tag stripping must not panic or hang on any bytes.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::subtitles::realtext;

fuzz_target!(|data: &[u8]| {
    let _ = realtext::probe(data);
    let _ = realtext::parse(data);
    let _ = realtext::event_to_ass(data);
});
