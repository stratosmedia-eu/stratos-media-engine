// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The HLS run over Matroska input against the reference build's output for the tiny fixtures
//! (`tests/fixtures/hls/`): playlist, the media segment byte for byte and the init segment byte for byte except the
//! encoder tag the reference adds in `udta` (not written on purpose).

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::malformed::Error;
use sme_media::remux::builder::FragmentMode;
use sme_media::remux::mkv_remux::{open_remux, open_remux_at};
use sme_media::remux::run::{MemorySink, RunTrack, run_hls};
use sme_media::remux::session::{HlsConfig, PlaylistType};
use sme_media::source::SliceSource;

/// (fixture, golden folder, video stream, audio stream)
const SETS: [(&str, &str, usize, usize); 2] = [
    ("h264_aac.mkv", "h264_aac_mkv", 0, 1),
    ("mkv_multi.mkv", "mkv_multi_mkv", 0, 1),
];

fn run(data: &[u8], video: usize, audio: usize, hls_time_us: u64) -> MemorySink {
    let (mut packets, mut setups) = open_remux(&mut SliceSource::new(data), video, audio).expect("in the gate");
    // The command drops metadata (`-map_metadata -1`), so the reference writes `und`; the CLI does the same.
    for (_, init) in &mut setups {
        init.language = *b"und";
    }
    let tracks = RunTrack::from_setups(&setups);
    let config = HlsConfig {
        hls_time_us,
        start_number: 0,
        playlist_type: PlaylistType::Vod,
        init_name: "init.mp4".to_owned(),
        segment_pattern: "seg%d.mp4".to_owned(),
        tracks: vec![video, audio],
        output_ts_offset_us: 0,
        make_non_negative: false,
        base_url: String::new(),
        fragment_mode: FragmentMode::Discontinuous,
    };
    let mut sink = MemorySink::default();
    run_hls(&mut SliceSource::new(data), &mut packets, &tracks, &config, &mut sink).expect("runs");
    sink
}

/// The init segment without its `udta` box (the moov size is patched).
fn without_udta(init: &[u8]) -> Vec<u8> {
    let udta = init.windows(4).position(|w| w == b"udta").expect("udta") - 4;
    let moov = init.windows(4).position(|w| w == b"moov").expect("moov") - 4;
    let mut out = init[..udta].to_vec();
    let size = u32::try_from(udta - moov).expect("small");
    out[moov..moov + 4].copy_from_slice(&size.to_be_bytes());
    out
}

#[test]
fn run_matroska_fixtures_equal_the_reference_playlist_segment_and_init() {
    for (file, set, video, audio) in SETS {
        let data = std::fs::read(fixtures().join(file)).expect("fixture");
        let sink = run(&data, video, audio, 6_000_000);
        let reference = fixtures().join("hls").join(set);
        let read = |name: &str| std::fs::read(reference.join(name)).expect("reference output");
        assert_eq!(sink.segments.len(), 1, "{file}");
        assert!(
            sink.segments[0].1 == read("seg0.mp4"),
            "{file}: segment differs from the reference"
        );
        let (_, init) = sink.init.as_ref().expect("init written");
        assert!(
            init == &without_udta(&read("init.mp4")),
            "{file}: init differs from the reference"
        );
        assert_eq!(
            sink.playlist.as_deref(),
            Some(String::from_utf8(read("index.m3u8")).expect("text").as_str()),
            "{file}: playlist"
        );
    }
}

#[test]
fn open_remux_refuses_codecs_outside_the_gate() {
    for (file, video, audio) in [("mjpeg_aac.mkv", 0, 1), ("h264_truehd.mkv", 0, 1)] {
        let data = std::fs::read(fixtures().join(file)).expect("fixture");
        let result = open_remux(&mut SliceSource::new(&data), video, audio);
        assert!(
            matches!(result, Err(Error::Unsupported(_))),
            "{file}: {:?}",
            result.err()
        );
    }
}

/// `h264_ac3.mkv` with the audio track's `TrackUID` and `FlagLacing` (14 bytes at 424) overwritten by a
/// `ContentEncodings` element of the same length that says header stripping (`ContentCompAlgo` 3), as mkvmerge writes
/// for AC-3: no other offset in the file moves.
fn h264_ac3_header_stripped() -> Vec<u8> {
    let mut data = std::fs::read(fixtures().join("h264_ac3.mkv")).expect("fixture");
    assert_eq!(&data[424..427], &[0x73, 0xC5, 0x88], "the audio TrackUID");
    assert_eq!(&data[435..437], &[0x9C, 0x81], "FlagLacing after it");
    let encodings = [
        0x6D, 0x80, 0x40, 0x0A, // ContentEncodings, size 10 as a two-byte vint
        0x62, 0x40, 0x87, // ContentEncoding
        0x50, 0x34, 0x84, // ContentCompression
        0x42, 0x54, 0x81, 0x03, // ContentCompAlgo 3: header stripping
    ];
    data[424..438].copy_from_slice(&encodings);
    data
}

