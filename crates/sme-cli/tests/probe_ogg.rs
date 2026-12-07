// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Ogg Vorbis, Opus, FLAC, Speex, and Theora (TAIL-07): every served fixture with a golden is answered byte for
//! byte as the reference ffprobe prints it; chained files are left to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/ogg")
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
fn ogg_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "ogg_vorbis.ogg",
        "ogg_vorbis_st_48k.ogg",
        "ogg_opus.ogg",
        "ogg_opus_51.ogg",
        "ogg_opus_st_48k.ogg",
        "ogg_vorbis_quad.ogg",
        "ogg_vorbis_3ch.ogg",
        "ogg_vorbis_96k_negnominal.ogg",
        "ogg_vorbis_tags.ogg",
        "ogg_vorbis_utf8.ogg",
        "ogg_vorbis_short.ogg",
        "ogg_vorbis_junk_end.ogg",
        "ogg_opus_tags.ogg",
        "ogg_opus_fd40.ogg",
        "ogg_opus_pages.ogg",
        "ogg_opus_short.ogg",
        "ogg_opus_cut_inlast.ogg",
        "ogg_opus_badcrc_last.ogg",
        "ogg_flac.ogg",
        "ogg_flac_st_48k24.ogg",
        "ogg_theora.ogg",
        "ogg_speex.spx",
        "ogg_speex_wb_st.spx",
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
fn chained_files_are_left_to_ffprobe() {
    let (name, reason) = ("ogg_chained_opus.ogg", "chained");
    let file = std::fs::File::open(fixtures().join(name)).expect("fixture");
    match sme_media::probe_reader(file) {
        Err(sme_media::Error::Unsupported(text)) => assert!(text.contains(reason), "{name}: {text}"),
        other => panic!("{name}: expected a fallback, got {other:?}"),
    }
}
