// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the SubViewer 2 and SubViewer 1 readers: both parsers must return a result for every input,
//! never panic or hang.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::subtitles::subviewer::{parse_subviewer, parse_subviewer1};

fuzz_target!(|data: &[u8]| {
    let _ = parse_subviewer(data);
    let _ = parse_subviewer1(data);
});
