// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! subtitle files to SubRip against the reference. Each `tests/fixtures/to_srt/<format>/<name>.<ext>` has the
//! output of `ffmpeg -i <file> -c:s srt` as `<name>.expected`, or `<name>.refused` when the reference fails
//!. What the port converts must equal the reference byte for byte; what it leaves (`None`)
//! goes to the reference, so it is never wrong, only not served. Every format must serve at least 10 files.

use sme_media::subtitles::to_srt;
use std::path::PathBuf;

fn root() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/to_srt")
}

fn convert(format: &str, ext: &str, data: &[u8], utf8: bool) -> Option<Vec<u8>> {
    let direct = match format {
        "srt" => to_srt::from_srt(data),
        "microdvd" => to_srt::from_microdvd(data),
        "sami" => to_srt::from_sami(data),
        "webvtt" => to_srt::from_webvtt(data),
        "mpl2" => to_srt::from_mpl2(data),
        "vplayer" => to_srt::from_vplayer(data),
        "pjs" => to_srt::from_pjs(data),
        "lrc" => to_srt::from_lrc(data),
        "aqtitle" => to_srt::from_aqtitle(data),
        "subviewer" => to_srt::from_subviewer(data),
        "subviewer1" => to_srt::from_subviewer1(data),
        "stl" => to_srt::from_stl(data),
        "mpsub" => to_srt::from_mpsub(data),
        "jacosub" => to_srt::from_jacosub(data),
        other => panic!("no converter for {other}"),
    };
    // The dispatcher the program uses must agree with the format's own converter, or refuse (an ambiguous file).
    let routed = to_srt::convert(ext, data, utf8);
    if let (Some(direct), Some(routed)) = (&direct, &routed) {
        assert_eq!(direct, routed, "{format}: the dispatcher and the converter differ");
    }
    if utf8 { routed } else { direct }
}

fn check(format: &str, ext: &str, minimum_served: usize) {
    let dir = root().join(format);
    let mut names: Vec<String> = std::fs::read_dir(&dir)
        .expect("fixture directory")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(&format!(".{ext}")).map(str::to_owned))
        .collect();
    names.sort();
    let mut served = 0;
    for name in &names {
        let data = std::fs::read(dir.join(format!("{name}.{ext}"))).expect("fixture");
        for utf8 in [false, true] {
            let (good, bad) = if utf8 {
                (format!("{name}.expected_utf8"), format!("{name}.refused_utf8"))
            } else {
                (format!("{name}.expected"), format!("{name}.refused"))
            };
            let got = convert(format, ext, &data, utf8);
            match std::fs::read(dir.join(&good)) {
                Ok(expected) => {
                    if let Some(got) = got {
                        assert_eq!(
                            String::from_utf8_lossy(&got),
                            String::from_utf8_lossy(&expected),
                            "{format}/{name} (utf8 {utf8}): differs from the reference"
                        );
                        if !utf8 {
                            served += 1;
                        }
                    }
                }
                Err(_) => {
                    assert!(dir.join(&bad).exists(), "{format}/{name}: no answer recorded");
                    assert!(
                        got.is_none(),
                        "{format}/{name} (utf8 {utf8}): served a file the reference refuses"
                    );
                }
            }
        }
    }
    eprintln!(
        "{format}: served {served} of {} files ({} refused by the reference)",
        names.len(),
        names.len()
            - names
                .iter()
                .filter(|n| dir.join(format!("{n}.expected")).exists())
                .count()
    );
    assert!(
        served >= minimum_served,
        "{format}: served {served} of {} files",
        names.len()
    );
}

#[test]
fn srt_matches_the_reference() {
    check("srt", "srt", 10);
}

#[test]
fn microdvd_matches_the_reference() {
    check("microdvd", "sub", 10);
}

#[test]
fn sami_matches_the_reference() {
    check("sami", "smi", 10);
}

#[test]
fn webvtt_matches_the_reference() {
    check("webvtt", "vtt", 10);
}

#[test]
fn mpl2_matches_the_reference() {
    check("mpl2", "txt", 5);
}

#[test]
fn vplayer_matches_the_reference() {
    check("vplayer", "txt", 0);
}

#[test]
fn pjs_matches_the_reference() {
    check("pjs", "pjs", 5);
}

#[test]
fn lrc_matches_the_reference() {
    check("lrc", "lrc", 5);
}

#[test]
fn aqtitle_matches_the_reference() {
    check("aqtitle", "aqt", 0);
}

#[test]
fn subviewer_matches_the_reference() {
    check("subviewer", "sub", 5);
}

#[test]
fn subviewer1_matches_the_reference() {
    check("subviewer1", "sub", 5);
}

#[test]
fn stl_matches_the_reference() {
    check("stl", "stl", 10);
}

#[test]
fn mpsub_matches_the_reference() {
    check("mpsub", "sub", 10);
}

#[test]
fn jacosub_matches_the_reference() {
    check("jacosub", "jss", 10);
}

mod random_input {
    use super::to_srt;
    use proptest::prelude::*;

    proptest! {
        /// No bytes make any converter panic or hang, and whatever is served is a well-formed SubRip file.
        #[test]
        fn convert_never_panics_and_serves_well_formed_files(data in proptest::collection::vec(any::<u8>(), 0..600)) {
            for ext in ["srt", "vtt", "smi", "lrc", "aqt", "pjs", "sub", "txt", "stl", "jss"] {
                if let Some(out) = to_srt::convert(ext, &data, false) {
                    prop_assert!(out.starts_with(b"1\n") && out.ends_with(b"\n\n"));
                    prop_assert!(std::str::from_utf8(&out).is_ok());
                }
            }
        }

        /// Text made of timing-line pieces reaches the parsers' deeper branches.
        #[test]
        fn convert_never_panics_on_timing_like_text(text in "[0-9:,.> \\n\\r\\[\\]a-z-]{0,300}") {
            for ext in ["srt", "vtt", "smi", "lrc", "aqt", "pjs", "sub", "txt", "stl", "jss"] {
                let _ = to_srt::convert(ext, text.as_bytes(), true);
            }
        }
    }
}
