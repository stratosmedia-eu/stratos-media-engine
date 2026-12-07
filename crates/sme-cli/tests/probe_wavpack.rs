// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! WavPack with APEv2 tags: every fixture with a golden is answered byte for byte as the reference ffprobe prints it;
//! DSD, an unknown total, an ID3v1 tag, a cover in the APE tag, a cut block and a block whose sub-blocks disagree with its flags go
//! to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/wavpack")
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
fn wavpack_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "ape_tagged.wv",
        "wavpack_51_16.wv",
        "wavpack_51_24.wv",
        "wavpack_st_16.wv",
        "wavpack_st_24.wv",
        "wv_51side.wv",
        "wv_71.wv",
        "wv_ape_dup_keys.wv",
        "wv_ape_many.wv",
        "wv_ape_name_case.wv",
        "wv_ape_nul_value.wv",
        "wv_ape_tag_header.wv",
        "wv_ape_tag_text.wv",
        "wv_ape_utf8.wv",
        "wv_bitexact.wv",
        "wv_empty_block_first.wv",
        "wv_float_mono_8k.wv",
        "wv_quad.wv",
        "wv_rate_6000.wv",
        "wv_rate_96000.wv",
        "wv_rate_custom_50000.wv",
        "wv_rate_custom_8363.wv",
        "wv_s32_mono_8k.wv",
        "wv_trailing_junk.wv",
        "wv_u8_mono_8k.wv",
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
        ("wv_id3v1_only.wv", "ID3v1"),
        ("wv_ape_binary_cover.wv", "binary item"),
        ("wv_total_unknown.wv", "total sample"),
        ("wv_flag_dsd.wv", "block parameters"),
        ("wv_flag_float_damaged.wv", "sub-blocks"),
        ("wv_cut_last_block.wv", "past the end"),
        ("wv_51_cut_first_frame.wv", "first frame is cut"),
    ] {
        let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
        match sme_media::probe_reader(file) {
            Err(sme_media::Error::Unsupported(text)) => assert!(text.contains(reason), "{name}: {text}"),
            other => panic!("{name}: expected a fallback, got {other:?}"),
        }
    }
}
