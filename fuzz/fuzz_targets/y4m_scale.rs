// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the YUV4MPEG2 header and the scaler it feeds (VID-01): the header is parsed and, when accepted
//! with a small size, the first frame's bytes are scaled to a size taken from the input.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::video::scale::{Yuv420Scaler, yuv420_frame_len};
use sme_media::video::y4m::parse_header;

fuzz_target!(|data: &[u8]| {
    let Ok(header) = parse_header(data) else {
        return;
    };
    if header.width > 256 || header.height > 256 {
        return;
    }
    let (w, h) = (
        u32::from(data.first().copied().unwrap_or(1)).max(1),
        u32::from(data.last().copied().unwrap_or(1)).max(1),
    );
    let _ = header.scaled_aspect(w, h);
    let Ok(mut scaler) = Yuv420Scaler::new(header.width, header.height, w, h) else {
        return;
    };
    let mut src = data.get(header.header_len..).unwrap_or(&[]).to_vec();
    src.resize(header.frame_len, 0);
    let mut dst = vec![0; yuv420_frame_len(w, h).unwrap_or(0)];
    let _ = scaler.scale(&src, &mut dst);
});
