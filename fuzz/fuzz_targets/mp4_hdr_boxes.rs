// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `mp4::hdr_boxes::parse_hdr_box` on `mdcv`/`clli`/`SmDm` payloads: the first four bytes are the box type.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::mp4::hdr_boxes::parse_hdr_box;

fuzz_target!(|data: &[u8]| {
    let Some((kind, payload)) = data.split_first_chunk::<4>() else {
        return;
    };
    let _ = parse_hdr_box(*kind, payload);
});
