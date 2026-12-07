// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: ASS subtitle re-encoding paths (SUB-01c) on arbitrary bytes: Matroska `reencode_matroska` /
//! `reencode_matroska_many` and MP4 `reencode_mp4` for `Target::Ass`. Every entry point returns cleanly without panic,
//! hang, or runaway allocation.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;
use sme_media::subtitles::reencode::{Target, reencode_matroska, reencode_matroska_many, reencode_mp4};

fuzz_target!(|data: &[u8]| {
    for stream in 0..3 {
        let _ = reencode_matroska(&mut SliceSource::new(data), stream, Target::Ass);
        let _ = reencode_mp4(&mut SliceSource::new(data), stream, Target::Ass);
    }
    let _ = reencode_matroska_many(
        &mut SliceSource::new(data),
        &[
            (0, Target::Ass),
            (1, Target::Ass),
            (1, Target::WebVtt),
            (1, Target::SubRip),
        ],
    );
});
