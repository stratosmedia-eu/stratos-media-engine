// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The HLS run loop end to end: MP4 input → packet source → segmenter → fragment builder → sink and playlist,
//! against the reference build's direct-stream output: the tiny fixtures (`tests/fixtures/hls/<set>/`, one segment) and
//! the 20-second multi-segment goldens (`corpus/golden/fixtures-hls/synth20s*`, media generated with the reference
//! ffmpeg when it is present).

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::mp4::boxes::walk;
use sme_media::remux::builder::FragmentMode;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::run::{FileSink, MemorySink, Resume, RunError, RunTrack, run_hls, run_hls_controlled};
use sme_media::remux::session::{HlsConfig, Packet, PacketSource, PlaylistType};
use sme_media::source::SliceSource;
use std::ops::ControlFlow;
use std::path::{Path, PathBuf};
use std::process::Command;

const SETS: [(&str, &str); 5] = [
    ("h264_aac.mp4", "h264_aac_mp4"),
    ("h264_aac_fmp4.mp4", "h264_aac_fmp4"),
    ("mp4_bframes.mp4", "mp4_bframes_mp4"),
    ("mp4_editlist.mp4", "mp4_editlist_mp4"),
    ("mov_qt.mov", "mov_qt_mov"),
];

fn config(start_number: u64, playlist_type: PlaylistType) -> HlsConfig {
    HlsConfig {
        hls_time_us: 6_000_000,
        start_number,
        playlist_type,
        init_name: "init.mp4".to_owned(),
        segment_pattern: "seg%d.mp4".to_owned(),
        tracks: Vec::new(),
        output_ts_offset_us: 0,
        make_non_negative: false,
        base_url: String::new(),
        fragment_mode: FragmentMode::Discontinuous,
    }
}

fn run(data: &[u8], config: &HlsConfig) -> Result<(MemorySink, Vec<sme_media::remux::session::SegmentInfo>), RunError> {
    let mut packets = Mp4PacketSource::open(&mut SliceSource::new(data), &config.tracks)?;
    let tracks = RunTrack::from_setups(packets.track_setups());
    let mut sink = MemorySink::default();
    let outcome = run_hls(&mut SliceSource::new(data), &mut packets, &tracks, config, &mut sink)?;
    assert_eq!(sink.playlist.as_deref(), Some(outcome.playlist.as_str()));
    Ok((sink, outcome.segments))
}

fn box_names(data: &[u8]) -> Vec<String> {
    walk(&mut SliceSource::new(data))
        .expect("valid boxes")
        .iter()
        .map(|n| n.header.type_name())
        .collect()
}

#[test]
fn run_tiny_fixtures_equal_the_reference_segment_playlist_and_init_layout() {
    for (file, set) in SETS {
        let data = std::fs::read(fixtures().join(file)).expect("fixture");
        let (sink, segments) = run(&data, &config(0, PlaylistType::Vod)).expect("runs");
        let reference = fixtures().join("hls").join(set);
        let read = |name: &str| std::fs::read(reference.join(name)).expect("reference output");
        assert_eq!(segments.len(), 1, "{file}");
        let (name, bytes) = &sink.segments[0];
        assert_eq!(name, "seg0.mp4");
        assert!(bytes == &read("seg0.mp4"), "{file}: segment differs from the reference");
        let (init_name, init) = sink.init.as_ref().expect("init written");
        assert_eq!(init_name, "init.mp4");
        // The reference's `udta` (encoder tag) is not written on purpose; everything before it is equal.
        let mut theirs = box_names(&read("init.mp4"));
        theirs.truncate(theirs.iter().position(|n| n == "udta").unwrap_or(theirs.len()));
        assert_eq!(box_names(init), theirs, "{file}: init layout");
        assert_eq!(
            sink.playlist.as_deref(),
            Some(String::from_utf8(read("index.m3u8")).expect("text").as_str()),
            "{file}: playlist"
        );
        assert_eq!(sink.playlist_writes, 1, "{file}: a VOD playlist is written once");
    }
}

