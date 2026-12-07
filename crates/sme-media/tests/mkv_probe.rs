// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Matroska probe against the golden probe subsets of the tiny fixtures (reference ffprobe, exact comparison), the
//! synthetic corpus (when generated) and the hostile fixtures.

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
use sme_media::malformed::Error;
use sme_media::matroska::probe::{MatroskaProbe, probe, probe_detailed};
use sme_media::probe::{ProbeResult, StreamKind};
use sme_media::source::{ReaderSource, SliceSource};
use std::fs::File;
use std::path::{Path, PathBuf};

fn probe_path(path: &Path) -> Result<ProbeResult, Error> {
    let file = File::open(path).expect("file exists");
    probe(&mut ReaderSource::new(file).expect("length"))
}

fn probe_fixture(name: &str) -> Result<ProbeResult, Error> {
    probe_path(&fixtures().join(name))
}

fn detailed_fixture(name: &str) -> MatroskaProbe {
    let file = File::open(fixtures().join(name)).expect("fixture exists");
    probe_detailed(&mut ReaderSource::new(file).expect("length")).expect("valid fixture")
}

#[test]
fn probe_tiny_fixtures_equal_the_reference_ffprobe_subsets() {
    for name in ["h264_aac.mkv", "vp9_opus.webm"] {
        let Some(golden) = golden_probe(name) else {
            eprintln!("skipped: corpus/golden/fixtures-probe/{name}.probe.json is not present");
            continue;
        };
        let result = probe_fixture(name).expect("a valid fixture");
        // Stream durations of audio and video depend on FFmpeg's packet probing (h264_aac.mkv: the video stream carries
        // the file duration in the reference, the audio stream none); they are checked on their own below.
        assert_matches_golden(&result, &golden, name, false);
    }
}

#[test]
fn probe_stream_durations_follow_the_documented_rule() {
    // Reference: h264_aac.mkv video 0.328 (the file duration), audio none; vp9_opus.webm none for both.
    let mkv = probe_fixture("h264_aac.mkv").expect("valid");
    assert_eq!(mkv.format.duration_ms(), Some(328));
    assert_eq!(mkv.streams[0].duration_ms(), Some(328));
    assert_eq!(mkv.streams[1].duration_ms(), None);
    let webm = probe_fixture("vp9_opus.webm").expect("valid");
    assert!(webm.streams.iter().all(|s| s.duration_ms().is_none()));
}

#[test]
fn probe_detailed_keeps_codec_private_flags_and_defaults() {
    let mkv = detailed_fixture("h264_aac.mkv");
    assert_eq!(mkv.doc_type, "matroska");
    assert_eq!(mkv.timestamp_scale, 1_000_000);
    assert_eq!(mkv.tracks.len(), 2);
    let (video, audio) = (&mkv.tracks[0], &mkv.tracks[1]);
    assert_eq!(
        (video.codec_id.as_str(), video.kind),
        ("V_MPEG4/ISO/AVC", StreamKind::Video)
    );
    // The dump shows CodecPrivate of 44 bytes for the video track and 5 for the AAC audio track.
    assert_eq!((video.codec_private.len(), audio.codec_private.len()), (44, 5));
    assert_eq!(
        video.codec_private[0], 1,
        "an avcC record starts with configurationVersion 1"
    );
    assert_eq!(video.default_duration_ns, Some(100_000_000));
    assert_eq!((video.number, audio.number), (1, 2));
    assert_eq!(video.video.as_ref().map(|v| (v.width, v.height)), Some((64, 36)));
    assert_eq!(
        audio.audio.as_ref().map(|a| (a.sampling_frequency, a.channels)),
        Some((8000.0, 1))
    );
    let webm = detailed_fixture("vp9_opus.webm");
    assert_eq!(webm.doc_type, "webm");
    assert_eq!(webm.tracks[1].codec_id, "A_OPUS");
    assert_eq!(&webm.tracks[1].codec_private[..8], b"OpusHead");
}

