// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The HLS run in the muxer's default settings ([`FragmentMode::Continuous`], no `-avoid_negative_ts disabled`,
//! no `-hls_segment_options`: Stratos's command) against the reference build's output in
//! `corpus/golden/fixtures-hls/stratos-*/` (the commands are in `README-stratos.md` there): playlist, every media
//! segment byte for byte (with its `sidx` boxes), the edit lists of the init segment and its box layout.

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::mp4::boxes::walk;
use sme_media::remux::builder::FragmentMode;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::run::{MemorySink, RunTrack, run_hls};
use sme_media::remux::session::{HlsConfig, PlaylistType};
use sme_media::source::SliceSource;
use std::path::PathBuf;

/// (golden folder, fixture, input `-ss` in µs, `-hls_time` in µs, `-start_number`, `-output_ts_offset` in µs)
type Case = (&'static str, &'static str, Option<i64>, u64, u64, i64);
const CASES: [Case; 5] = [
    ("h264_aac_mp4", "h264_aac.mp4", None, 6_000_000, 0, 0),
    (
        "mp4_bframes_mp4_ofs12.5",
        "mp4_bframes.mp4",
        None,
        6_000_000,
        0,
        12_500_000,
    ),
    ("mp4_editlist_mp4", "mp4_editlist.mp4", None, 6_000_000, 0, 0),
    (
        "h264_aac_gop_mp4_ofs-1_hls4",
        "h264_aac_gop.mp4",
        None,
        4_000_000,
        0,
        -1_000_000,
    ),
    (
        "h264_aac_gop_mp4_ss4_n2",
        "h264_aac_gop.mp4",
        Some(4_000_000),
        6_000_000,
        2,
        0,
    ),
];

fn golden(folder: &str) -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-hls")
        .join(format!("stratos-{folder}"))
}

fn box_names(data: &[u8]) -> Vec<String> {
    walk(&mut SliceSource::new(data))
        .expect("valid boxes")
        .iter()
        .map(|n| n.header.type_name())
        .collect()
}

/// Every `elst` box of an init segment, whole.
fn edit_lists(init: &[u8]) -> Vec<Vec<u8>> {
    let mut found = Vec::new();
    let mut at = 4;
    while at + 4 <= init.len() {
        if &init[at..at + 4] == b"elst" {
            let size = u32::from_be_bytes(init[at - 4..at].try_into().expect("4 bytes")) as usize;
            found.push(init[at - 4..at - 4 + size].to_vec());
        }
        at += 1;
    }
    found
}

fn run_case(fixture: &str, ss: Option<i64>, hls_time_us: u64, start_number: u64, offset_us: i64) -> MemorySink {
    let data = std::fs::read(fixtures().join(fixture)).expect("fixture");
    let mut packets = Mp4PacketSource::open(&mut SliceSource::new(&data), &[]).expect("valid");
    if let Some(ss) = ss {
        packets.seek(0, ss).expect("seek");
    }
    let tracks = RunTrack::from_setups(packets.track_setups());
    let config = HlsConfig {
        hls_time_us,
        start_number,
        playlist_type: PlaylistType::Event,
        init_name: "init.mp4".to_owned(),
        segment_pattern: "%d.m4s".to_owned(),
        tracks: tracks.iter().map(|t| t.stream).collect(),
        output_ts_offset_us: offset_us,
        make_non_negative: true,
        base_url: String::new(),
        fragment_mode: FragmentMode::Continuous,
    };
    let mut sink = MemorySink::default();
    run_hls(&mut SliceSource::new(&data), &mut packets, &tracks, &config, &mut sink).expect("runs");
    sink
}

#[test]
fn run_default_muxer_settings_equal_the_reference_playlist_segments_and_edit_lists() {
    for (folder, fixture, ss, hls_time_us, start_number, offset_us) in CASES {
        let dir = golden(folder);
        let read = |name: &str| std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{folder}/{name}: {e}"));
        let sink = run_case(fixture, ss, hls_time_us, start_number, offset_us);
        assert_eq!(
            sink.playlist.as_deref(),
            Some(String::from_utf8(read("main.m3u8")).expect("text").as_str()),
            "{folder}: playlist"
        );
        let expected: Vec<String> = std::fs::read_dir(&dir)
            .expect("folder")
            .filter_map(|e| e.ok()?.file_name().into_string().ok())
            .filter(|n| n.ends_with(".m4s"))
            .collect();
        assert_eq!(sink.segments.len(), expected.len(), "{folder}: segment count");
        for (name, bytes) in &sink.segments {
            assert!(
                bytes == &read(name),
                "{folder}/{name}: segment differs from the reference"
            );
        }
        let (_, init) = sink.init.as_ref().expect("init written");
        let mut theirs = box_names(&read("init.mp4"));
        theirs.truncate(theirs.iter().position(|n| n == "udta").unwrap_or(theirs.len()));
        assert_eq!(box_names(init), theirs, "{folder}: init layout");
        assert_eq!(edit_lists(init), edit_lists(&read("init.mp4")), "{folder}: edit lists");
    }
}

#[test]
fn run_default_muxer_settings_write_a_sidx_per_track_before_each_moof() {
    let sink = run_case("h264_aac_gop.mp4", None, 4_000_000, 0, 0);
    assert!(sink.segments.len() >= 2);
    for (name, bytes) in &sink.segments {
        let top: Vec<String> = box_names(bytes)
            .into_iter()
            .filter(|n| ["styp", "sidx", "moof", "mdat"].contains(&n.as_str()))
            .collect();
        assert_eq!(top, ["styp", "sidx", "sidx", "moof", "mdat"], "{name}");
    }
}

