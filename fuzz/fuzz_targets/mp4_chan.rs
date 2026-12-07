// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `mp4::chan::parse_chan_box` on `chan` payloads: the first byte picks the declared channel count (even: `Some`), the rest is the box.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::mp4::chan::parse_chan_box;

fuzz_target!(|data: &[u8]| {
    let Some((&first, payload)) = data.split_first() else {
        return;
    };
    let _ = parse_chan_box(payload, (first % 2 == 0).then_some(first));
});
