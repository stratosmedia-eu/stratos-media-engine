// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the fragmented-MP4 probe (`trex`, `tfhd`, `trun` sums). The input is probed on its own and
//! after the `ftyp` and `moov` (with its `mvex`) of `frag_keyframe_empty_moov.mp4`, so most inputs reach the fragment
//! code instead of failing for want of a `moov`. Any input returns `Ok` or `Malformed`: a panic, a hang or a runaway
//! allocation is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::malformed::Error;
use sme_media::mp4::probe::probe;
use sme_media::source::SliceSource;

/// A fragmented file with an empty `moov` (reference movflags `frag_keyframe+empty_moov`).
const HEAD_FILE: &[u8] = include_bytes!("../../crates/sme-media/tests/fixtures/frag_keyframe_empty_moov.mp4");

/// The bytes of `HEAD_FILE` before its first top-level `moof`: `ftyp` and `moov`.
fn head() -> &'static [u8] {
    let mut at = 0usize;
    while let Some(header) = HEAD_FILE.get(at..at + 8) {
        let size = u32::from_be_bytes([header[0], header[1], header[2], header[3]]) as usize;
        if &header[4..8] == b"moof" || size < 8 {
            break;
        }
        at += size;
    }
    HEAD_FILE.get(..at).unwrap_or_default()
}

fn check(data: &[u8]) {
    match probe(&mut SliceSource::new(data)) {
        Ok(_) | Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
        Err(Error::Io(err)) => panic!("unexpected I/O error from a memory source: {err}"),
    }
}

fuzz_target!(|data: &[u8]| {
    check(data);
    let mut file = head().to_vec();
    file.extend_from_slice(data);
    check(&file);
});