#[test]
fn open_remux_refuses_a_track_with_a_content_encoding() {
    let data = h264_ac3_header_stripped();
    let probed = sme_media::matroska::probe::probe_detailed(&mut SliceSource::new(&data)).expect("probes");
    assert_eq!(
        probed.tracks.iter().map(|t| t.content_encoded).collect::<Vec<_>>(),
        [false, true]
    );
    assert!(matches!(
        open_remux(&mut SliceSource::new(&data), 0, 1),
        Err(Error::Unsupported("a track whose frames have a content encoding"))
    ));
    assert!(matches!(
        open_remux_at(&mut SliceSource::new(&data), 0, 1, Some(1_000_000)),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn open_remux_refuses_a_stream_index_the_file_does_not_have() {
    let data = std::fs::read(fixtures().join("h264_aac.mkv")).expect("fixture");
    assert!(matches!(
        open_remux(&mut SliceSource::new(&data), 0, 9),
        Err(Error::Unsupported(_))
    ));
}

/// 44.1 kHz AAC (millisecond jitter in the file's audio times), H.264 with reordering, three one-second segments: the
/// reference keeps the audio sample-accurate and starts each segment where the previous one of the track ended.
#[test]
fn run_matroska_with_reordering_and_44100_hz_audio_equals_the_reference_segments() {
    let data = std::fs::read(fixtures().join("h264_aac_bf_44k.mkv")).expect("fixture");
    let sink = run(&data, 0, 1, 1_000_000);
    let reference = fixtures().join("hls/h264_aac_bf_44k_mkv_hls1");
    let read = |name: &str| std::fs::read(reference.join(name)).expect("reference output");
    assert_eq!(sink.segments.len(), 3);
    for (name, bytes) in &sink.segments {
        assert!(bytes == &read(name), "{name}: segment differs from the reference");
    }
    let (_, init) = sink.init.as_ref().expect("init written");
    assert!(
        init == &without_udta(&read("init.mp4")),
        "init differs from the reference"
    );
    assert_eq!(
        sink.playlist.as_deref(),
        Some(String::from_utf8(read("index.m3u8")).expect("text").as_str())
    );
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

    /// Random bytes behind the EBML magic, and a real file with a byte changed: never a panic (an error or a result).
    #[test]
    fn open_remux_never_panics_on_hostile_bytes(
        tail in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..512),
        at in 0usize..3300,
        value in proptest::prelude::any::<u8>(),
    ) {
        let mut data = vec![0x1A, 0x45, 0xDF, 0xA3];
        data.extend_from_slice(&tail);
        let _ = open_remux(&mut SliceSource::new(&data), 0, 1);
        let mut real = std::fs::read(fixtures().join("h264_aac.mkv")).expect("fixture");
        if let Some(byte) = real.get_mut(at) {
            *byte = value;
        }
        let _ = open_remux(&mut SliceSource::new(&real), 0, 1);
    }
}

/// Stratos's command (the muxer's defaults, `FragmentMode::Continuous`) and the hybrid (Jellyfin's two settings with
/// Stratos's options) on Matroska input against the reference's files in `corpus/golden/fixtures-hls/`.
#[test]
fn run_matroska_with_stratos_and_hybrid_settings_equals_the_reference() {
    // (golden folder, fixture, audio stream, hls_time µs, hybrid?)
    type Case = (&'static str, &'static str, usize, u64, bool);
    let cases: [Case; 5] = [
        ("stratos-h264_aac_mkv", "h264_aac.mkv", 1, 6_000_000, false),
        ("stratos-mkv_multi_mkv_a1", "mkv_multi.mkv", 2, 6_000_000, false),
        (
            "stratos-h264_aac_bf_44k_mkv_hls1",
            "h264_aac_bf_44k.mkv",
            1,
            1_000_000,
            false,
        ),
        (
            "hybrid-h264_aac_bf_44k_mkv_hls1",
            "h264_aac_bf_44k.mkv",
            1,
            1_000_000,
            true,
        ),
        ("hybrid-mkv_multi_mkv_a1", "mkv_multi.mkv", 2, 6_000_000, true),
    ];
    for (folder, fixture, audio, hls_time_us, hybrid) in cases {
        let dir = fixtures().join("../../../../corpus/golden/fixtures-hls").join(folder);
        let read = |name: &str| std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{folder}/{name}: {e}"));
        let data = std::fs::read(fixtures().join(fixture)).expect("fixture");
        let (mut packets, mut setups) = open_remux(&mut SliceSource::new(&data), 0, audio).expect("in the gate");
        for (_, init) in &mut setups {
            init.language = *b"und";
        }
        let tracks = RunTrack::from_setups(&setups);
        let config = HlsConfig {
            hls_time_us,
            start_number: 0,
            playlist_type: PlaylistType::Event,
            init_name: "init.mp4".to_owned(),
            segment_pattern: if hybrid { "segment-%d.m4s" } else { "%d.m4s" }.to_owned(),
            tracks: vec![0, audio],
            output_ts_offset_us: 0,
            make_non_negative: !hybrid,
            base_url: String::new(),
            fragment_mode: if hybrid {
                FragmentMode::Discontinuous
            } else {
                FragmentMode::Continuous
            },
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
        let (_, init) = sink.init.as_ref().expect("init written");
        assert!(
            init == &without_udta(&read("init.mp4")),
            "{folder}: init differs from the reference"
        );
    }
}

/// An input `-ss` on Matroska, with and without `Cues`, for Jellyfin's and Stratos's commands: the reference's
/// files in `corpus/golden/fixtures-hls/{jellyfin,stratos}-h264_aac_gop_mkv[_nocues]_ss<value>` (README-mkv-seek.md).
#[test]
fn run_matroska_after_an_input_seek_equals_the_reference() {
    for (fixture, tag) in [("h264_aac_gop.mkv", "mkv"), ("h264_aac_gop_nocues.mkv", "mkv_nocues")] {
        for (text, ss_us) in [
            ("0.1", 100_000i64),
            ("3", 3_000_000),
            ("4", 4_000_000),
            ("12", 12_000_000),
        ] {
            for family in ["jellyfin", "stratos"] {
                let folder = format!("{family}-h264_aac_gop_{tag}_ss{text}");
                let dir = fixtures().join("../../../../corpus/golden/fixtures-hls").join(&folder);
                let read =
                    |name: &str| std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{folder}/{name}: {e}"));
                let data = std::fs::read(fixtures().join(fixture)).expect("fixture");
                let (mut packets, mut setups) =
                    open_remux_at(&mut SliceSource::new(&data), 0, 1, Some(ss_us)).expect("in the gate");
                for (_, init) in &mut setups {
                    init.language = *b"und";
                }
                let tracks = RunTrack::from_setups(&setups);
                let jellyfin = family == "jellyfin";
                let config = HlsConfig {
                    hls_time_us: 6_000_000,
                    start_number: 1,
                    playlist_type: if jellyfin {
                        PlaylistType::Vod
                    } else {
                        PlaylistType::Event
                    },
                    init_name: "init.mp4".to_owned(),
                    segment_pattern: if jellyfin { "seg%d.mp4" } else { "%d.m4s" }.to_owned(),
                    tracks: vec![0, 1],
                    output_ts_offset_us: if jellyfin { 0 } else { ss_us },
                    make_non_negative: !jellyfin,
                    base_url: String::new(),
                    fragment_mode: if jellyfin {
                        FragmentMode::Discontinuous
                    } else {
                        FragmentMode::Continuous
                    },
                };
                let mut sink = MemorySink::default();
                run_hls(&mut SliceSource::new(&data), &mut packets, &tracks, &config, &mut sink).expect("runs");
                let playlist = if jellyfin { "index.m3u8" } else { "main.m3u8" };
                assert_eq!(
                    sink.playlist.as_deref(),
                    Some(String::from_utf8(read(playlist)).expect("text").as_str()),
                    "{folder}: playlist"
                );
                let expected = std::fs::read_dir(&dir)
                    .expect("folder")
                    .filter(|e| {
                        e.as_ref().is_ok_and(|e| {
                            let name = e.file_name().to_string_lossy().into_owned();
                            name.ends_with(".m4s") || (name.starts_with("seg") && name.ends_with(".mp4"))
                        })
                    })
                    .count();
                assert_eq!(sink.segments.len(), expected, "{folder}: segment count");
                for (name, bytes) in &sink.segments {
                    assert!(
                        bytes == &read(name),
                        "{folder}/{name}: segment differs from the reference"
                    );
                }
                let (_, init) = sink.init.as_ref().expect("init written");
                assert!(
                    init == &without_udta(&read("init.mp4")),
                    "{folder}: init differs from the reference"
                );
            }
        }
    }
}

#[test]
fn open_remux_at_refuses_a_file_without_a_video_key_frame_to_seek_to() {
    // The audio-only part of a cut file has no key frame of the video: the seek is the reference's to answer.
    let data = std::fs::read(fixtures().join("h264_aac.mkv")).expect("fixture");
    let cut = &data[..data.len().min(700)];
    assert!(open_remux_at(&mut SliceSource::new(cut), 0, 1, Some(1_000_000)).is_err());
}

/// Frame periods that are not whole milliseconds (23.976, 29.97, 30, 60 fps in 1 ms ticks): the reference's decode
/// times for the first pictures, the segment durations (`#EXTINF` from the presentation times of the segment starts) and the
/// `sidx` durations, against `corpus/golden/fixtures-hls/frac-*`.
#[test]
fn run_matroska_with_fractional_frame_periods_equals_the_reference() {
    // (golden folder, fixture, jellyfin?, -ss in microseconds)
    type Case = (&'static str, &'static str, bool, Option<i64>);
    let cases: [Case; 9] = [
        ("frac-mkv_23976_p2-jellyfin", "mkv_23976_p2.mkv", true, None),
        ("frac-mkv_23976_p2-stratos", "mkv_23976_p2.mkv", false, None),
        (
            "frac-mkv_23976_p2-stratos-ss1.5",
            "mkv_23976_p2.mkv",
            false,
            Some(1_500_000),
        ),
        ("frac-mkv_30_p2-jellyfin", "mkv_30_p2.mkv", true, None),
        ("frac-mkv_30_p2-stratos", "mkv_30_p2.mkv", false, None),
        ("frac-mkv_2997_b1-jellyfin", "mkv_2997_b1.mkv", true, None),
        ("frac-mkv_2997_b1-stratos", "mkv_2997_b1.mkv", false, None),
        ("frac-mkv_60_p2-jellyfin", "mkv_60_p2.mkv", true, None),
        ("frac-mkv_60_p2-stratos", "mkv_60_p2.mkv", false, None),
    ];
    for (folder, fixture, jellyfin, ss) in cases {
        assert_run_equals_golden(folder, fixture, jellyfin, ss);
    }
}

/// Runs `fixture` as Stratos's (or, with `jellyfin`, Jellyfin's) direct-stream line with `-hls_time 1` and compares the
/// playlist, the segments and the init file with `corpus/golden/fixtures-hls/<folder>`.
fn assert_run_equals_golden(folder: &str, fixture: &str, jellyfin: bool, ss: Option<i64>) {
    let dir = fixtures().join("../../../../corpus/golden/fixtures-hls").join(folder);
    let read = |name: &str| std::fs::read(dir.join(name)).unwrap_or_else(|e| panic!("{folder}/{name}: {e}"));
    let data = std::fs::read(fixtures().join(fixture)).expect("fixture");
    let (mut packets, mut setups) = open_remux_at(&mut SliceSource::new(&data), 0, 1, ss).expect("in the gate");
    for (_, init) in &mut setups {
        init.language = *b"und";
    }
    let tracks = RunTrack::from_setups(&setups);
    let config = HlsConfig {
        hls_time_us: 1_000_000,
        start_number: u64::from(ss.is_some()),
        playlist_type: if jellyfin {
            PlaylistType::Vod
        } else {
            PlaylistType::Event
        },
        init_name: "init.mp4".to_owned(),
        segment_pattern: if jellyfin { "seg%d.mp4" } else { "%d.m4s" }.to_owned(),
        tracks: vec![0, 1],
        output_ts_offset_us: ss.unwrap_or(0),
        make_non_negative: !jellyfin,
        base_url: String::new(),
        fragment_mode: if jellyfin {
            FragmentMode::Discontinuous
        } else {
            FragmentMode::Continuous
        },
    };
    let mut sink = MemorySink::default();
    run_hls(&mut SliceSource::new(&data), &mut packets, &tracks, &config, &mut sink).expect("runs");
    let playlist = if jellyfin { "index.m3u8" } else { "main.m3u8" };
    assert_eq!(
        sink.playlist.as_deref(),
        Some(String::from_utf8(read(playlist)).expect("text").as_str()),
        "{folder}: playlist"
    );
    let expected = std::fs::read_dir(&dir)
        .expect("folder")
        .filter(|e| {
            e.as_ref().is_ok_and(|e| {
                let name = e.file_name().to_string_lossy().into_owned();
                name.ends_with(".m4s") || (name.starts_with("seg") && name.ends_with(".mp4"))
            })
        })
        .count();
    assert_eq!(sink.segments.len(), expected, "{folder}: segment count");
    for (name, bytes) in &sink.segments {
        assert!(
            bytes == &read(name),
            "{folder}/{name}: segment differs from the reference"
        );
    }
    let (_, init) = sink.init.as_ref().expect("init written");
    assert!(
        init == &without_udta(&read("init.mp4")),
        "{folder}: init differs from the reference"
    );
}

/// H.264 whose SPS states no reorder depth: the depth the reference's decoder guesses while probing (1 for
/// `h264_norestr_d1`, whose SPS had stated 2; 2 for `h264_norestr_d2`), against `corpus/golden/fixtures-hls/norestr-*`.
#[test]
fn run_matroska_h264_without_a_stated_reorder_depth_equals_the_reference() {
    for fixture in ["h264_norestr_d1", "h264_norestr_d2"] {
        for (shape, jellyfin) in [("stratos", false), ("jellyfin", true)] {
            assert_run_equals_golden(
                &format!("norestr-{fixture}-{shape}"),
                &format!("{fixture}.mkv"),
                jellyfin,
                None,
            );
        }
    }
}

/// a stream whose deepest reordering comes after the pictures the reference probes (x264's adaptive B-frames
/// with a pyramid: depth 1 in the first pictures, 2 later) is left to the fallback.
#[test]
fn open_remux_at_refuses_h264_whose_guessed_reorder_depth_is_not_certain() {
    let data = std::fs::read(fixtures().join("h264_norestr_late.mkv")).expect("fixture");
    assert!(matches!(
        open_remux_at(&mut SliceSource::new(&data), 0, 1, None),
        Err(Error::Unsupported(reason)) if reason.contains("guessed depth is not certain")
    ));
}

/// a Matroska seek that lands on an open-GOP key frame with leading pictures goes to the fallback (the reference
/// rewrites those pictures' times); a seek to a key frame without them is still served.
#[test]
fn open_remux_at_refuses_a_seek_to_an_open_gop_key_frame_with_leading_pictures() {
    let data = std::fs::read(fixtures().join("h264_aac_open_gop_el.mkv")).expect("fixture");
    // The key frame at 2.021 s is followed by pictures shown at 1.721 to 1.921 s; the reference seeks to it from 2.20 s.
    assert!(matches!(
        open_remux_at(&mut SliceSource::new(&data), 0, 1, Some(2_200_000)),
        Err(Error::Unsupported(
            "a seek to an open-GOP key frame with leading pictures"
        ))
    ));
    // The key frame at 1.021 s has none.
    assert!(open_remux_at(&mut SliceSource::new(&data), 0, 1, Some(1_500_000)).is_ok());
}

#[test]
fn hls_packet_ranges_include_the_restored_ac3_header() {
    use sme_media::remux::mkv_remux::open_remux_with_content_encodings;
    use sme_media::remux::session::PacketSource;
    use sme_media::source::{ByteSource, ReaderSource};

    let encoded = std::fs::read(fixtures().join("h264_ac3_strip.mkv")).expect("stripped fixture");
    let original = std::fs::read(fixtures().join("h264_ac3.mkv")).expect("unstripped fixture");
    let reader = |data: Vec<u8>| {
        Box::new(ReaderSource::new(std::io::Cursor::new(data)).expect("memory source")) as Box<dyn ByteSource>
    };
    let ((mut restored, _), layout) =
        open_remux_with_content_encodings(reader(encoded.clone()), 0, 1, None, 0).expect("restored remux");
    let mut payloads = layout.wrap_bytes(reader(encoded)).expect("fixture fits the layout");
    let mut clean = SliceSource::new(&original);
    let (mut original_packets, _) = open_remux(&mut clean, 0, 1).expect("unstripped remux");
    let mut audio_frames = 0;
    while let Some(expected) = original_packets.next_packet().expect("unstripped packet") {
        let actual = restored.next_packet().expect("restored packet").expect("paired packet");
        assert_eq!(
            (actual.stream, actual.pts, actual.duration),
            (expected.stream, expected.pts, expected.duration)
        );
        let mut bytes = vec![0; usize::try_from(actual.data.size).expect("fixture packet fits memory")];
        payloads
            .read_exact_at(actual.data.offset, &mut bytes)
            .expect("restored bytes");
        let mut expected_bytes = vec![0; usize::try_from(expected.data.size).expect("fixture packet fits memory")];
        clean
            .read_exact_at(expected.data.offset, &mut expected_bytes)
            .expect("unstripped bytes");
        assert_eq!(bytes, expected_bytes);
        audio_frames += usize::from(actual.stream == 1);
    }
    assert!(audio_frames > 0);
    assert!(restored.next_packet().expect("end").is_none());
}
