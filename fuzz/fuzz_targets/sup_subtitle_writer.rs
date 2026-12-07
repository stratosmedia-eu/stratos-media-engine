// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Exercise SUP packet framing and check that a rejected packet leaves earlier output intact.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::limits::MAX_PROBE_MEMORY_PER_FILE;
use sme_media::subtitles::bitmap::append_sup_packet;

fuzz_target!(|data: &[u8]| {
    let Some((&[p3, p2, p1, p0, d3, d2, d1, d0], packet)) = data.split_first_chunk::<8>() else {
        return;
    };
    let mut output = b"previous packet".to_vec();
    let pts = u32::from_be_bytes([p3, p2, p1, p0]);
    let dts = u32::from_be_bytes([d3, d2, d1, d0]);
    if append_sup_packet(&mut output, packet, pts, dts).is_none() {
        assert_eq!(output, b"previous packet");
    }
    assert!(output.len() as u64 <= MAX_PROBE_MEMORY_PER_FILE);
});
