// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The MicroDVD reader against the reference. Each `tests/fixtures/microdvd/<name>.sub` has a
//! `<name>.expected` made by the reference ffprobe/ffmpeg: the frame rate, the demuxer's packets
//! (`pts`, `duration` in frames) and the ASS text of the decoder (`-c:s ass`), byte for byte.

use sme_media::probe::Rational;
use sme_media::subtitles::microdvd;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/microdvd")
}

fn unhex(text: &str) -> Vec<u8> {
    text.as_bytes()
        .chunks(2)
        .map(|pair| u8::from_str_radix(std::str::from_utf8(pair).unwrap_or("0"), 16).unwrap_or(0))
        .collect()
}

#[test]
fn every_fixture_reads_like_the_reference() {
    let mut names: Vec<String> = std::fs::read_dir(dir())
        .expect("fixture directory")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".sub").map(str::to_owned))
        .collect();
    names.sort();
    assert!(names.len() >= 12, "the fixtures are there");
    for name in &names {
        let data = std::fs::read(dir().join(format!("{name}.sub"))).expect("fixture");
        let expected = std::fs::read_to_string(dir().join(format!("{name}.expected"))).expect("expected file");
        let parsed = microdvd::parse(&data).unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let (mut rate, mut packets, mut texts) = (None, Vec::new(), Vec::new());
        for line in expected.lines() {
            let mut parts = line.split(' ');
            match parts.next() {
                Some("rate") => {
                    let (n, d) = parts.next().and_then(|r| r.split_once('/')).expect("rate");
                    rate = Some(Rational {
                        num: n.parse().expect("num"),
                        den: d.parse().expect("den"),
                    });
                }
                Some("packet") => packets.push((
                    parts.next().and_then(|v| v.parse::<i64>().ok()).expect("pts"),
                    parts.next().and_then(|v| v.parse::<i64>().ok()).expect("duration"),
                )),
                Some("text") => texts.push(unhex(parts.next().unwrap_or(""))),
                _ => {}
            }
        }
        assert_eq!(Some(parsed.frame_rate), rate, "{name}: frame rate");
        let got: Vec<(i64, i64)> = parsed.cues.iter().map(|c| (c.start_frame, c.duration_frames)).collect();
        assert_eq!(got, packets, "{name}: packets");
        // The decoder emits nothing for an event whose ASS text is empty; the ASS writer after it (not part of this port)
        // drops a text that is not UTF-8, so only the UTF-8 texts are compared (the bytes of the others pass through).
        let got_texts: Vec<Vec<u8>> = parsed
            .cues
            .iter()
            .map(|c| c.ass_text.clone())
            .filter(|t| !t.is_empty() && std::str::from_utf8(t).is_ok())
            .collect();
        assert_eq!(got_texts, texts, "{name}: ASS text");
    }
}

#[test]
fn the_probe_picks_the_same_files_as_the_reference() {
    // `probe N` in the expected file: whether ffprobe, without `-f`, chose the MicroDVD demuxer for the file.
    let mut picked = 0;
    for entry in std::fs::read_dir(dir()).expect("fixture directory").flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let Some(stem) = name.strip_suffix(".sub") else {
            continue;
        };
        let data = std::fs::read(entry.path()).expect("fixture");
        let expected = std::fs::read_to_string(dir().join(format!("{stem}.expected"))).expect("expected file");
        let reference = expected.lines().any(|line| line == "probe 1");
        assert_eq!(microdvd::probe(&data), reference, "{stem}: probe");
        picked += usize::from(reference);
    }
    assert!(picked >= 5, "several fixtures are recognised by the reference too");
}

#[test]
fn truncated_and_cut_files_never_panic() {
    let data = std::fs::read(dir().join("styles.sub")).expect("fixture");
    for cut in 0..data.len() {
        let part = data.get(..cut).unwrap_or_default();
        let _ = microdvd::probe(part);
        let _ = microdvd::parse(part);
    }
}
