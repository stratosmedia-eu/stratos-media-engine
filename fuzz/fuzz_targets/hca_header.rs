// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the the 24-bit rate, the block count and size, the duration wrap; the key trailer zero and no decoding: the header reader and the probe.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::hca_header::probe_score(data);
    let _ = sme_media::hca_header::parse(data);
});
