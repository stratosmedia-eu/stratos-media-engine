// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The probe contract (PROBE-01) through the crate's one entry point, [`sme_media::probe_reader`]: the tiny fixtures
//! (`tests/fixtures/README.md`) name their container like the reference ffprobe's subsets in
//! `corpus/golden/fixtures-probe/`, MP4 probes in full, Matroska and MPEG-TS are `Unsupported` until PROBE-03 and
//! the TS epic, and every hostile fixture returns a result.

#[path = "common/golden.rs"]
mod golden;
#[path = "common/json.rs"]
mod json;
#[path = "common/json_arr.rs"]
mod json_arr;
#[path = "common/json_get.rs"]
mod json_get;
#[path = "common/json_num.rs"]
mod json_num;
#[path = "common/paths.rs"]
mod paths;

use golden::{assert_matches_golden, golden_probe};
use paths::fixtures;
use sme_media::probe::{Container, detect};
use sme_media::source::ReaderSource;
use sme_media::{Error, ProbeResult, probe_reader};
use std::fs::File;

fn probe_fixture(name: &str) -> Result<ProbeResult, Error> {
    probe_reader(File::open(fixtures().join(name)).expect("fixture exists"))
}

#[test]
fn detect_fixtures_name_the_container_like_ffprobe() {
    for (name, container) in [
        ("h264_aac.mp4", Container::Mp4),
        ("h264_aac_fmp4.mp4", Container::Mp4),
        ("h264_aac.mkv", Container::Matroska),
        ("vp9_opus.webm", Container::Matroska),
    ] {
        let file = File::open(fixtures().join(name)).expect("fixture exists");
        let found = detect(&mut ReaderSource::new(file).expect("length")).expect("named");
        assert_eq!(found, container, "{name}");
        if let Some(golden) = golden_probe(name) {
            assert_eq!(
                Some(found.ffprobe_format_name()),
                golden.get("format").get("format_name").str(),
                "{name}"
            );
        }
    }
}

#[test]
fn probe_mp4_fixtures_through_the_entry_point_equal_the_golden_subsets() {
    for name in ["h264_aac.mp4", "h264_aac_fmp4.mp4"] {
        let result = probe_fixture(name).expect("a valid fixture");
        match golden_probe(name) {
            Some(golden) => assert_matches_golden(&result, &golden, name, true),
            None => eprintln!("skipped golden comparison: {name}.probe.json is not present"),
        }
    }
}

#[test]
fn probe_matroska_is_probed_and_mpeg_ts_is_unsupported_not_malformed() {
    for name in ["h264_aac.mkv", "vp9_opus.webm"] {
        let result = probe_fixture(name).expect("the Matroska probe reads the fixture");
        assert_eq!(result.format.container, sme_media::probe::Container::Matroska, "{name}");
        assert_eq!(result.streams.len(), 2, "{name}");
    }
    assert!(matches!(probe_fixture("h264_aac.ts"), Err(Error::Unsupported(_))));
}

#[test]
fn probe_hostile_fixtures_return_a_result_without_panicking() {
    let mut seen = 0;
    for entry in std::fs::read_dir(fixtures().join("hostile")).expect("hostile fixtures exist") {
        let path = entry.expect("readable entry").path();
        if path.extension().is_some_and(|ext| ext == "md") {
            continue;
        }
        match probe_reader(File::open(&path).expect("fixture opens")) {
            Ok(_) | Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
            Err(Error::Io(e)) => panic!("{}: a file source gave an I/O error: {e}", path.display()),
        }
        seen += 1;
    }
    assert!(seen > 0);
}
