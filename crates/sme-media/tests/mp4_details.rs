// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The complete MP4 probe: every field of the golden probe subsets (including profile and pixel format) for the tiny
//! fixtures and for the synthetic MP4 and M4A files, edit lists, fragmented detection and the brand.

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
use json::{Json, parse_json};
use paths::fixtures;
use sme_media::mp4::probe::{Mp4Probe, probe_detailed};
use sme_media::source::{ReaderSource, SliceSource};
use std::fs::File;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn detailed(path: &Path) -> Mp4Probe {
    let file = File::open(path).expect("file exists");
    probe_detailed(&mut ReaderSource::new(file).expect("length")).expect("valid file")
}

/// Profile and pixel format of every stream against the golden file.
fn assert_codec_fields(probe: &Mp4Probe, golden: &Json, id: &str) {
    let expected = golden.get("streams").arr();
    assert_eq!(probe.tracks.len(), expected.len(), "{id} stream count");
    for (i, (t, e)) in probe.tracks.iter().zip(expected).enumerate() {
        assert_eq!(t.codec.profile, e.get("profile").str(), "{id} stream {i} profile");
        let model = &probe.probe.streams[i];
        assert_eq!(
            model.profile.as_deref(),
            t.codec.profile,
            "{id} stream {i} profile in the model"
        );
        assert_eq!(
            model.pix_fmt.as_deref(),
            t.codec.pix_fmt,
            "{id} stream {i} pix_fmt in the model"
        );
        assert_eq!(
            model.codec_private, t.codec.config,
            "{id} stream {i} codec_private in the model"
        );
        assert_eq!(t.codec.pix_fmt, e.get("pix_fmt").str(), "{id} stream {i} pix_fmt");
    }
}

#[test]
fn probe_tiny_fixtures_have_every_golden_field_including_profile_and_pixel_format() {
    for name in ["h264_aac.mp4", "h264_aac_fmp4.mp4"] {
        let Some(golden) = golden_probe(name) else {
            eprintln!("skipped: corpus/golden/fixtures-probe/{name}.probe.json is not present");
            continue;
        };
        let result = detailed(&fixtures().join(name));
        assert_matches_golden(&result.probe, &golden, name, true);
        assert_codec_fields(&result, &golden, name);
    }
}

#[test]
fn probe_synthetic_mp4_files_have_every_golden_field() {
    let media = repo().join("corpus/media/synthetic");
    let mut compared = 0;
    for (file, golden) in [
        ("h264_aac_stereo.mp4", "h264_aac_mp4"),
        ("h264_aac_stereo_frag.mp4", "h264_aac_fmp4"),
        ("hevc_aac_stereo.mp4", "hevc_aac_mp4"),
        ("av1_aac_stereo.mp4", "av1_aac_mp4"),
        ("aac_51.m4a", "aac_51_m4a"),
    ] {
        let path = media.join(file);
        if !path.is_file() {
            eprintln!("skipped {file}: corpus/media/synthetic is not generated (scripts/corpus)");
            continue;
        }
        let text =
            std::fs::read_to_string(repo().join(format!("corpus/golden/probe-subset/{golden}.json"))).expect("golden");
        let json = parse_json(&text).expect("json");
        let result = detailed(&path);
        assert_matches_golden(&result.probe, &json, file, true);
        assert_codec_fields(&result, &json, file);
        compared += 1;
    }
    eprintln!("compared {compared} of 5 synthetic MP4 files");
}

#[test]
fn probe_detects_fragmented_files_and_the_brand() {
    let plain = detailed(&fixtures().join("h264_aac.mp4"));
    let fragmented = detailed(&fixtures().join("h264_aac_fmp4.mp4"));
    assert!(!plain.fragmented && fragmented.fragmented);
    assert_eq!(plain.major_brand, Some(*b"isom"));
    assert_eq!(plain.movie_timescale, 1000);
    assert_eq!(plain.tracks[0].sample_entry, *b"avc1");
    assert_eq!(plain.tracks[1].sample_entry, *b"mp4a");
}

#[test]
fn probe_reads_the_edit_list_of_the_audio_track() {
    // The AAC encoder delay is cut by an edit that starts after the priming samples (the dump has the elst box).
    let mp4 = detailed(&fixtures().join("h264_aac.mp4"));
    let audio = &mp4.tracks[1];
    assert_eq!(audio.edits.len(), 1, "{:?}", audio.edits);
    assert!(audio.edits[0].media_time > 0, "starts after the priming samples");
    assert_eq!(audio.edits[0].media_rate, 0x10000);
    assert!(audio.edits[0].segment_duration > 0);
    // Fragmented files from the reference build carry no edit list on the video track.
    assert!(mp4.tracks[0].edits.len() <= 1);
}

#[test]
fn probe_mov_brand_probes_like_mp4() {
    let mut data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    assert_eq!(&data[4..12], b"ftypisom");
    data[8..12].copy_from_slice(b"qt  ");
    let mov = probe_detailed(&mut SliceSource::new(&data)).expect("valid");
    assert_eq!(mov.major_brand, Some(*b"qt  "));
    // Everything but the tags is the same; a QuickTime file's tags differ by its brand and the sample entries' vendor ids.
    let (mut mov, mut mp4) = (mov.probe, detailed(&fixtures().join("h264_aac.mp4")).probe);
    for result in [&mut mov, &mut mp4] {
        result.format.tags.clear();
        result.streams.iter_mut().for_each(|s| s.tags.clear());
    }
    assert_eq!(mov, mp4);
}

#[test]
fn probe_codec_config_keeps_the_record_bytes() {
    let mp4 = detailed(&fixtures().join("h264_aac.mp4"));
    assert_eq!(
        mp4.tracks[0].codec.config[0], 1,
        "avcC starts with configurationVersion 1"
    );
    assert!(!mp4.tracks[1].codec.config.is_empty(), "esds payload");
}

#[test]
fn probe_every_truncation_and_bit_flip_of_the_fixtures_never_panics() {
    for name in ["h264_aac.mp4", "h264_aac_fmp4.mp4"] {
        let data = std::fs::read(fixtures().join(name)).expect("fixture");
        for length in 0..data.len() {
            let _ = probe_detailed(&mut SliceSource::new(&data[..length]));
        }
        // Every byte of the metadata flipped to 0xFF and to 0x00, one at a time (the first 1,200 bytes hold moov/ftyp).
        for at in 0..data.len().min(1200) {
            for value in [0x00, 0xFF, 0x80] {
                let mut copy = data.clone();
                copy[at] = value;
                let _ = probe_detailed(&mut SliceSource::new(&copy));
            }
        }
    }
}
