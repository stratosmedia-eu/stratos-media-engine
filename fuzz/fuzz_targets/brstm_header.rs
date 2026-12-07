// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the BRSTM and BFSTM header: the RSTM/FSTM sections, the HEAD and INFO fields, ADPCM THP tables and ADPC.

#![no_main]

use libfuzzer_sys::fuzz_target;

fuzz_target!(|data: &[u8]| {
    let _ = sme_media::brstm_header::parse(data);
});
