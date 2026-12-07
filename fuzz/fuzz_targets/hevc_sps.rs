// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the HEVC SPS/VUI reader on arbitrary bytes, as an SPS NAL unit and as an `hvcC` record, and
//! the video signal it feeds. Every call returns a result; a panic, hang or runaway allocation is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::hevc_sps::{parse_sps_nal, sps_of_hvcc};
use sme_media::video_signal::{ContainerVideo, hevc};

fuzz_target!(|data: &[u8]| {
    let _ = parse_sps_nal(data);
    if let Ok(sps) = sps_of_hvcc(data) {
        let _ = hevc(ContainerVideo::default(), sps, 1920, 1080);
    }
});
