// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the AC-3 and E-AC-3 frame CRC: every input must give a result, never panic or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::ac3_crc::frame_crc_ok;

fuzz_target!(|data: &[u8]| {
    let _ = frame_crc_ok(data);
    // The same check from the first sync word, as the A7 analysis will call it.
    if let Some(offset) = sme_audio::ac3::header::find_syncword(data) {
        if let Some(frame) = data.get(offset..) {
            let _ = frame_crc_ok(frame);
        }
    }
});
