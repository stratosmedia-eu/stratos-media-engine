// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the MP4 box walker and the MP4 probe on arbitrary bytes (PROBE-02; `fuzz-targets.md` §1). Any input
//! must return `Ok` or `Malformed`: a panic, a hang (libFuzzer's `-timeout`) or an allocation above `-rss_limit_mb` is
//! a finding, which becomes a regression test with the minimised input before the fix (security.md).

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::malformed::Error;
use sme_media::mp4::{boxes::walk, probe::probe};
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    for result in [
        walk(&mut SliceSource::new(data)).map(|_| ()),
        probe(&mut SliceSource::new(data)).map(|_| ()),
    ] {
        match result {
            // `Unsupported` is not reachable through these MP4 functions, but it is a normal result, not a finding.
            Ok(()) | Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
            // A memory source has no I/O failures.
            Err(Error::Io(err)) => panic!("unexpected I/O error from a memory source: {err}"),
        }
    }
});