#[test]
fn run_event_playlist_is_rewritten_after_each_segment_and_ends_at_the_end() {
    let data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let (sink, _) = run(&data, &config(0, PlaylistType::Event)).expect("runs");
    // One segment: once while running (not ended), once at the end.
    assert_eq!(sink.playlist_writes, 2);
    let text = sink.playlist.expect("playlist");
    assert!(
        text.contains("#EXT-X-PLAYLIST-TYPE:EVENT") && text.ends_with("#EXT-X-ENDLIST\n"),
        "{text}"
    );
}

#[test]
fn a_quit_before_the_next_video_packet_finalizes_the_same_output_as_eof() {
    struct Prefix(Vec<Packet>);
    impl PacketSource for Prefix {
        fn next_packet(&mut self) -> sme_media::malformed::Result<Option<Packet>> {
            Ok(self.0.pop())
        }
    }

    let data = std::fs::read(fixtures().join("mp4_bframes.mp4")).expect("fixture");
    let mut packets = Mp4PacketSource::open(&mut SliceSource::new(&data), &[]).expect("valid");
    let tracks = RunTrack::from_setups(packets.track_setups());
    let video = tracks
        .iter()
        .find(|track| track.init.handler == sme_media::fmp4::init::Handler::Video)
        .expect("video")
        .stream;
    let cfg = config(0, PlaylistType::Event);
    let mut stopped = MemorySink::default();
    let mut resume = Resume::default();
    let mut accepted = Vec::new();
    let outcome = run_hls_controlled(
        &mut SliceSource::new(&data),
        &mut packets,
        &tracks,
        &cfg,
        &mut stopped,
        &mut |count, packet, _| {
            if packet.stream == video && count == 2 {
                return Ok(ControlFlow::Break(()));
            }
            accepted.push(packet);
            Ok(ControlFlow::Continue(()))
        },
        &mut resume,
    )
    .expect("stopped run");
    assert_eq!(outcome.video_packets, 1);
    assert!(outcome.playlist.ends_with("#EXT-X-ENDLIST\n"));
    let mut eof = MemorySink::default();
    accepted.reverse();
    run_hls(
        &mut SliceSource::new(&data),
        &mut Prefix(accepted),
        &tracks,
        &cfg,
        &mut eof,
    )
    .expect("prefix run");
    assert_eq!(stopped, eof);
}

#[test]
fn run_start_number_names_the_segments_and_the_media_sequence() {
    let data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let (sink, segments) = run(&data, &config(7, PlaylistType::Vod)).expect("runs");
    assert_eq!(segments[0].number, 7);
    assert_eq!(sink.segments[0].0, "seg7.mp4");
    let text = sink.playlist.expect("playlist");
    assert!(
        text.contains("#EXT-X-MEDIA-SEQUENCE:7\n") && text.contains("\nseg7.mp4\n"),
        "{text}"
    );
}

#[test]
fn run_bad_configuration_is_a_named_error() {
    let data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let mut no_pattern = config(0, PlaylistType::Vod);
    no_pattern.segment_pattern = "seg.mp4".to_owned();
    assert!(matches!(run(&data, &no_pattern), Err(RunError::Invalid(_))));
}

#[test]
fn run_file_sink_writes_the_init_next_to_the_playlist_and_segments_where_named() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("remux-run-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let mut cfg = config(0, PlaylistType::Vod);
    cfg.segment_pattern = dir.join("seg%d.mp4").to_str().expect("UTF-8").to_owned();
    let mut packets = Mp4PacketSource::open(&mut SliceSource::new(&data), &[]).expect("valid");
    let tracks = RunTrack::from_setups(packets.track_setups());
    let mut sink = FileSink::new(dir.join("index.m3u8"));
    run_hls(&mut SliceSource::new(&data), &mut packets, &tracks, &cfg, &mut sink).expect("runs");
    let reference = fixtures().join("hls/h264_aac_mp4");
    assert_eq!(
        std::fs::read(dir.join("seg0.mp4")).ok(),
        std::fs::read(reference.join("seg0.mp4")).ok()
    );
    assert!(dir.join("init.mp4").is_file());
    // The playlist lists the names, not the full paths (R-19).
    assert_eq!(
        std::fs::read(dir.join("index.m3u8")).ok(),
        std::fs::read(reference.join("index.m3u8")).ok()
    );
    std::fs::remove_dir_all(&dir).expect("clean up");
}

