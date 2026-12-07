// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: SubRip subtitle re-encoding paths (SUB-01b) on arbitrary bytes: SubRip/WebVTT/ASS cue conversions,
//! strict ASS style parsing, `subrip_text`, and Matroska `reencode_matroska` for `Target::SubRip`. Every entry point
//! returns cleanly without panic, hang, or runaway allocation.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;
use sme_media::subtitles::reencode::{Target, reencode_matroska};
use sme_media::subtitles::{ass, srt, webvtt};

fuzz_target!(|data: &[u8]| {
    if let Ok(parsed) = srt::parse_srt(data) {
        if let Some(cues) = srt::srt_cues_to_srt(&parsed.cues) {
            let _ = srt::write_srt(&cues);
        }
    }
    if let Ok(parsed) = webvtt::parse_webvtt(data) {
        if let Some(cues) = webvtt::webvtt_cues_to_srt(&parsed.cues) {
            let _ = srt::write_srt(&cues);
        }
    }
    if let (Ok(file), Some(styles)) = (ass::parse_ass(data), ass::parse_srt_styles(data)) {
        if let Some(cues) = ass::ass_to_srt_cues(&file, &styles) {
            let _ = srt::write_srt(&cues);
        }
    }
    if let Ok(text) = std::str::from_utf8(data) {
        let _ = ass::subrip_text(text, &[], "");
    }
    for stream in 0..3 {
        let _ = reencode_matroska(&mut SliceSource::new(data), stream, Target::SubRip);
    }
});
