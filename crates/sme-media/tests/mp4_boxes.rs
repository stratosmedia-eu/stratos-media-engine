// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The MP4 box walker against the committed tiny fixtures, their box dumps (made by `boxdump.py` from the
//! reference-built files) and the hostile fixtures.

use sme_media::malformed::Error;
use sme_media::mp4::boxes::{BoxNode, CONTAINERS, walk};
use sme_media::source::{ReaderSource, SliceSource};
use std::fs::File;
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn walk_file(path: &str) -> Result<Vec<BoxNode>, Error> {
    let file = File::open(fixtures().join(path)).expect("fixture exists");
    walk(&mut ReaderSource::new(file).expect("length"))
}

fn path_of(nodes: &[BoxNode], index: usize) -> String {
    let mut names = Vec::new();
    let mut at = Some(index);
    while let Some(i) = at {
        names.push(nodes[i].header.type_name());
        at = nodes[i].parent;
    }
    names.reverse();
    names.join("/")
}

/// `path offset=N size=N header=N` for every walked box.
fn lines(nodes: &[BoxNode]) -> Vec<String> {
    (0..nodes.len())
        .map(|i| {
            let h = &nodes[i].header;
            format!(
                "{} offset={} size={} header={}",
                path_of(nodes, i),
                h.offset,
                h.size,
                h.header_size
            )
        })
        .collect()
}

/// The dump lines the walker can see: every ancestor of the box is a container the walker enters.
fn visible(dump: &str) -> Vec<String> {
    let containers: Vec<String> = CONTAINERS
        .iter()
        .map(|c| String::from_utf8_lossy(c).into_owned())
        .collect();
    dump.lines()
        .filter(|line| {
            let path = line.split(' ').next().unwrap_or_default();
            let parts: Vec<&str> = path.split('/').collect();
            parts[..parts.len() - 1]
                .iter()
                .all(|p| containers.iter().any(|c| c == p))
        })
        .map(str::to_owned)
        .collect()
}

#[test]
fn walk_the_mp4_fixtures_lists_exactly_the_visible_boxes_of_the_golden_dumps() {
    for name in ["h264_aac.mp4", "h264_aac_fmp4.mp4"] {
        let nodes = walk_file(name).expect("a valid fixture");
        let dump = std::fs::read_to_string(fixtures().join(format!("{name}.boxes.txt"))).expect("dump exists");

        assert_eq!(lines(&nodes), visible(&dump), "{name}");
    }
}

#[test]
fn walk_the_fragmented_fixture_finds_moof_and_traf_boxes() {
    let nodes = walk_file("h264_aac_fmp4.mp4").expect("valid");
    let top: Vec<String> = nodes
        .iter()
        .filter(|n| n.depth == 0)
        .map(|n| n.header.type_name())
        .collect();
    assert_eq!(top[0], "ftyp");
    assert!(top.contains(&"moov".to_owned()) && top.contains(&"moof".to_owned()) && top.contains(&"mdat".to_owned()));
    assert!(nodes.iter().any(|n| n.header.type_name() == "traf" && n.depth == 1));
}

#[test]
fn walk_hostile_truncation_and_huge_size_are_malformed() {
    for name in ["hostile/h264_aac_trunc16.mp4", "hostile/h264_aac_moov_len_huge.mp4"] {
        assert!(matches!(walk_file(name), Err(Error::Malformed(_))), "{name}");
    }
}

#[test]
fn walk_hostile_files_the_reference_plays_still_give_a_tree() {
    // The walker only checks structure: a missing ftyp and a duplicated moov are the probe model's findings.
    let no_ftyp = walk_file("hostile/h264_aac_fmp4_no_ftyp.mp4").expect("well-formed boxes");
    assert!(no_ftyp.iter().all(|n| n.header.type_name() != "ftyp"));
    let twice = walk_file("hostile/h264_aac_moov_twice.mp4").expect("well-formed boxes");
    assert_eq!(
        twice
            .iter()
            .filter(|n| n.depth == 0 && n.header.type_name() == "moov")
            .count(),
        2
    );
}

#[test]
fn walk_every_truncation_of_a_fixture_returns_a_result() {
    let data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    for length in 0..data.len() {
        match walk(&mut SliceSource::new(&data[..length])) {
            Ok(nodes) => assert!(nodes.iter().all(|n| n.header.end() <= length as u64)),
            Err(Error::Malformed(m)) => assert!(m.offset <= length as u64),
            Err(e) => panic!("memory source gave an unexpected error: {e}"),
        }
    }
}

#[test]
fn walk_box_count_at_the_limit_passes_and_one_more_is_malformed() {
    // PROBE-08: MAX_BOXES 8-byte `free` boxes are fine; one more is a malformed file, not 72 bytes more per box.
    let free = [0, 0, 0, 8, b'f', b'r', b'e', b'e'];
    let at_limit = free.repeat(sme_media::limits::MAX_BOXES);
    assert_eq!(
        walk(&mut SliceSource::new(&at_limit)).map(|n| n.len()).ok(),
        Some(sme_media::limits::MAX_BOXES)
    );
    let over = free.repeat(sme_media::limits::MAX_BOXES + 1);
    match walk(&mut SliceSource::new(&over)) {
        Err(Error::Malformed(m)) => assert!(m.reason.contains("more boxes than the limit")),
        other => panic!("expected the box limit, got {:?}", other.map(|n| n.len())),
    }
}