fn reference_ffmpeg() -> Option<PathBuf> {
    let root = Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let sub = Path::new("tools/reference/jellyfin-ffmpeg-8.1.3-2/ffmpeg");
    [root.join(sub), root.join("../../..").join(sub)]
        .into_iter()
        .find(|p| p.is_file())
}

/// The K35 source (command of `corpus/golden/fixtures-hls/synth20s_h264_aac_mp4/README.md`) with keyframes every
/// `gop` frames, generated into the test's temporary folder.
fn synth20s(ffmpeg: &Path, gop: u32) -> Vec<u8> {
    let out = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("synth20s-g{gop}-{}.mp4", std::process::id()));
    let g = gop.to_string();
    let status = Command::new(ffmpeg)
        .args([
            "-nostdin",
            "-y",
            "-v",
            "error",
            "-fflags",
            "+bitexact",
            "-flags:a",
            "+bitexact",
            "-flags:v",
        ])
        .args([
            "+bitexact",
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=64x36:rate=10:duration=20",
            "-f",
            "lavfi",
            "-i",
        ])
        .args([
            "sine=frequency=440:sample_rate=8000:duration=20",
            "-c:v",
            "libx264",
            "-preset",
            "veryfast",
        ])
        .args([
            "-pix_fmt",
            "yuv420p",
            "-g",
            &g,
            "-keyint_min",
            &g,
            "-sc_threshold",
            "0",
            "-b:v",
            "30k",
            "-c:a",
        ])
        .args(["aac", "-ac", "1", "-b:a", "32k", "-movflags", "+faststart"])
        .arg(&out)
        .status()
        .expect("run the reference ffmpeg");
    assert!(status.success());
    let data = std::fs::read(&out).expect("generated");
    let _ = std::fs::remove_file(&out);
    data
}

#[test]
fn run_twenty_seconds_cut_like_the_reference_at_cumulative_targets() {
    let Some(ffmpeg) = reference_ffmpeg() else {
        eprintln!("skipped: the reference ffmpeg (tools/reference/jellyfin-ffmpeg-8.1.3-2) is not present");
        return;
    };
    for (gop, set) in [(20, "synth20s_h264_aac_mp4"), (50, "synth20s_g50_h264_aac_mp4")] {
        let data = synth20s(&ffmpeg, gop);
        let (sink, _) = run(&data, &config(0, PlaylistType::Vod)).expect("runs");
        let golden = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-hls")
            .join(set);
        let expected = std::fs::read_to_string(golden.join("index.m3u8")).expect("golden playlist");
        assert_eq!(sink.playlist.as_deref(), Some(expected.as_str()), "{set}");
        let packets = std::fs::read_to_string(golden.join("packets.json")).expect("golden packets");
        let golden_packets = packets.matches("\"stream_index\"").count();
        let ours: usize = sink.segments.iter().map(|(_, s)| count_samples(s)).sum();
        assert_eq!(ours, golden_packets, "{set}: packets");
    }
}

/// The number of samples in a segment: the `trun` sample counts.
fn count_samples(segment: &[u8]) -> usize {
    let nodes = walk(&mut SliceSource::new(segment)).expect("valid boxes");
    nodes
        .iter()
        .filter(|n| &n.header.fourcc == b"trun")
        .map(|n| {
            let at = n.header.payload_offset() as usize + 4;
            u32::from_be_bytes(segment[at..at + 4].try_into().expect("4 bytes")) as usize
        })
        .sum()
}