/// `-map 0:v:0 -map 0:a:1` on a file with two audio tracks (T41b): the second audio track is the one written.
#[test]
fn run_default_muxer_settings_with_the_second_audio_track_equal_the_reference() {
    let dir = golden("two_audio_mp4_a1");
    let data = std::fs::read(fixtures().join("h264_two_audio_aac.mp4")).expect("fixture");
    let mut packets = Mp4PacketSource::open(&mut SliceSource::new(&data), &[0, 2]).expect("valid");
    // Output tracks are numbered from 1 in map order, as the CLI does.
    let mut setups = packets.track_setups().to_vec();
    for (position, (_, init)) in setups.iter_mut().enumerate() {
        init.track_id = u32::try_from(position + 1).expect("small");
    }
    let tracks = RunTrack::from_setups(&setups);
    let config = HlsConfig {
        hls_time_us: 6_000_000,
        start_number: 0,
        playlist_type: PlaylistType::Event,
        init_name: "init.mp4".to_owned(),
        segment_pattern: "%d.m4s".to_owned(),
        tracks: vec![0, 2],
        output_ts_offset_us: 0,
        make_non_negative: true,
        base_url: String::new(),
        fragment_mode: FragmentMode::Continuous,
    };
    let mut sink = MemorySink::default();
    run_hls(&mut SliceSource::new(&data), &mut packets, &tracks, &config, &mut sink).expect("runs");
    let read = |name: &str| std::fs::read(dir.join(name)).expect("golden");
    assert_eq!(
        sink.playlist.as_deref(),
        Some(String::from_utf8(read("main.m3u8")).expect("text").as_str())
    );
    assert_eq!(sink.segments.len(), 1);
    assert!(
        sink.segments[0].1 == read("0.m4s"),
        "segment differs from the reference"
    );
    let (_, init) = sink.init.as_ref().expect("init written");
    let mut theirs = box_names(&read("init.mp4"));
    theirs.truncate(theirs.iter().position(|n| n == "udta").unwrap_or(theirs.len()));
    assert_eq!(box_names(init), theirs, "init layout");
    assert_eq!(edit_lists(init), edit_lists(&read("init.mp4")), "edit lists");
}

/// Jellyfin's two settings (`-avoid_negative_ts disabled`, `+frag_discont+skip_sidx`) with Stratos's options: the hybrid
/// Stratos is moving to (T41b), against the reference's files in `corpus/golden/fixtures-hls/hybrid-*`.
#[test]
fn run_jellyfin_settings_with_stratos_options_equal_the_reference() {
    // (golden folder, fixture, input -ss µs, hls_time µs, start number, offset µs, streams)
    type Hybrid = (&'static str, &'static str, Option<i64>, u64, u64, i64, [usize; 2]);
    let cases: [Hybrid; 5] = [
        ("h264_aac_mp4", "h264_aac.mp4", None, 6_000_000, 0, 0, [0, 1]),
        (
            "mp4_bframes_mp4_ofs12.5",
            "mp4_bframes.mp4",
            None,
            6_000_000,
            0,
            12_500_000,
            [0, 1],
        ),
        (
            "h264_aac_gop_mp4_ofs-1_hls4",
            "h264_aac_gop.mp4",
            None,
            4_000_000,
            0,
            -1_000_000,
            [0, 1],
        ),
        (
            "h264_aac_gop_mp4_ss4_n2",
            "h264_aac_gop.mp4",
            Some(4_000_000),
            6_000_000,
            2,
            0,
            [0, 1],
        ),
        (
            "two_audio_mp4_a1",
            "h264_two_audio_aac.mp4",
            None,
            6_000_000,
            0,
            0,
            [0, 2],
        ),
    ];
    for (folder, fixture, ss, hls_time_us, start_number, offset_us, streams) in cases {
        let dir = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-hls")
            .join(format!("hybrid-{folder}"));
        let read = |name: &str| std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{folder}/{name}: {e}"));
        let data = std::fs::read(fixtures().join(fixture)).expect("fixture");
        let mut packets = Mp4PacketSource::open(&mut SliceSource::new(&data), &streams).expect("valid");
        if let Some(ss) = ss {
            packets.seek(0, ss).expect("seek");
        }
        let mut setups = packets.track_setups().to_vec();
        for (position, (_, init)) in setups.iter_mut().enumerate() {
            init.track_id = u32::try_from(position + 1).expect("small");
        }
        let tracks = RunTrack::from_setups(&setups);
        let config = HlsConfig {
            hls_time_us,
            start_number,
            playlist_type: PlaylistType::Event,
            init_name: "init.mp4".to_owned(),
            segment_pattern: "segment-%d.m4s".to_owned(),
            tracks: streams.to_vec(),
            output_ts_offset_us: offset_us,
            make_non_negative: false,
            base_url: String::new(),
            fragment_mode: FragmentMode::Discontinuous,
        };
        let mut sink = MemorySink::default();
        run_hls(&mut SliceSource::new(&data), &mut packets, &tracks, &config, &mut sink).expect("runs");
        assert_eq!(
            sink.playlist.as_deref(),
            Some(String::from_utf8(read("main.m3u8")).expect("text").as_str()),
            "{folder}: playlist"
        );
        let expected = std::fs::read_dir(&dir)
            .expect("folder")
            .filter(|e| {
                e.as_ref()
                    .is_ok_and(|e| e.file_name().to_string_lossy().ends_with(".m4s"))
            })
            .count();
        assert_eq!(sink.segments.len(), expected, "{folder}: segment count");
        for (name, bytes) in &sink.segments {
            assert!(
                bytes == &read(name),
                "{folder}/{name}: segment differs from the reference"
            );
        }
    }
}
