// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the Ogg Speex identification header: the probe and the parser must return a result for every
//! input, never panic or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::ogg_speex::{is_speex_packet, parse_identification};

fuzz_target!(|data: &[u8]| {
    let _ = is_speex_packet(data);
    let _ = parse_identification(data);
});
