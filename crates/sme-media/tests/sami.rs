// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! the SAMI reader against the reference. Each `tests/fixtures/sami/<name>.smi` has a `<name>.expected` made by
//! the reference ffprobe/ffmpeg: whether ffprobe picks the SAMI demuxer, the packets (`pts`,
//! `duration` in milliseconds) and the ASS text of the decoder (`-c:s ass`), byte for byte.

use sme_media::subtitles::sami;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/sami")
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
        .filter_map(|name| name.strip_suffix(".smi").map(str::to_owned))
        .collect();
    names.sort();
    assert!(names.len() >= 20, "the fixtures are there");
    for name in &names {
        let data = std::fs::read(dir().join(format!("{name}.smi"))).expect("fixture");
        let expected = std::fs::read_to_string(dir().join(format!("{name}.expected"))).expect("expected file");
        let (mut probe, mut packets, mut texts, mut refused) = (None, Vec::new(), Vec::new(), false);
        for line in expected.lines() {
            let mut parts = line.split(' ');
            match parts.next() {
                Some("probe") => probe = Some(parts.next() == Some("1")),
                Some("packet") => packets.push((
                    parts.next().and_then(|v| v.parse::<i64>().ok()).expect("pts"),
                    parts.next().and_then(|v| v.parse::<i64>().ok()).expect("duration"),
                )),
                Some("text") => texts.push(unhex(parts.next().unwrap_or(""))),
                Some("error") => refused = true,
                _ => {}
            }
        }
        assert_eq!(Some(sami::probe(&data)), probe, "{name}: probe");
        let parsed = sami::parse(&data);
        if refused {
            assert!(parsed.is_err(), "{name}: the reference refuses the file");
            continue;
        }
        let parsed = parsed.unwrap_or_else(|e| panic!("{name}: {e:?}"));
        let got: Vec<(i64, i64)> = parsed.cues.iter().map(|c| (c.start_ms, c.duration_ms)).collect();
        assert_eq!(got, packets, "{name}: packets");
        // The decoder fails on some events (an empty `&nbsp;` paragraph, text beyond its buffer): no Dialogue for them.
        let got_texts: Vec<Vec<u8>> = parsed.cues.iter().filter_map(|c| c.ass_text.clone()).collect();
        assert_eq!(got_texts, texts, "{name}: ASS text");
    }
}

#[test]
fn cut_files_never_panic() {
    let data = std::fs::read(dir().join("markup.smi")).expect("fixture");
    for cut in 0..data.len() {
        let part = data.get(..cut).unwrap_or_default();
        let _ = sami::probe(part);
        let _ = sami::parse(part);
    }
}
