// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the TAK header (B1): the probe, the header parser, the STREAMINFO parser, the frame header decoder and
//! the CRC check must return a result for every input, never panic or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::tak_header::{check_crc, decode_frame_header, parse, parse_streaminfo, probe_score};

fuzz_target!(|data: &[u8]| {
    let _ = probe_score(data);
    let _ = parse(data);
    let _ = parse_streaminfo(data);
    let _ = decode_frame_header(data);
    let _ = check_crc(data);
});
