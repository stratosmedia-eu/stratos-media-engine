// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! A5: the SCC packet reader against the reference. Each `tests/fixtures/scc/<name>.scc` (written by hand) has a
//! `<name>.expected` made by a script from jellyfin-ffmpeg 8.1.3-1:
//! `ffprobe -f scc -show_data_hash MD5 -show_packets -show_entries packet=pts,duration,size,pos,data_hash -of csv=p=0`
//! (time base 1/1000; `N/A` for a zero duration, as ffprobe prints it).

use sme_media::subtitles::scc;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/scc")
}

fn render(packets: &[scc::SccPacket]) -> String {
    packets
        .iter()
        .map(|p| {
            let duration = if p.duration_ms == 0 {
                "N/A".to_owned()
            } else {
                p.duration_ms.to_string()
            };
            format!(
                "{},{duration},{},{},MD5:{}\n",
                p.pts_ms,
                p.data.len(),
                p.pos,
                sme_media::md5::hex(&p.data)
            )
        })
        .collect()
}

#[test]
fn parse_fixtures_equal_reference_packets() {
    let mut names: Vec<PathBuf> = std::fs::read_dir(dir())
        .expect("fixture dir")
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().is_some_and(|x| x == "scc"))
        .collect();
    names.sort();
    assert!(names.len() >= 12, "fixtures present");
    for path in names {
        let data = std::fs::read(&path).expect("fixture");
        let expected = std::fs::read_to_string(path.with_extension("expected")).expect("expected file");
        let packets = scc::parse(&data).expect("reference reads every fixture");
        assert_eq!(render(&packets), expected, "{}", path.display());
    }
}

#[test]
fn parse_line_splits_before_9420_after_942c() {
    let data = std::fs::read(dir().join("04_split_942c.scc")).expect("fixture");
    let packets = scc::parse(&data).expect("valid");
    // Ten words (30 bytes) before the split, 330 ms long (30 * 11), then the rest of the line.
    let first = packets.first().expect("packet");
    assert_eq!((first.pts_ms, first.duration_ms, first.data.len()), (1000, 330, 30));
    assert_eq!(first.data.get(..3), Some(&[0xfc, 0x94, 0x20][..]));
}

#[test]
fn parse_frames_are_33_ms_without_drop_frame_arithmetic() {
    let packets = scc::parse(b"Scenarist_SCC V1.0\n\n00:01:00;29\t9420 c1c2 942f 942f\n").expect("valid");
    assert_eq!(packets.first().map(|p| p.pts_ms), Some(60_000 + 29 * 33));
}

#[test]
fn parse_truncated_fixture_prefixes_never_fail_or_panic() {
    let data = std::fs::read(dir().join("01_basic.scc")).expect("fixture");
    for len in 0..=data.len() {
        let packets = scc::parse(data.get(..len).unwrap_or_default()).expect("a prefix is still an SCC file");
        assert!(packets.len() <= 2);
    }
}

#[test]
fn parse_utf16_is_refused() {
    assert!(scc::parse(&[0xFF, 0xFE, b'S', 0]).is_err());
}

#[test]
fn probe_needs_the_exact_magic() {
    assert!(scc::probe(b"\r\n\nScenarist_SCC V1.0\n"));
    assert!(!scc::probe(b"scenarist_scc v1.0\n"));
    assert!(!scc::probe(b" Scenarist_SCC V1.0"));
}

proptest::proptest! {
    #[test]
    fn parse_random_bytes_never_panics(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
        if let Ok(packets) = scc::parse(&bytes) {
            proptest::prop_assert!(packets.windows(2).all(|w| (w[0].pts_ms, w[0].pos) <= (w[1].pts_ms, w[1].pos)));
            proptest::prop_assert!(packets.iter().all(|p| p.data.len() % 3 == 0));
        }
    }

    #[test]
    fn parse_word_soup_never_panics(parts in proptest::collection::vec(proptest::sample::select(vec![
        "Scenarist_SCC V1.0\n", "00:00:01:00\t", "00:00:01;15 ", "9420 ", "942c ", "942f ", "c1c2 ", "zz ", "\r\n",
        "\n", "\0", "-1:99:99:99\t", " ", "8080 ",
    ]), 0..96)) {
        let data: Vec<u8> = parts.concat().into_bytes();
        let _ = scc::parse(&data);
        let _ = scc::probe(&data);
    }
}
