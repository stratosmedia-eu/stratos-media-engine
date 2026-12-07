// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the MPL2, VPlayer and PJS readers: each parser must return a result for every input, never
//! panic or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::subtitles::{mpl2, pjs, vplayer};

fuzz_target!(|data: &[u8]| {
    let _ = mpl2::parse_mpl2(data);
    let _ = vplayer::parse_vplayer(data);
    let _ = pjs::parse_pjs(data);
});
