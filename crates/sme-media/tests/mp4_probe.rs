// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The MP4 probe against the golden probe subsets of the tiny fixtures (reference ffprobe, exact comparison) and the
//! hostile fixtures.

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
use json::parse_json;
use paths::fixtures;
use sme_media::malformed::Error;
use sme_media::mp4::probe::probe;
use sme_media::source::{ReaderSource, SliceSource};
use std::fs::File;

fn probe_file(path: &str) -> Result<sme_media::probe::ProbeResult, Error> {
    let file = File::open(fixtures().join(path)).expect("fixture exists");
    probe(&mut ReaderSource::new(file).expect("length"))
}

#[test]
fn json_reader_parses_objects_arrays_strings_numbers_and_null() {
    let json = parse_json(r#"{"a": [1, "xé", null, true], "b": {"c": -2.5}}"#).expect("valid");
    assert_eq!(json.get("a").arr().len(), 4);
    assert_eq!(json.get("a").arr()[1].str(), Some("xé"));
    assert_eq!(json.get("b").get("c").num(), Some(-2.5));
    assert!(parse_json("{").is_none() && parse_json("[1,]").is_none() && parse_json("1 2").is_none());
}

#[test]
fn probe_mp4_fixtures_equal_the_reference_ffprobe_subsets() {
    for name in ["h264_aac.mp4", "h264_aac_fmp4.mp4"] {
        let Some(golden) = golden_probe(name) else {
            eprintln!("skipped: corpus/golden/fixtures-probe/{name}.probe.json is not present");
            continue;
        };
        let result = probe_file(name).expect("a valid fixture");

        assert_matches_golden(&result, &golden, name, true);
    }
}

#[test]
fn probe_fragmented_fixture_takes_durations_from_the_fragments() {
    let result = probe_file("h264_aac_fmp4.mp4").expect("valid");
    assert!(result.streams.iter().all(|s| s.duration_ms().is_some_and(|d| d > 0)));
    assert_eq!(
        result.format.duration_ms(),
        result.streams.iter().filter_map(|s| s.duration_ms()).max()
    );
}

#[test]
fn probe_hostile_fixtures_truncated_and_huge_are_malformed_and_the_playable_ones_probe() {
    for name in ["hostile/h264_aac_trunc16.mp4", "hostile/h264_aac_moov_len_huge.mp4"] {
        assert!(matches!(probe_file(name), Err(Error::Malformed(_))), "{name}");
    }
    // The reference plays these; the structure is fine and the probe finds the streams (a duplicate moov: the first one).
    let twice = probe_file("hostile/h264_aac_moov_twice.mp4").expect("probes");
    assert_eq!(twice.streams.len(), 2);
    assert!(matches!(
        probe_file("hostile/h264_aac_fmp4_no_ftyp.mp4"),
        Ok(_) | Err(Error::Malformed(_))
    ));
}

#[test]
fn probe_every_truncation_of_a_fixture_returns_a_result_without_panicking() {
    for name in ["h264_aac.mp4", "h264_aac_fmp4.mp4"] {
        let data = std::fs::read(fixtures().join(name)).expect("fixture");
        for length in 0..data.len() {
            match probe(&mut SliceSource::new(&data[..length])) {
                Ok(_) | Err(Error::Malformed(_)) => {}
                Err(e) => panic!("memory source gave an unexpected error: {e}"),
            }
        }
    }
}

/// One `moof` with one `traf`: a `tfhd` for track 1 (with a default sample duration when given) and a `trun` of
/// `count` samples without per-sample fields (16 bytes, whatever the count).
fn moof(count: u32, default_duration: Option<u32>) -> Vec<u8> {
    let boxed = |kind: &[u8; 4], payload: &[u8]| {
        let mut out = u32::try_from(payload.len() + 8).expect("small").to_be_bytes().to_vec();
        out.extend_from_slice(kind);
        out.extend_from_slice(payload);
        out
    };
    let mut tfhd = match default_duration {
        Some(_) => 0x0000_0008u32.to_be_bytes().to_vec(),
        None => vec![0; 4],
    };
    tfhd.extend_from_slice(&1u32.to_be_bytes());
    if let Some(duration) = default_duration {
        tfhd.extend_from_slice(&duration.to_be_bytes());
    }
    let mut trun = vec![0; 4];
    trun.extend_from_slice(&count.to_be_bytes());
    let traf = [boxed(b"tfhd", &tfhd), boxed(b"trun", &trun)].concat();
    boxed(b"moof", &boxed(b"traf", &traf))
}

#[test]
fn probe_many_fragments_finishes_in_linear_time() {
    // D07 regression: every traf used to scan the whole box list (40,000 trafs x 160,000 boxes).
    let mut data = std::fs::read(fixtures().join("h264_aac_fmp4.mp4")).expect("fixture");
    let plain = probe(&mut SliceSource::new(&data)).expect("valid");
    for _ in 0..40_000 {
        data.extend_from_slice(&moof(0, None));
    }
    let many = probe(&mut SliceSource::new(&data)).expect("still valid");
    assert_eq!(many.format.duration_ms(), plain.format.duration_ms());
}

#[test]
fn probe_trun_counts_without_sample_fields_are_summed_without_a_loop_and_overflow_is_malformed() {
    // D07 regression: a 16-byte trun with 1,000,000 samples of the default duration looped a million times each, and
    // the sum over fragments could overflow u64 (4.3e15 per trun; 5,000 truns pass 1.8e19).
    let mut data = std::fs::read(fixtures().join("h264_aac_fmp4.mp4")).expect("fixture");
    let plain = probe(&mut SliceSource::new(&data)).expect("valid");
    data.extend_from_slice(&moof(1_000_000, Some(1)));
    let one = probe(&mut SliceSource::new(&data)).expect("valid");
    assert!(one.streams[0].duration_ms() > plain.streams[0].duration_ms());
    for _ in 0..5_000 {
        data.extend_from_slice(&moof(1_000_000, Some(u32::MAX)));
    }
    let result = probe(&mut SliceSource::new(&data));
    assert!(matches!(result, Err(Error::Malformed(_))), "{result:?}");
}

#[test]
fn probe_every_single_byte_mutation_of_a_fixture_returns_a_result() {
    // A stable stand-in for the fuzz target (fuzz/fuzz_targets/mp4_boxes.rs) that runs in every `cargo test`.
    for name in ["h264_aac.mp4", "h264_aac_fmp4.mp4"] {
        let original = std::fs::read(fixtures().join(name)).expect("fixture");
        let mut data = original.clone();
        for at in 0..data.len() {
            for value in [0x00, 0xFF, original[at] ^ 0x80] {
                data[at] = value;
                match probe(&mut SliceSource::new(&data)) {
                    Ok(_) | Err(Error::Malformed(_)) => {}
                    Err(e) => panic!("{name} byte {at} = {value:#04x}: unexpected error {e}"),
                }
            }
            data[at] = original[at];
        }
    }
}
