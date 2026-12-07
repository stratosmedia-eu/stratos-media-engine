// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the H.264 SPS/VUI reader on arbitrary bytes, as an SPS NAL unit and as an `avcC` record, and
//! the video signal it feeds. Every call returns a result; a panic, hang or runaway allocation is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::h264_sps::{parse_sps_nal, sps_of_avcc};
use sme_media::video_signal::{ContainerVideo, h264};

fuzz_target!(|data: &[u8]| {
    let _ = parse_sps_nal(data);
    if let Ok(sps) = sps_of_avcc(data) {
        let _ = h264(ContainerVideo::default(), sps, 1920, 1080);
    }
});
