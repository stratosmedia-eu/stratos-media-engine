// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the SRT, WebVTT, ASS and MicroDVD readers  the conversion to SubRip (`to_srt`) and the track extraction (`extract`) and the ASS → WebVTT conversion on the same arbitrary bytes (PROBE-06;
//! `fuzz-targets.md`). Every reader returns a result; a panic, hang or runaway allocation is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::source::SliceSource;
use sme_media::subtitles::{ass, extract, jacosub, microdvd, mpsub, sami, srt, stl, to_srt, webvtt};

fuzz_target!(|data: &[u8]| {
    if let Ok(parsed) = srt::parse_srt(data) {
        let _ = srt::srt_cues_to_webvtt(&parsed.cues);
        let _ = srt::srt_cues_to_srt(&parsed.cues);
    }
    if let Ok(parsed) = webvtt::parse_webvtt(data) {
        let _ = webvtt::webvtt_cues_to_webvtt(&parsed.cues);
        let _ = webvtt::webvtt_cues_to_srt(&parsed.cues);
    }
    let _ = microdvd::probe(data);
    let _ = microdvd::parse(data);
    let _ = sami::probe(data);
    let _ = sami::parse(data);
    let _ = extract::extract_matroska(&mut SliceSource::new(data), &[0, 1, 2]);
    let _ = extract::extract_mp4_srt(&mut SliceSource::new(data), &[0, 1, 2]);
    let _ = stl::probe_score(data);
    let _ = stl::parse_stl(data);
    let _ = mpsub::probe_score(data);
    let _ = mpsub::parse_mpsub(data);
    let _ = jacosub::probe_score(data);
    let _ = jacosub::parse_jacosub(data);
    for extension in ["srt", "vtt", "smi", "lrc", "aqt", "pjs", "sub", "txt", "stl", "jss"] {
        let _ = to_srt::convert(extension, data, false);
        let _ = to_srt::convert(extension, data, true);
    }
    if let Ok(file) = ass::parse_ass(data) {
        let _ = ass::ass_to_cues(&file);
        if let Some(styles) = ass::parse_srt_styles(data) {
            let _ = ass::ass_to_srt_cues(&file, &styles);
        }
    }
});
