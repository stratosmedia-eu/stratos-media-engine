// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `mpeg_audio_header::parse` on MPEG-1/2/2.5 audio frame headers (MP1/MP2/MP3).

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::mpeg_audio_header::parse;

fuzz_target!(|data: &[u8]| {
    let _ = parse(data);
});
