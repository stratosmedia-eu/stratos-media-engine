// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Pro Pinball BNK header: the bank fields, the track headers and the data offsets.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::pp_bnk_header::probe_score(data);
    let _ = sme_media::pp_bnk_header::parse(data);
});
