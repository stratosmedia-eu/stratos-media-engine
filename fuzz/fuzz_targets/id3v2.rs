// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `id3v2::parse` on ID3v2 tags at the start of MP3 files.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::id3v2::frames;

fuzz_target!(|data: &[u8]| {
    let _ = frames(data);
});
