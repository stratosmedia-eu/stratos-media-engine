// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! CAF with PCM or ALAC: every fixture with a golden is answered byte for byte as the reference ffprobe prints it; other
//! codecs, bytes after PCM data, a data chunk that is not whole packets, constant-size ALAC packets and a cut file go to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/caf")
}

fn golden(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-ffprobe")
        .join(format!("{name}.json"));
    std::fs::read_to_string(path).expect("golden")
}

/// The goldens keep ffprobe's four-space indentation or two spaces; both sides are compared in two-space form.
fn two_spaces(text: &str) -> String {
    let mut out = String::new();
    let unit = text
        .lines()
        .nth(1)
        .map_or(2, |l| l.len() - l.trim_start_matches(' ').len())
        .max(1);
    for line in text.lines() {
        let body = line.trim_start_matches(' ');
        out.push_str(&" ".repeat((line.len() - body.len()) / unit * 2));
        out.push_str(body);
        out.push('\n');
    }
    out.replace("[\n\n  ]", "[]")
}

#[test]
fn caf_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "alac_48000.caf",
        "caf_alac_51_48k.caf",
        "caf_alac_71_48k.caf",
        "caf_alac_kuki_new_style.caf",
        "caf_alac_mono_44k.caf",
        "caf_alac_mono_8k.caf",
        "caf_alac_pakt_priming.caf",
        "caf_alac_quad_48k.caf",
        "caf_alac_s32_st_48k.caf",
        "caf_alac_short_44k.caf",
        "caf_alac_st_48k.caf",
        "caf_alac_tags.caf",
        "caf_alac_trailing_free.caf",
        "caf_alaw_mono_8k.caf",
        "caf_pcm_30_44k.caf",
        "caf_pcm_71_48k_custom.caf",
        "caf_pcm_bitexact.caf",
        "caf_pcm_chan_bitmap.caf",
        "caf_pcm_f32be_st_48k.caf",
        "caf_pcm_f64le_mono_8k.caf",
        "caf_pcm_info_dups.caf",
        "caf_pcm_info_empty_key.caf",
        "caf_pcm_s16be_st_44k.caf",
        "caf_pcm_s16le_mono_8k.caf",
        "caf_pcm_s24_51_48k.caf",
        "caf_pcm_s24be_st_48k.caf",
        "caf_pcm_s24le_mono_8k.caf",
        "caf_pcm_s32be_mono_8k.caf",
        "caf_pcm_s8_mono_8k.caf",
        "caf_pcm_tags.caf",
        "caf_pcm_tags_utf8.caf",
        "caf_ulaw_mono_8k.caf",
        "pcm_44100.caf",
    ] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("served");
        let missing = missing_fields(&result, ALL);
        assert!(
            missing.is_empty(),
            "{name}: the gate refuses a served file: {missing:?}"
        );
        let size = std::fs::metadata(&path).expect("size").len();
        let ours = two_spaces(&write_json(&result, ALL, InputFile { filename: name, size }));
        assert_eq!(ours.trim_end(), two_spaces(&golden(name)).trim_end(), "{name}");
    }
}

#[test]
fn shapes_not_measured_are_left_to_ffprobe_with_a_reason() {
    for (name, reason) in [
        ("aac_44100.caf", "other than PCM"),
        ("caf_mp3_st.caf", "other than PCM"),
        ("caf_pcm_trailing_junk.caf", "bytes after"),
        ("caf_alac_bpp_100.caf", "constant packet"),
        ("caf_pcm_data_unaligned.caf", "whole number"),
        ("caf_alac_cut_half.caf", "runs past"),
    ] {
        let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
        match sme_media::probe_reader(file) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains(reason), "{name}: {text}"),
            other => panic!("{name}: expected a fallback, got {other:?}"),
        }
    }
}
