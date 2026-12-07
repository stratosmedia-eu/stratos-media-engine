// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: WebVTT subtitle re-encoding paths (SUB-01a) on arbitrary bytes: SubRip/WebVTT/ASS cue conversions and
//! Matroska `reencode_matroska` for `Target::WebVtt`. Every entry point returns cleanly without panic, hang or runaway
//! allocation.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;
use sme_media::subtitles::reencode::{Target, reencode_matroska};
use sme_media::subtitles::{ass, srt, webvtt};

fuzz_target!(|data: &[u8]| {
    if let Ok(parsed) = srt::parse_srt(data) {
        let cues = srt::srt_cues_to_webvtt(&parsed.cues);
        let _ = webvtt::write_webvtt(&cues);
    }
    if let Ok(parsed) = webvtt::parse_webvtt(data) {
        let cues = webvtt::webvtt_cues_to_webvtt(&parsed.cues);
        let _ = webvtt::write_webvtt(&cues);
    }
    if let Ok(file) = ass::parse_ass(data) {
        let cues = ass::ass_to_cues(&file);
        let _ = webvtt::write_webvtt(&cues);
    }
    for stream in 0..3 {
        let _ = reencode_matroska(&mut SliceSource::new(data), stream, Target::WebVtt);
    }
});