/// The fields of the probe subset that do not depend on the encoder build that made the file.
fn assert_stable_fields(result: &ProbeResult, golden: &Json, name: &str) {
    assert_eq!(
        Some(result.format.format_name()),
        golden.get("format").get("format_name").str(),
        "{name}"
    );
    let expected = golden.get("streams").arr();
    assert_eq!(result.streams.len(), expected.len(), "{name} stream count");
    for (s, e) in result.streams.iter().zip(expected) {
        let at = format!("{name} stream {}", s.index);
        assert_eq!(Some(s.kind.name()), e.get("codec_type").str(), "{at} type");
        assert_eq!(Some(s.codec_name()), e.get("codec_name").str(), "{at} codec");
        assert_eq!(s.width.map(f64::from), e.get("width").num(), "{at} width");
        assert_eq!(s.height.map(f64::from), e.get("height").num(), "{at} height");
        let rate = e.get("sample_rate").str().map(|r| r.parse::<u32>().expect("rate"));
        assert_eq!(s.sample_rate, rate, "{at} sample rate");
        assert_eq!(s.channels.map(f64::from), e.get("channels").num(), "{at} channels");
        assert_eq!(s.channel_layout, e.get("channel_layout").str(), "{at} layout");
        assert_eq!(
            Some(s.time_base.to_string().as_str()),
            e.get("time_base").str(),
            "{at} time base"
        );
        assert_eq!(s.language.as_deref(), e.get("language").str(), "{at} language");
        let d = e.get("disposition");
        assert_eq!(
            s.disposition.default,
            d.get("default").num() == Some(1.0),
            "{at} default"
        );
        assert_eq!(s.disposition.forced, d.get("forced").num() == Some(1.0), "{at} forced");
    }
}

#[test]
fn probe_synthetic_corpus_has_the_stable_fields_of_the_probe_subset() {
    let media = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/media/synthetic");
    let golden_dir = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/probe-subset");
    let mut compared = 0;
    for (file, golden) in [
        ("h264_aac_stereo.mkv", "h264_aac_mkv"),
        ("hevc_aac_stereo.mkv", "hevc_aac_mkv"),
        ("av1_opus_stereo.mkv", "av1_opus_mkv"),
        ("opus_stereo.mka", "opus_stereo_mka"),
        ("flac_51.mka", "flac_51_mka"),
        ("ac3_51.mka", "ac3_51_mka"),
        ("h264_srt.mkv", "h264_srt_mkv"),
        ("h264_ass.mkv", "h264_ass_mkv"),
        ("hevc_hdr10_tags.mkv", "hevc_hdr10_tags_mkv"),
    ] {
        let path: PathBuf = media.join(file);
        if !path.is_file() {
            eprintln!("skipped {file}: corpus/media/synthetic is not generated (scripts/corpus)");
            continue;
        }
        let text = std::fs::read_to_string(golden_dir.join(format!("{golden}.json"))).expect("golden file");
        let result = probe_path(&path).expect("valid corpus file");
        assert_stable_fields(&result, &parse_json(&text).expect("json"), file);
        compared += 1;
    }
    eprintln!("compared {compared} of 9 synthetic files");
}

#[test]
fn probe_hostile_fixtures_return_a_result_and_never_panic() {
    // The reference plays all three (a warning for two of them); the probe may refuse a file that is cut or damaged,
    // but a cut after the headers (Tracks are in front of the clusters) still probes.
    let truncated = probe_fixture("hostile/h264_aac_trunc_half.mkv").expect("headers are intact");
    assert_eq!(truncated.streams.len(), 2);
    for name in ["hostile/h264_aac_ebml_len_zero.mkv", "hostile/vp9_opus_flips20.webm"] {
        match probe_fixture(name) {
            Ok(_) | Err(Error::Malformed(_)) => {}
            Err(other) => panic!("{name}: {other}"),
        }
    }
    // Zero-sized EBML header: the DocType is then missing and the default applies; the file starts with an EBML element.
    assert!(probe_fixture("hostile/h264_aac_ebml_len_zero.mkv").is_ok());
}

#[test]
fn probe_not_a_matroska_file_is_malformed_at_offset_zero() {
    for data in [&b""[..], b"\x00", b"ftypisom0000", b"RIFF....WAVE"] {
        match probe(&mut SliceSource::new(data)) {
            Err(Error::Malformed(m)) => assert!(m.offset <= data.len() as u64, "{m}"),
            other => panic!("expected Malformed, got {other:?}"),
        }
    }
}

#[test]
fn probe_every_truncation_of_the_fixtures_returns_a_result_without_panicking() {
    for name in ["h264_aac.mkv", "vp9_opus.webm"] {
        let data = std::fs::read(fixtures().join(name)).expect("fixture");
        for length in 0..data.len() {
            match probe(&mut SliceSource::new(&data[..length])) {
                Ok(result) => assert!(!result.streams.is_empty() || length > 0),
                Err(Error::Malformed(m)) => assert!(m.offset <= length as u64, "{name} cut {length}: {m}"),
                // A cut before the first track entry leaves nothing to probe.
                Err(Error::Unsupported(_)) => {}
                Err(other) => panic!("unexpected error: {other}"),
            }
        }
    }
}

