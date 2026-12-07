// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the EBML element walker on arbitrary bytes (PROBE-03; `fuzz-targets.md` §2). `Ok` or `Malformed` only.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::malformed::Error;
use sme_media::matroska::ebml::walk;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    match walk(&mut SliceSource::new(data)) {
        Ok(_) | Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
        Err(Error::Io(err)) => panic!("unexpected I/O error from a memory source: {err}"),
    }
});
