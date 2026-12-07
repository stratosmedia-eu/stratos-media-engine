// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the header reader of the loopback HTTP client (`sme_cli::input::read_response_head`) on
//! arbitrary bytes as the answer to `Range: bytes=0-1023`. It returns a result and never reads more than its
//! header limit; a panic or hang is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_cli::input::read_response_head;

fuzz_target!(|data: &[u8]| {
    let mut reader = data;
    if let Ok(total) = read_response_head(&mut reader, 0, 1023, None) {
        assert!(total > 1023, "a resource shorter than the range was accepted");
    }
    let mut reader = data;
    let _ = read_response_head(&mut reader, 7, 7, Some(8));
});
