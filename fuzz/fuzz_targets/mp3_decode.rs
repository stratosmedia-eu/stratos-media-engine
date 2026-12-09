// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Consecutive Layer III frames with both complete and missing reservoir history.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_audio::mp3::Decoder;
use sme_media::mpeg_audio_header;

fuzz_target!(|input: &[u8]| {
    let mut remaining = input;
    let mut decoder = Decoder::default();
    for _ in 0..64 {
        let size = mpeg_audio_header::parse(remaining)
            .ok()
            .and_then(|header| header.frame_size);
        let Some(size) = size
            .map(|size| size as usize)
            .filter(|&size| size >= 4 && size <= remaining.len())
        else {
            let _ = decoder.decode(remaining);
            break;
        };
        let (packet, tail) = remaining.split_at(size);
        if let Ok(frame) = decoder.decode(packet) {
            assert!((1..=2).contains(&frame.planes.len()));
            assert!(
                frame
                    .planes
                    .iter()
                    .all(|plane| matches!(plane.len(), 576 | 1152) && plane.iter().all(|sample| sample.is_finite()))
            );
        }
        remaining = tail;
    }
});