#[test]
fn probe_wrong_doc_type_and_missing_tracks_are_malformed() {
    let mut data = std::fs::read(fixtures().join("h264_aac.mkv")).expect("fixture");
    let at = data.windows(8).position(|w| w == b"matroska").expect("DocType");
    data[at..at + 8].copy_from_slice(b"notmkvXX");
    assert!(matches!(probe(&mut SliceSource::new(&data)), Err(Error::Malformed(m)) if m.reason.contains("DocType")));
    let ebml_only = std::fs::read(fixtures().join("h264_aac.mkv")).expect("fixture")[..40].to_vec();
    assert!(
        matches!(probe(&mut SliceSource::new(&ebml_only)), Err(Error::Malformed(m)) if m.reason.contains("Segment"))
    );
}

/// an H.264 stream with fewer packets than FFmpeg's analysis needs to learn its start (8 at reorder depth 0)
/// takes the file's start and duration; with no other stream there is no start at all, which the probe does not
/// reproduce (the fit printed one).
#[test]
fn probe_h264_with_few_pictures_takes_the_files_start_or_is_not_served() {
    let later = probe_fixture("h264_later_n4.mkv").expect("probes");
    let video = later
        .streams
        .iter()
        .find(|s| s.kind == StreamKind::Video)
        .expect("video");
    let audio = later
        .streams
        .iter()
        .find(|s| s.kind == StreamKind::Audio)
        .expect("audio");
    let extra = video.ffprobe_extra.as_ref().expect("served");
    assert_eq!(
        Some(extra.start_pts),
        audio.ffprobe_extra.as_ref().map(|a| a.start_pts),
        "the file's start, not the video's own 0.5 s"
    );
    assert!(extra.duration_ts.is_some() && video.duration == later.format.duration);
    assert!(
        later.analysis_needed.is_some(),
        "the analysis must still read the video packets"
    );

    let only = probe_fixture("h264_only_n4.mkv").expect("probes");
    assert!(
        only.streams.iter().all(|s| s.ffprobe_extra.is_none()),
        "no start known: left to ffprobe"
    );
}

/// a file with enough packets records how far the analysis must read for the stream's own start.
#[test]
fn probe_h264_with_enough_pictures_records_the_analysis_it_needs() {
    // `h264_aac_bf_44k.mkv` has more pictures than depth 2 needs (4); the reference prints no video duration for it.
    let result = probe_fixture("h264_aac_bf_44k.mkv").expect("probes");
    let needed = result.analysis_needed.expect("an H.264 stream");
    assert!(needed.bytes > 0 && needed.bytes < 1_000_000, "{needed:?}");
    assert!(needed.micros > 0 && needed.micros < 2_000_000, "{needed:?}");
    let video = result
        .streams
        .iter()
        .find(|s| s.kind == StreamKind::Video)
        .expect("video");
    assert_eq!(video.duration, None);
}

/// Tests the video_has_duration rule on both sides and non-whole-sample CodecDelay.
#[test]
fn probe_opus_video_has_duration_and_codec_delay_rounding() {
    // Side 1 (!video_has_duration): h264_opus.mkv has its own start, served.
    let mkv = probe_fixture("h264_opus.mkv").expect("valid");
    let audio = mkv.streams.iter().find(|s| s.codec_name() == "opus").expect("opus");
    let extra = audio.ffprobe_extra.as_ref().expect("served");
    assert_eq!(extra.sample_fmt, Some(sme_media::opus_head::SAMPLE_FMT));
    assert_eq!(extra.initial_padding, 312);

    // Side 2 (video_has_duration): vp9_opus.webm took file timing, ffprobe_extra is None.
    let webm = probe_fixture("vp9_opus.webm").expect("valid");
    let audio_webm = webm.streams.iter().find(|s| s.codec_name() == "opus").expect("opus");
    assert!(audio_webm.ffprobe_extra.is_none());

    // Non-whole-sample CodecDelay: h264_opus_delay651.mkv has 6.51 ms = 312.48 samples -> rounds to 312.
    let delay_mkv = probe_fixture("h264_opus_delay651.mkv").expect("valid");
    let audio_delay = delay_mkv
        .streams
        .iter()
        .find(|s| s.codec_name() == "opus")
        .expect("opus");
    assert_eq!(audio_delay.ffprobe_extra.as_ref().map(|e| e.initial_padding), Some(312));
}
