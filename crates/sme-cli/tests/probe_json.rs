// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The probe family (CLI-03): the JSON writer against the reference ffprobe's full output for the tiny fixtures
//! (`corpus/golden/fixtures-ffprobe/`, 8.1.3-Jellyfin, the command of CLI-01 V01), the gate, and probe mode of the
//! `sme` program (`sme probe …`, `sme-probe`) with its fallback to `SME_FFPROBE_PATH`.

#[path = "../../sme-media/tests/common/golden.rs"]
mod golden;
#[path = "../../sme-media/tests/common/json.rs"]
mod json;
#[path = "../../sme-media/tests/common/json_arr.rs"]
mod json_arr;
#[path = "../../sme-media/tests/common/json_get.rs"]
mod json_get;
#[path = "../../sme-media/tests/common/json_num.rs"]
mod json_num;
#[cfg(unix)]
mod support;

use golden::{assert_matches_golden, golden_probe};
use json::{Json, parse_json};
use sme_cli::args::{Program, parse};
use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use sme_cli::probe_mode::{ProbeAnswer, answer};
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

/// The tiny fixtures of `sme-media` (the shared helper's own `fixtures()` is relative to that crate).
fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures")
}

fn reference(name: &str) -> Json {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-ffprobe")
        .join(format!("{name}.json"));
    parse_json(&std::fs::read_to_string(&path).expect("reference output committed")).expect("valid JSON")
}

fn ours(name: &str, sections: Sections) -> (String, sme_media::ProbeResult) {
    let path = fixtures().join(name);
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    let size = std::fs::metadata(&path).expect("size").len();
    let json = write_json(&result, sections, InputFile { filename: name, size });
    (json, result)
}

/// Every value we print is the reference's value at the same path, and our keys come in the reference's order.
fn assert_subset(ours: &Json, reference: &Json, at: &str) {
    match (ours, reference) {
        (Json::Obj(fields), Json::Obj(ref_fields)) => {
            let mut last = None;
            for (key, value) in fields {
                let position = ref_fields.iter().position(|(k, _)| k == key);
                let Some(position) = position else {
                    panic!("{at}.{key}: not in the reference output");
                };
                assert!(last < Some(position), "{at}.{key}: out of ffprobe's order");
                last = Some(position);
                assert_subset(value, &ref_fields[position].1, &format!("{at}.{key}"));
            }
        }
        (Json::Arr(items), Json::Arr(ref_items)) => {
            assert_eq!(items.len(), ref_items.len(), "{at}: length");
            for (i, (item, ref_item)) in items.iter().zip(ref_items).enumerate() {
                assert_subset(item, ref_item, &format!("{at}[{i}]"));
            }
        }
        _ => assert_eq!(ours, reference, "{at}"),
    }
}

#[test]
fn write_json_mp4_fixtures_are_a_subset_of_the_reference_output_in_its_order() {
    // Left out: mkv_multi.mkv (its attachment stream is not in the model yet, `NOT_IN_MODEL`) and mp4_editlist.mp4
    // (the MP4 probe gives the edited video track 0.329 s where ffprobe says 0.200 s: a PROBE-02 gap report).
    for name in [
        "h264_aac.mp4",
        "h264_aac_fmp4.mp4",
        "h264_aac.mkv",
        "vp9_opus.webm",
        "mp4_bframes.mp4",
        "mov_qt.mov",
        // tags in both containers, the language suffix and prefix rules, the case-insensitive replace.
        "tags.mp4",
        "tags.mkv",
        "tags_udta.mp4",
        "tags_late.mkv",
        // the `chapters` array in both containers.
        "chapters.mkv",
    ] {
        let (json, _) = ours(name, ALL);
        let parsed = parse_json(&json).unwrap_or_else(|| panic!("{name}: our output is valid JSON:\n{json}"));
        assert_subset(&parsed, &reference(name), name);
    }
}

#[test]
fn write_json_lines_are_byte_identical_to_the_reference_lines() {
    let (json, _) = ours("h264_aac.mp4", ALL);
    let reference = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/fixtures-ffprobe/h264_aac.mp4.json"),
    )
    .expect("reference");
    // Same layout: every line of ours (indentation included, trailing comma aside) is a line of the reference.
    for line in json.lines() {
        let bare = line.trim_end_matches(',');
        assert!(
            reference.lines().any(|r| r.trim_end_matches(',') == bare),
            "not a reference line: {line:?}"
        );
    }
    assert!(json.ends_with("}\n"));
}

#[test]
fn write_json_only_the_sections_asked_for() {
    let format_only = Sections {
        format: true,
        ..Sections::default()
    };
    let (json, _) = ours("h264_aac.mp4", format_only);
    let parsed = parse_json(&json).expect("valid");
    assert!(matches!(parsed.get("streams"), Json::Null));
    assert_eq!(parsed.get("format").get("size").str(), Some("3929"));
}

#[test]
fn write_json_agrees_with_the_golden_probe_subset() {
    // The probe itself equals fixtures-probe (sme-media's test); the writer prints those values unchanged.
    let (json, result) = ours("h264_aac.mp4", ALL);
    let golden = golden_probe("h264_aac.mp4").expect("fixtures-probe committed");
    assert_matches_golden(&result, &golden, "h264_aac.mp4", true);
    let parsed = parse_json(&json).expect("valid");
    assert_eq!(
        parsed.get("format").get("duration"),
        golden.get("format").get("duration")
    );
    assert_eq!(
        parsed.get("format").get("bit_rate"),
        golden.get("format").get("bit_rate")
    );
}

#[test]
fn matroska_h264_and_aac_state_everything_their_records_hold_but_vp9_does_not() {
    let (_, mkv) = ours("h264_aac.mkv", ALL);
    let missing = missing_fields(&mkv, ALL);
    for field in [
        "streams.profile",
        "streams.pix_fmt",
        "streams.level",
        "streams.nal_length_size",
        "streams.bits_per_raw_sample",
    ] {
        assert!(
            !missing.contains(&field),
            "{field} comes from CodecPrivate: {missing:?}"
        );
    }
    // VP9 in WebM has no record: profile, pixel format and level are in the bitstream, so SME leaves it to ffprobe.
    let (_, webm) = ours("vp9_opus.webm", ALL);
    let missing = missing_fields(&webm, ALL);
    for field in ["streams.profile", "streams.pix_fmt", "streams.level"] {
        assert!(missing.contains(&field), "{field} in {missing:?}");
    }
}

#[test]
fn a_fragmented_mp4_still_lacks_r_frame_rate_because_the_reference_guesses_it() {
    // The reference prints `20/1` for `h264_aac_fmp4.mp4` (a guess from packet timestamps, `10/1` would be the stated rate).
    let (_, result) = ours("h264_aac_fmp4.mp4", ALL);
    let missing = missing_fields(&result, ALL);
    assert!(missing.contains(&"streams.r_frame_rate"), "{missing:?}");
    assert!(!missing.contains(&"streams.avg_frame_rate"), "{missing:?}");
}

#[test]
fn missing_fields_today_names_what_the_model_lacks_so_sme_falls_back() {
    let (_, result) = ours("h264_aac.mp4", ALL);
    let missing = missing_fields(&result, ALL);
    // The MP4 probe reads profile and pixel format since T03, so SME no longer falls back for them.
    // frame rates and the codec tag are in the model for a progressive MP4.
    for field in [
        "streams.pix_fmt",
        "streams.profile",
        "streams.r_frame_rate",
        "streams.avg_frame_rate",
        "streams.codec_tag_string",
        // the records of both containers.
        "streams.level",
        "streams.nal_length_size",
        "streams.bits_per_raw_sample",
        // bit rates, tags and the file's start time.
        "streams.bit_rate",
        "streams.tags",
        "format.start_time",
        "format.tags",
    ] {
        assert!(!missing.contains(&field), "{field} is in the model now: {missing:?}");
    }
    // the chapters are in the model (this file has none, completely).
    assert!(!missing.contains(&"chapters"), "{missing:?}");
    // an H.264 stream's aspect ratios, field order and colour come from its SPS.
    assert!(!missing.contains(&"streams.video_signal"), "{missing:?}");
    // VP9 has no SPS reader: its signal fields are not known.
    let (_, webm) = ours("vp9_opus.webm", ALL);
    assert!(missing_fields(&webm, ALL).contains(&"streams.video_signal"));
    let command = parse(
        Program::Ffprobe,
        &[
            "-v",
            "warning",
            "-print_format",
            "json",
            "-show_streams",
            "-show_format",
            "-i",
            fixtures().join("vp9_opus.webm").to_str().expect("UTF-8 path"),
        ]
        .map(str::to_owned),
    )
    .expect("parses");
    assert!(matches!(answer(&command), ProbeAnswer::Fallback(reason) if reason.starts_with("not probed yet")));
}

#[test]
fn answer_malformed_missing_and_unsupported_inputs_fall_back() {
    for path in [
        fixtures().join("hostile/h264_aac_trunc16.mp4"),
        // VP9 in WebM: the probe does not reproduce its bitstream fields (H.264 + AAC Matroska is served since).
        fixtures().join("vp9_opus.webm"),
        fixtures().join("no-such-file.mp4"),
    ] {
        let command = parse(
            Program::Ffprobe,
            &[
                "-print_format",
                "json",
                "-show_format",
                "-show_streams",
                "-i",
                path.to_str().expect("UTF-8"),
            ]
            .map(str::to_owned),
        )
        .expect("parses");
        assert!(
            matches!(answer(&command), ProbeAnswer::Fallback(_)),
            "{}",
            path.display()
        );
    }
}

// --- probe mode of the program ---

#[cfg(unix)]
mod program {
    use super::support::Locked;
    use super::*;
    use std::process::{Command, Stdio};

    const SME: &str = env!("CARGO_BIN_EXE_sme");

    struct Dir(PathBuf);

    impl Dir {
        fn new(name: &str) -> Self {
            let dir = std::env::temp_dir().join(format!("sme-probe-it-{}-{name}", std::process::id()));
            let _ = std::fs::remove_dir_all(&dir);
            std::fs::create_dir_all(&dir).expect("create the test folder");
            Self(dir)
        }

        /// A fake ffprobe that prints its arguments, one per line.
        fn fake(&self) -> PathBuf {
            let path = self.0.join("ffprobe-fake");
            super::support::write_executable(
                &path,
                "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done\n",
                0o755,
            );
            path
        }
    }

    impl Drop for Dir {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.0);
        }
    }

    /// A file `sme` cannot answer yet (a VP9 stream has no SPS reader), so the command reaches the fallback.
    fn mp4() -> String {
        fixtures().join("vp9_opus.webm").to_str().expect("UTF-8").to_owned()
    }

    #[test]
    fn sme_probe_subcommand_hands_the_ffprobe_arguments_without_probe_to_the_fallback() {
        let dir = Dir::new("sub");
        let out = Command::new(SME)
            .args(["probe", "-print_format", "json", "-show_streams", "-i", &mp4()])
            .env("SME_FFPROBE_PATH", dir.fake())
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("-print_format\njson\n-show_streams\n-i\n{}\n", mp4())
        );
    }

    #[test]
    fn sme_started_as_sme_probe_is_in_probe_mode() {
        let dir = Dir::new("link");
        let link = dir.0.join("sme-probe");
        std::os::unix::fs::symlink(SME, &link).expect("link");
        let out = Command::new(&link)
            .args(["-v", "warning", "-i", &mp4()])
            .env("SME_FFPROBE_PATH", dir.fake())
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme-probe");
        assert_eq!(out.status.code(), Some(0));
        assert_eq!(
            String::from_utf8_lossy(&out.stdout),
            format!("-v\nwarning\n-i\n{}\n", mp4())
        );
    }

    #[test]
    fn sme_probe_answers_a_format_probe_itself_with_the_reference_lines() {
        // the first command the engine answers itself. `-show_format` needs no field the model lacks for
        // this file; no `SME_FFPROBE_PATH`, so the answer must come from the engine.
        let out = Command::new(SME)
            .args([
                "probe",
                "-v",
                "warning",
                "-print_format",
                "json",
                "-show_format",
                "-i",
                "h264_aac.mp4",
            ])
            .current_dir(fixtures())
            .env_remove("SME_FFPROBE_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        let json = String::from_utf8(out.stdout).expect("UTF-8");
        let reference = std::fs::read_to_string(
            Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/fixtures-ffprobe/h264_aac.mp4.json"),
        )
        .expect("reference");
        for line in json.lines() {
            let bare = line.trim_end_matches(',');
            assert!(
                reference.lines().any(|r| r.trim_end_matches(',') == bare),
                "not a reference line: {line:?}"
            );
        }
        let (ours, theirs) = (parse_json(&json).expect("valid"), super::reference("h264_aac.mp4"));
        for key in ["format_name", "start_time", "duration", "size", "bit_rate", "tags"] {
            assert_eq!(
                ours.get("format").get(key),
                theirs.get("format").get(key),
                "format.{key}"
            );
        }
    }

    #[test]
    fn sme_probe_without_a_configured_ffprobe_fails_closed() {
        let out = Command::new(SME)
            .args(["probe", "-print_format", "json", "-show_streams", "-i", &mp4()])
            .env_remove("SME_FFPROBE_PATH")
            .env("SME_FFMPEG_PATH", "/bin/true")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(out.status.code(), Some(125));
        assert!(out.stdout.is_empty());
        assert!(String::from_utf8_lossy(&out.stderr).contains("SME_FFPROBE_PATH"));
    }
}

#[test]
fn missing_fields_for_mp4_fixtures_are_only_the_fields_of_day_t19() {
    // bits_per_sample, side data and attachment streams are decided per file. What the MP4 fixtures still
    // lack is what a later step adds (aspect ratios, colour, field order, chapters); after it, `sme probe` answers them.
    // `codec_long_name` waits for full ffprobe parity before `sme` answers.
    const T19: [&str; 9] = [
        "streams.codec_long_name",
        "streams.sample_aspect_ratio",
        "streams.display_aspect_ratio",
        "streams.color_range",
        "streams.color_space",
        "streams.color_transfer",
        "streams.color_primaries",
        "streams.field_order",
        "chapters",
    ];
    // h264_aac_fmp4.mp4 also lacks `format.start_time` and `r_frame_rate` (fragmented: known gaps, reported).
    for name in ["h264_aac.mp4", "mp4_bframes.mp4", "mov_qt.mov"] {
        let (_, result) = ours(name, ALL);
        let missing = missing_fields(&result, ALL);
        let other: Vec<_> = missing.iter().filter(|f| !T19.contains(f)).collect();
        assert!(
            other.is_empty(),
            "{name}: missing beyond T19: {other:?} (all: {missing:?})"
        );
    }
}

/// Matroska with H.264 and AAC-LC (and SubRip) is answered whole and equals ffprobe's output byte for byte; the
/// files with an attachment (`mkv_multi.mkv`) or a codec the probe does not reproduce (VP9) are left to ffprobe.
#[test]
fn matroska_probe_is_served_and_byte_identical_to_the_reference_for_h264_aac() {
    for name in [
        "h264_aac.mkv",
        "chapters.mkv",
        "tags.mkv",
        "tags_late.mkv",
        "h264_aac_bf_44k.mkv",
        // the video takes the file's start and duration.
        "h264_later_n4.mkv",
    ] {
        let (json, result) = ours(name, ALL);
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let golden_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-ffprobe")
            .join(format!("{name}.json"));
        if let Ok(golden) = std::fs::read_to_string(golden_path) {
            assert!(json == golden, "{name}: differs from the reference's output");
        }
    }
    // a video-only file with few pictures has no start in ffprobe's answer.
    for name in ["vp9_opus.webm", "mjpeg_aac.mkv", "h264_only_n4.mkv"] {
        let (_, result) = ours(name, ALL);
        assert!(!missing_fields(&result, ALL).is_empty(), "{name}: left to ffprobe");
    }
}

/// subtitle streams (SubRip, ASS, PGS with the size of its presentation segments) and attachment streams (fonts
/// named from the MIME type, one with a description, one of a type with no codec) are answered whole and equal ffprobe's
/// output, with the dispositions the file sets (default, forced, hearing impaired).
#[test]
fn matroska_subtitles_and_attachments_are_served_and_equal_to_the_reference() {
    for name in ["mkv_multi.mkv", "mkv_pgs_ass_font.mkv", "mkv_subs_variants.mkv"] {
        let (json, result) = ours(name, ALL);
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        assert!(
            parse_json(&json).expect("valid JSON") == reference(name),
            "{name}: differs from the reference's output"
        );
    }
}

/// the sparse-subtitle rule. On a 12 s file whose subtitle cues start at 3 s the reference gives SubRip the
/// file's start and duration and PGS no size, because its analysis stopped before them; the probe cannot tell where it
/// stops, so a first subtitle packet past the packet that decides the video's start leaves the file to ffprobe.
#[test]
fn matroska_late_subtitle_is_left_to_ffprobe() {
    let (_, result) = ours("subs_late_12s.mkv", ALL);
    let missing = missing_fields(&result, ALL);
    assert!(missing.contains(&"streams.ffprobe_fields"), "{missing:?}");
}

/// HEVC in MP4 (Main, Main 10, full range, cropped, bt2020/PQ colour) is answered whole and equals ffprobe's
/// output byte for byte.
#[test]
fn hevc_mp4_probe_is_served_and_byte_identical_to_the_reference() {
    for name in ["hevc_aac_probe.mp4", "hevc_main10_crop.mp4", "hevc_yuvj420p.mp4"] {
        let (json, result) = ours(name, ALL);
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let golden_path = Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-ffprobe")
            .join(format!("{name}.json"));
        let golden = std::fs::read_to_string(golden_path).expect("golden");
        assert!(json == golden, "{name}: differs from the reference's output");
    }
}

/// Opus in Matroska (CodecDelay is initial padding, rounding non-whole-sample delays)
/// and in MP4 without edit list or with pre-skip trimming edit list, across families 0, 1, 2.
#[test]
fn opus_probe_is_served_and_equal_to_the_reference() {
    for name in [
        "h264_opus.mkv",
        "h264_opus_delay651.mkv",
        "opus_51.mkv",
        "opus_noedit.mp4",
    ] {
        let (json, result) = ours(name, ALL);
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        assert!(
            parse_json(&json).expect("valid JSON") == reference(name),
            "{name}: differs from the reference's output"
        );
    }
    for name in [
        "opus_51_f1.mkv",
        "opus_51_f1.mp4",
        "opus_ambi_f2.mkv",
        "opus_ambi_f2.mp4",
    ] {
        let (json, result) = ours(name, ALL);
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        assert!(
            parse_json(&json).expect("valid JSON") == reference(name),
            "{name}: differs from the reference's output"
        );
    }
}

/// The `video_has_duration` rule on each side.
/// - Side 1 (!video_has_duration): an Opus stream that has sufficient packet evidence to determine its
///   own start PTS is served with StreamExtra (`h264_opus.mkv`).
/// - Side 2 (video_has_duration): an Opus stream whose start is not independently known and takes the
///   file container's timing (`vp9_opus.webm`) is refused from StreamExtra and left to ffprobe.
#[test]
fn opus_probe_video_has_duration_rule_tests_both_sides() {
    // Side 1: h264_opus.mkv - audio stream has its own verified start (!video_has_duration), served.
    let h264_opus = fixtures().join("h264_opus.mkv");
    let result1 = sme_media::probe_reader(std::fs::File::open(&h264_opus).expect("fixture")).expect("probes");
    let audio1 = result1
        .streams
        .iter()
        .find(|s| s.codec_name() == "opus")
        .expect("opus audio");
    assert!(audio1.ffprobe_extra.is_some(), "h264_opus.mkv audio must be served");
    assert_eq!(
        missing_fields(&result1, ALL),
        Vec::<&str>::new(),
        "h264_opus.mkv served"
    );

    // Side 2: vp9_opus.webm - audio stream took file timing (video_has_duration), left to ffprobe.
    let vp9_opus = fixtures().join("vp9_opus.webm");
    let result2 = sme_media::probe_reader(std::fs::File::open(&vp9_opus).expect("fixture")).expect("probes");
    let audio2 = result2
        .streams
        .iter()
        .find(|s| s.codec_name() == "opus")
        .expect("opus audio");
    assert!(
        audio2.ffprobe_extra.is_none(),
        "vp9_opus.webm audio must not have StreamExtra"
    );
    assert!(
        missing_fields(&result2, ALL).contains(&"streams.ffprobe_fields"),
        "vp9_opus.webm left to ffprobe"
    );
}

/// Opus with mapping family 255 falls back to ffprobe.
#[test]
fn opus_with_unhandled_mapping_family_is_left_to_ffprobe() {
    let name = "opus_51_f1.mkv";
    let path = fixtures().join(name);
    let mut bytes = std::fs::read(&path).expect("fixture");
    let target = b"OpusHead";
    let pos = bytes
        .windows(target.len())
        .position(|w| w == target)
        .expect("OpusHead in fixture");
    bytes[pos + 18] = 255;
    let path = std::env::temp_dir().join(format!("sme-gem18-{}-f255.mkv", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "unhandled Opus mapping family 255 must fall back to ffprobe"
    );
}

/// Opus in MP4 without dOps box falls back to ffprobe.
#[test]
fn opus_in_mp4_without_dops_is_left_to_ffprobe() {
    let name = "opus_51_f1.mp4";
    let path = fixtures().join(name);
    let mut bytes = std::fs::read(&path).expect("fixture");
    let target = b"dOps";
    let pos = bytes
        .windows(target.len())
        .position(|w| w == target)
        .expect("dOps in fixture");
    bytes[pos..pos + 4].copy_from_slice(b"dOpX");
    let path = std::env::temp_dir().join(format!("sme-gem18-{}-dopx.mp4", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "Opus in MP4 without dOps must fall back to ffprobe"
    );
}

/// AC-3 and E-AC-3 in Matroska (stereo and 5.1, with and without mixing metadata) are answered whole and equal
/// ffprobe's output; the stripped-header file (`ContentEncodings`) stays with ffprobe.
#[test]
fn ac3_in_matroska_is_served_and_equal_to_the_reference() {
    for name in [
        "h264_ac3.mkv",
        "h264_ac3_51.mkv",
        "h264_ac3_51_mix.mkv",
        "h264_eac3.mkv",
        "h264_eac3_51.mkv",
    ] {
        let (json, result) = ours(name, ALL);
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        assert!(
            parse_json(&json).expect("valid JSON") == reference(name),
            "{name}: differs from the reference's output"
        );
    }
    let (_, result) = ours("h264_ac3_strip.mkv", ALL);
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "stripped AC-3 is left to ffprobe"
    );
}

/// AC-3 and E-AC-3 in MP4 (stereo and 5.1, with and without mixing metadata) are answered whole, with the
/// `Audio Service Type` side data of the `dac3`/`dec3` box and the bit rate of the sync headers, and equal ffprobe's output.
#[test]
fn ac3_in_mp4_is_served_and_equal_to_the_reference() {
    for name in [
        "h264_ac3.mp4",
        "h264_ac3_51.mp4",
        "h264_ac3_51_mix.mp4",
        "h264_eac3.mp4",
        "h264_eac3_51.mp4",
    ] {
        let (json, result) = ours(name, ALL);
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        assert!(
            parse_json(&json).expect("valid JSON") == reference(name),
            "{name}: differs from the reference's output"
        );
    }
}

/// The refusal path: when the sync headers of the packets disagree with each other the stream is
/// left to ffprobe, in Matroska and in MP4; the same files unchanged are answered.
#[test]
fn ac3_whose_sync_headers_disagree_is_left_to_ffprobe() {
    for name in ["h264_ac3.mkv", "h264_ac3.mp4"] {
        let (_, whole) = ours(name, ALL);
        assert_eq!(missing_fields(&whole, ALL), Vec::<&str>::new(), "{name} unchanged");
        let mut bytes = std::fs::read(fixtures().join(name)).expect("fixture");
        // The second sync word (0x0B77) is the second frame's; flipping a bit of its frame size code changes its bit rate.
        let second = bytes
            .windows(2)
            .enumerate()
            .filter(|(_, w)| *w == [0x0B, 0x77])
            .map(|(at, _)| at)
            .nth(1)
            .expect("a second AC-3 frame");
        bytes[second + 4] ^= 0x04;
        let path = std::env::temp_dir().join(format!("sme-t45b-{}-{name}", std::process::id()));
        std::fs::write(&path, &bytes).expect("write");
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
        std::fs::remove_file(&path).expect("remove");
        assert!(
            !missing_fields(&result, ALL).is_empty(),
            "{name}: headers that disagree must fall back"
        );
    }
}

/// AV1 in MP4 (profile, level, pix_fmt, colour fields, bit rate, nb_frames) is answered whole and equals
/// ffprobe's output.
#[test]
fn av1_in_mp4_is_served_and_equal_to_the_reference() {
    for (name, golden_name) in [
        ("av1_aac.mp4", "av1_aac.mp4"),
        ("av1/av1_main_8bit_420.mp4", "av1_main_8bit_420.mp4"),
        // Colours and range come from the sequence header (with and without a `colr` box).
        ("av1/av1_bt709_full.mp4", "av1_bt709_full.mp4"),
        ("av1/av1_pq_nocolr.mp4", "av1_pq_nocolr.mp4"),
    ] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let size = std::fs::metadata(&path).expect("size").len();
        let filename = Path::new(name).file_name().and_then(|f| f.to_str()).unwrap_or(name);
        let json = write_json(&result, ALL, InputFile { filename, size });
        assert!(
            parse_json(&json).expect("valid JSON") == reference(golden_name),
            "{name}: differs from the reference's output"
        );
    }
}

/// Truncated or mutated `av1C` in an AV1 MP4 keeps the fallback (missing fields reported).
#[test]
fn av1_with_truncated_or_mutated_av1c_is_left_to_ffprobe() {
    let name = "av1_aac.mp4";
    let bytes = std::fs::read(fixtures().join(name)).expect("fixture");
    let av1c_pos = bytes.windows(4).position(|w| w == b"av1C").expect("av1C box exists");

    // Truncated av1C: set box size to smaller than header or cut payload
    let mut truncated = bytes.clone();
    truncated[av1c_pos - 4..av1c_pos].copy_from_slice(&4u32.to_be_bytes());
    if let Ok(result) = sme_media::probe_reader(std::io::Cursor::new(&truncated)) {
        assert!(
            !missing_fields(&result, ALL).is_empty(),
            "truncated av1C must fall back"
        );
    }

    // Mutated av1C: invalid marker/version byte (first byte of av1C payload)
    let mut mutated = bytes.clone();
    mutated[av1c_pos + 4] = 0x00; // invalid marker (bit 7 must be 1, version must be 1)
    let result = sme_media::probe_reader(std::io::Cursor::new(&mutated)).expect("probes");
    let missing = missing_fields(&result, ALL);
    assert!(
        !missing.is_empty(),
        "mutated av1C must fall back, got missing: {missing:?}"
    );
}

/// VP9 in MP4 (`vp09` + `vpcC`) is answered whole and equals ffprobe's output; colour space and range come from
/// the first key frame's header (BT.709 full range, BT.2020 10-bit).
#[test]
fn vp9_in_mp4_is_served_and_equal_to_the_reference() {
    for golden_name in ["vp9_profile0_8bit_420.mp4", "vp9_bt709_full.mp4", "vp9_pq10.mp4"] {
        let name = format!("vp9/{golden_name}");
        let path = fixtures().join(&name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let size = std::fs::metadata(&path).expect("size").len();
        let json = write_json(
            &result,
            ALL,
            InputFile {
                filename: golden_name,
                size,
            },
        );
        assert!(
            parse_json(&json).expect("valid JSON") == reference(golden_name),
            "{name}: differs from the reference's output"
        );
    }
}

/// A `vpcC` whose bit depth disagrees with the key frame's header is left to ffprobe.
#[test]
fn vp9_whose_vpcc_disagrees_with_the_key_frame_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("vp9/vp9_bt709_full.mp4")).expect("fixture");
    let vpcc_pos = bytes.windows(4).position(|w| w == b"vpcC").expect("vpcC box exists");
    let mut mutated = bytes.clone();
    // Version and flags (4), profile, level, then bit depth (4 bits), subsampling (3), range (1): 10-bit 4:2:0.
    mutated[vpcc_pos + 4 + 6] = (10 << 4) | (1 << 1);
    let result = sme_media::probe_reader(std::io::Cursor::new(&mutated)).expect("probes");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "disagreeing vpcC must fall back"
    );
}

/// Truncated or mutated `vpcC` in a VP9 MP4 keeps the fallback (missing fields reported).
#[test]
fn vp9_with_truncated_or_mutated_vpcc_is_left_to_ffprobe() {
    let name = "vp9/vp9_profile0_8bit_420.mp4";
    let bytes = std::fs::read(fixtures().join(name)).expect("fixture");
    let vpcc_pos = bytes.windows(4).position(|w| w == b"vpcC").expect("vpcC box exists");

    // Truncated vpcC: set box size to smaller than header
    let mut truncated = bytes.clone();
    truncated[vpcc_pos - 4..vpcc_pos].copy_from_slice(&4u32.to_be_bytes());
    if let Ok(result) = sme_media::probe_reader(std::io::Cursor::new(&truncated)) {
        assert!(
            !missing_fields(&result, ALL).is_empty(),
            "truncated vpcC must fall back"
        );
    }

    // Mutated vpcC: invalid profile (profile 4 > 3)
    let mut mutated = bytes.clone();
    mutated[vpcc_pos + 4 + 4] = 4; // version (1) + flags (3) + profile offset = +8 from vpcC tag
    let result = sme_media::probe_reader(std::io::Cursor::new(&mutated)).expect("probes");
    let missing = missing_fields(&result, ALL);
    assert!(
        !missing.is_empty(),
        "mutated vpcC must fall back, got missing: {missing:?}"
    );
}

/// MP3 in MP4 probe (`mp4a`, object type 0x6B/0x69, first frame through `mpeg_audio_header.rs`).
#[test]
fn mp3_in_mp4_is_served_and_equal_to_the_reference() {
    let name = "h264_mp3.mp4";
    let path = fixtures().join(name);
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
    let size = std::fs::metadata(&path).expect("size").len();
    let json = write_json(&result, ALL, InputFile { filename: name, size });
    let ours = parse_json(&json).expect("valid JSON");
    let gold = reference(name);
    assert_eq!(ours, gold, "{name}: differs from reference output");

    // Explicit checks on the audio stream as specified acceptance:
    let audio = result
        .streams
        .iter()
        .find(|s| s.kind == sme_media::probe::StreamKind::Audio)
        .expect("audio stream");
    assert_eq!(audio.codec_name(), "mp3");
    assert_eq!(audio.sample_rate, Some(44100));
    assert_eq!(audio.channels, Some(1));
    assert_eq!(audio.channel_layout, Some("mono"));
    assert_eq!(audio.bit_rate, Some(32622));
    assert_eq!(audio.ffprobe_extra.as_ref().and_then(|e| e.sample_fmt), Some("fltp"));
}

/// Truncated or mutated first MP3 audio frame in an MP4 falls back to ffprobe.
#[test]
fn mp3_with_truncated_or_mutated_first_frame_is_left_to_ffprobe() {
    let name = "h264_mp3.mp4";
    let bytes = std::fs::read(fixtures().join(name)).expect("fixture");
    // Find the audio sample start: sync word 0xFF 0xFB at pos 1615
    let sync_pos = bytes
        .windows(2)
        .position(|w| w == [0xFF, 0xFB])
        .expect("MPEG audio sync word exists");

    // Mutated sync word (corrupt header)
    let mut mutated = bytes.clone();
    mutated[sync_pos] = 0x00;
    let result = sme_media::probe_reader(std::io::Cursor::new(&mutated)).expect("probes");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "mutated first MP3 frame must fall back"
    );

    // Truncated file cutting the audio sample
    let truncated = &bytes[..sync_pos + 2];
    if let Ok(result) = sme_media::probe_reader(std::io::Cursor::new(truncated)) {
        assert!(
            !missing_fields(&result, ALL).is_empty(),
            "truncated MP3 sample must fall back"
        );
    }
}

/// MP3 in MP4 is served now (compared with the reference in `audio_copy.rs`); the run happens in
/// a temporary folder.
#[test]
fn remux_serves_mp3_in_mp4() {
    let input_path = fixtures().join("h264_mp3.mp4");
    let input_str = input_path.to_str().expect("UTF-8");
    let command_line = format!(
        "-nostdin -i {input_str} -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy \
         -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
         -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 \
         -hls_segment_filename seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 \
         -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8"
    );
    let strings: Vec<String> = command_line.split_whitespace().map(str::to_owned).collect();
    let command = sme_cli::args::parse(sme_cli::args::Program::Ffmpeg, &strings).expect("parses");
    let mut plan = sme_cli::remux_mode::plan(&command).expect("plan");
    let dir = std::path::PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("mp3-in-mp4-{}", std::process::id()));
    std::fs::create_dir_all(&dir).expect("folder");
    plan.playlist = dir.join("index.m3u8").display().to_string();
    plan.config.segment_pattern = dir.join("seg%d.mp4").display().to_string();
    plan.config.init_name = "init.mp4".to_owned();
    assert!(matches!(
        sme_cli::remux_mode::run(&plan),
        sme_cli::remux_mode::RemuxOutcome::Done
    ));
}

/// A 5.1 TrueHD stream names the major sync's `5.1(side)`, not the generic 5.1 layout.
#[test]
fn truehd_51_in_matroska_names_the_side_layout() {
    let (json, result) = ours("h264_truehd_51.mkv", ALL);
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "h264_truehd_51.mkv");
    assert!(
        parse_json(&json).expect("valid JSON") == reference("h264_truehd_51.mkv"),
        "h264_truehd_51.mkv: differs from the reference's output"
    );
}

/// A 5.1 DTS core names ffprobe's `5.1(side)`, not the generic 5.1 layout.
#[test]
fn dts_51_in_matroska_names_the_side_layout() {
    let (json, result) = ours("h264_dts_51.mkv", ALL);
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "h264_dts_51.mkv");
    assert!(
        parse_json(&json).expect("valid JSON") == reference("h264_dts_51.mkv"),
        "h264_dts_51.mkv: differs from the reference's output"
    );
}

/// DTS in Matroska (`h264_dts.mkv`) is answered whole and equals ffprobe's output.
#[test]
fn dts_in_matroska_is_served_and_equal_to_the_reference() {
    let (json, result) = ours("h264_dts.mkv", ALL);
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "h264_dts.mkv");
    assert!(
        parse_json(&json).expect("valid JSON") == reference("h264_dts.mkv"),
        "h264_dts.mkv: differs from the reference's output"
    );
}

/// A core that announces an extension (`EXT_AUDIO`, header bit 83: DTS-ES or 96/24 for FFmpeg's decoder)
/// is left to ffprobe, even when every frame agrees.
#[test]
fn dts_core_with_an_extension_flag_is_left_to_ffprobe() {
    let mut bytes = std::fs::read(fixtures().join("h264_dts.mkv")).expect("fixture");
    let sync = [0x7f, 0xfe, 0x80, 0x01];
    let frames: Vec<usize> = bytes
        .windows(4)
        .enumerate()
        .filter(|(_, w)| *w == sync)
        .map(|(at, _)| at)
        .collect();
    assert!(frames.len() > 1, "fixture has DTS frames");
    for at in frames {
        bytes[at + 10] |= 0x10;
    }
    let result = sme_media::probe_reader(std::io::Cursor::new(&bytes)).expect("probes");
    assert!(!missing_fields(&result, ALL).is_empty(), "an extension must fall back");
}

/// When DTS sync headers disagree or are mutated/truncated, the stream falls back to ffprobe.
#[test]
fn dts_with_mutated_or_disagreeing_headers_is_left_to_ffprobe() {
    let (_, whole) = ours("h264_dts.mkv", ALL);
    assert_eq!(
        missing_fields(&whole, ALL),
        Vec::<&str>::new(),
        "h264_dts.mkv unchanged"
    );
    let mut bytes = std::fs::read(fixtures().join("h264_dts.mkv")).expect("fixture");
    // DTS core sync word is 0x7ffe8001; find the second sync word and mutate its bitrate code
    let sync = [0x7f, 0xfe, 0x80, 0x01];
    let second = bytes
        .windows(4)
        .enumerate()
        .filter(|(_, w)| *w == sync)
        .map(|(at, _)| at)
        .nth(1)
        .expect("second DTS frame");
    bytes[second + 8] ^= 0x1f; // mutate bitrate code / sample rate
    let path = std::env::temp_dir().join(format!("sme-gem10-{}-h264_dts.mkv", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "mutated DTS frame headers must fall back"
    );
}

/// TrueHD in Matroska (`h264_truehd.mkv`) is answered whole and equals ffprobe's output.
#[test]
fn truehd_in_matroska_is_served_and_equal_to_the_reference() {
    let (json, result) = ours("h264_truehd.mkv", ALL);
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "h264_truehd.mkv");
    assert!(
        parse_json(&json).expect("valid JSON") == reference("h264_truehd.mkv"),
        "h264_truehd.mkv: differs from the reference's output"
    );
}

/// When the first block of TrueHD lacks a major sync in the first N bytes (or has a corrupted major sync),
/// the stream falls back to ffprobe.
#[test]
fn truehd_without_major_sync_in_first_block_is_left_to_ffprobe() {
    let (_, whole) = ours("h264_truehd.mkv", ALL);
    assert_eq!(
        missing_fields(&whole, ALL),
        Vec::<&str>::new(),
        "h264_truehd.mkv unchanged"
    );
    let mut bytes = std::fs::read(fixtures().join("h264_truehd.mkv")).expect("fixture");
    // Find the TrueHD major sync word 0xf8726fba and mutate it
    let sync = [0xf8, 0x72, 0x6f, 0xba];
    let pos = bytes.windows(4).position(|w| w == sync).expect("major sync in fixture");
    bytes[pos] ^= 0xff;
    let path = std::env::temp_dir().join(format!("sme-gem11-{}-h264_truehd.mkv", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "block without major sync must fall back to ffprobe"
    );
}

/// MP3 in Matroska (`h264_mp3.mkv`) is answered whole and equals ffprobe's output.
#[test]
fn mp3_in_matroska_is_served_and_equal_to_the_reference() {
    let (json, result) = ours("h264_mp3.mkv", ALL);
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "h264_mp3.mkv");
    assert!(
        parse_json(&json).expect("valid JSON") == reference("h264_mp3.mkv"),
        "h264_mp3.mkv: differs from the reference's output"
    );
}

/// When an MP3 packet in Matroska has a corrupted or non-Layer-3 header, the stream falls back to ffprobe.
#[test]
fn mp3_in_matroska_with_mutated_header_is_left_to_ffprobe() {
    let (_, whole) = ours("h264_mp3.mkv", ALL);
    assert_eq!(
        missing_fields(&whole, ALL),
        Vec::<&str>::new(),
        "h264_mp3.mkv unchanged"
    );
    let mut bytes = std::fs::read(fixtures().join("h264_mp3.mkv")).expect("fixture");
    // Find the first MP3 frame sync word 0xff 0xfb and corrupt it
    let sync = [0xff, 0xfb];
    let pos = bytes.windows(2).position(|w| w == sync).expect("mp3 sync in fixture");
    bytes[pos] = 0x00;
    let path = std::env::temp_dir().join(format!("sme-gem12-{}-h264_mp3.mkv", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "mutated MP3 frame header must fall back to ffprobe"
    );
}

/// Vorbis in Matroska (`h264_vorbis.mkv`) is answered whole and equals ffprobe's output.
#[test]
fn vorbis_in_matroska_is_served_and_equal_to_the_reference() {
    let (json, result) = ours("h264_vorbis.mkv", ALL);
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "h264_vorbis.mkv");
    assert!(
        parse_json(&json).expect("valid JSON") == reference("h264_vorbis.mkv"),
        "h264_vorbis.mkv: differs from the reference's output"
    );
}

/// When Vorbis `CodecPrivate` in Matroska has a corrupted identification header, the stream falls back to ffprobe.
#[test]
fn vorbis_in_matroska_with_mutated_codec_private_is_left_to_ffprobe() {
    let (_, whole) = ours("h264_vorbis.mkv", ALL);
    assert_eq!(
        missing_fields(&whole, ALL),
        Vec::<&str>::new(),
        "h264_vorbis.mkv unchanged"
    );
    let mut bytes = std::fs::read(fixtures().join("h264_vorbis.mkv")).expect("fixture");
    // Find the Vorbis identification header prefix "\x01vorbis" and corrupt it
    let prefix = b"\x01vorbis";
    let pos = bytes
        .windows(prefix.len())
        .position(|w| w == prefix)
        .expect("vorbis prefix in fixture");
    bytes[pos] = 0x00;
    let path = std::env::temp_dir().join(format!("sme-gem13-{}-h264_vorbis.mkv", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "mutated Vorbis identification header must fall back to ffprobe"
    );
}

/// AV1 in Matroska (`av1_aac.mkv`) is answered whole and equals ffprobe's output.
#[test]
fn av1_in_matroska_is_served_and_equal_to_the_reference() {
    let (json, result) = ours("av1_aac.mkv", ALL);
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "av1_aac.mkv");
    assert!(
        parse_json(&json).expect("valid JSON") == reference("av1_aac.mkv"),
        "av1_aac.mkv: differs from the reference's output"
    );
}

/// When AV1 `CodecPrivate` (`av1C`) in Matroska is corrupted or truncated, the stream falls back to ffprobe.
#[test]
fn av1_in_matroska_with_mutated_av1c_is_left_to_ffprobe() {
    let (_, whole) = ours("av1_aac.mkv", ALL);
    assert_eq!(missing_fields(&whole, ALL), Vec::<&str>::new(), "av1_aac.mkv unchanged");
    let mut bytes = std::fs::read(fixtures().join("av1_aac.mkv")).expect("fixture");
    let target = [0x81, 0x00, 0x0c, 0x00];
    let pos = bytes
        .windows(target.len())
        .position(|w| w == target)
        .expect("av1C in fixture");
    bytes[pos] = 0x00;
    let path = std::env::temp_dir().join(format!("sme-gem14-{}-av1_aac.mkv", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "mutated av1C in Matroska must fall back to ffprobe"
    );
}

/// HDR side data in MP4 (`hdr/hevc_master_display_clli.mp4`) is answered whole and equals ffprobe's output.
#[test]
fn hdr_side_data_in_mp4_is_served_and_equal_to_the_reference() {
    let name = "hdr/hevc_master_display_clli.mp4";
    let path = fixtures().join(name);
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    assert_eq!(
        missing_fields(&result, ALL),
        Vec::<&str>::new(),
        "hdr/hevc_master_display_clli.mp4"
    );
    let size = std::fs::metadata(&path).expect("size").len();
    let filename = Path::new(name).file_name().and_then(|f| f.to_str()).unwrap_or(name);
    let json = write_json(&result, ALL, InputFile { filename, size });
    assert!(
        parse_json(&json).expect("valid JSON") == reference("hevc_master_display_clli.mp4"),
        "hdr/hevc_master_display_clli.mp4: differs from the reference's output"
    );
}

/// When an HDR metadata box in MP4 is corrupted, the stream falls back to ffprobe.
#[test]
fn hdr_side_data_with_mutated_mdcv_is_left_to_ffprobe() {
    let name = "hdr/hevc_master_display_clli.mp4";
    let path = fixtures().join(name);
    let whole = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    assert_eq!(
        missing_fields(&whole, ALL),
        Vec::<&str>::new(),
        "hdr/hevc_master_display_clli.mp4 unchanged"
    );
    let mut bytes = std::fs::read(&path).expect("fixture");
    let target = b"mdcv";
    let pos = bytes
        .windows(target.len())
        .position(|w| w == target)
        .expect("mdcv in fixture");
    // Change size of the mdcv box from 32 to 31 bytes (truncated payload)
    bytes[pos - 1] = 31;
    let path = std::env::temp_dir().join(format!("sme-gem15-{}-hdr.mp4", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "mutated mdcv in MP4 must fall back to ffprobe"
    );
}

/// Dolby Vision configuration side data in MP4 (`dovi/hevc_dovi.mp4`) is answered whole and equals ffprobe's output.
#[test]
fn dovi_side_data_in_mp4_is_served_and_equal_to_the_reference() {
    let name = "dovi/hevc_dovi.mp4";
    let path = fixtures().join(name);
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "dovi/hevc_dovi.mp4");
    let size = std::fs::metadata(&path).expect("size").len();
    let filename = Path::new(name).file_name().and_then(|f| f.to_str()).unwrap_or(name);
    let json = write_json(&result, ALL, InputFile { filename, size });
    assert_eq!(
        parse_json(&json).expect("valid JSON"),
        reference("hevc_dovi.mp4"),
        "dovi/hevc_dovi.mp4: differs from the reference's output"
    );
}

/// When a Dolby Vision metadata box in MP4 is corrupted, the stream falls back to ffprobe.
#[test]
fn dovi_side_data_with_mutated_dvcc_is_left_to_ffprobe() {
    let name = "dovi/hevc_dovi.mp4";
    let path = fixtures().join(name);
    let whole = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    assert_eq!(
        missing_fields(&whole, ALL),
        Vec::<&str>::new(),
        "dovi/hevc_dovi.mp4 unchanged"
    );
    let mut bytes = std::fs::read(&path).expect("fixture");
    let target = b"dvcC";
    let pos = bytes
        .windows(target.len())
        .position(|w| w == target)
        .expect("dvcC in fixture");
    // Change size of the dvcC box from 32 to 10 bytes (payload smaller than 4 bytes, fails parse_dovi_config)
    bytes[pos - 1] = 10;
    let path = std::env::temp_dir().join(format!("sme-gem16-{}-dovi.mp4", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "mutated dvcC in MP4 must fall back to ffprobe"
    );
}

/// PCM in MOV with `chan` layouts (`chan/stereo.mov`, `chan/surround51.mov`) is answered whole and equals ffprobe.
#[test]
fn pcm_in_mov_with_chan_is_served_and_equal_to_the_reference() {
    for (name, golden) in [
        ("chan/stereo.mov", "stereo.mov"),
        ("chan/surround51.mov", "surround51.mov"),
    ] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let size = std::fs::metadata(&path).expect("size").len();
        let filename = Path::new(name).file_name().and_then(|f| f.to_str()).unwrap_or(name);
        let json = write_json(&result, ALL, InputFile { filename, size });
        assert_eq!(
            parse_json(&json).expect("valid JSON"),
            reference(golden),
            "{name}: differs from the reference's output"
        );
    }
}

/// When a `chan` box in MOV is corrupted, the stream falls back to ffprobe.
#[test]
fn pcm_in_mov_with_mutated_chan_is_left_to_ffprobe() {
    let name = "chan/stereo.mov";
    let path = fixtures().join(name);
    let mut bytes = std::fs::read(&path).expect("fixture");
    let target = b"chan";
    let pos = bytes
        .windows(target.len())
        .position(|w| w == target)
        .expect("chan in fixture");
    // Mutate the layout tag to an unsupported value (0x99990002)
    bytes[pos + 8..pos + 12].copy_from_slice(&(0x99990002u32).to_be_bytes());
    let path = std::env::temp_dir().join(format!("sme-gem17-{}-chan.mov", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "mutated chan in MOV must fall back to ffprobe"
    );
}

/// An audio track with an unknown sample entry fourcc is left to ffprobe.
#[test]
fn pcm_in_mov_with_unknown_sample_entry_is_left_to_ffprobe() {
    let name = "chan/stereo.mov";
    let path = fixtures().join(name);
    let mut bytes = std::fs::read(&path).expect("fixture");
    let target = b"sowt";
    let pos = bytes
        .windows(target.len())
        .position(|w| w == target)
        .expect("sowt in fixture");
    bytes[pos..pos + 4].copy_from_slice(b"xxxx");
    let path = std::env::temp_dir().join(format!("sme-gem17-{}-unknown.mov", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "unknown audio sample entry in MOV must fall back to ffprobe"
    );
}

/// the FLAC and ALAC fixtures (made by the reference `ffmpeg`) are answered whole and equal its `ffprobe`.
const T78_FIXTURES: [&str; 8] = [
    "t78_h264_flac.mp4",
    "t78_h264_alac.mp4",
    "t78_flac_mono_44k16.mp4",
    "t78_flac_st_48k24.mp4",
    "t78_flac_51_48k16.mp4",
    "t78_alac_st_44k16.m4a",
    "t78_alac_51_48k24.mp4",
    "t78_alac_71_48k16.m4a",
];

#[test]
fn flac_and_alac_in_mp4_are_served_and_equal_to_the_reference() {
    for name in T78_FIXTURES {
        let path = fixtures().join("mp4").join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let size = std::fs::metadata(&path).expect("size").len();
        let json = write_json(&result, ALL, InputFile { filename: name, size });
        assert_eq!(
            parse_json(&json).expect("valid JSON"),
            reference(name),
            "{name}: differs from the reference's output"
        );
    }
}

/// The probe of `bytes` as one MP4 file leaves fields to ffprobe.
fn falls_back(bytes: &[u8]) -> bool {
    match sme_media::probe_reader(std::io::Cursor::new(bytes)) {
        Ok(result) => !missing_fields(&result, ALL).is_empty(),
        Err(_) => true,
    }
}

/// `bytes` of the fixture with `patch` applied at `offset` from the first `tag` after the sample description.
fn patched(name: &str, tag: &[u8; 4], skip_entry: bool, offset: usize, patch: &[u8]) -> Vec<u8> {
    let mut bytes = std::fs::read(fixtures().join("mp4").join(name)).expect("fixture");
    let stsd = bytes.windows(4).position(|w| w == b"stsd").expect("stsd");
    let from = if skip_entry { stsd + 4 + 16 + 4 } else { stsd };
    let at = from + bytes[from..].windows(4).position(|w| w == tag).expect("box");
    bytes[at + offset..at + offset + patch.len()].copy_from_slice(patch);
    bytes
}

#[test]
fn flac_with_a_mutated_dfla_is_left_to_ffprobe() {
    let name = "t78_flac_st_48k24.mp4";
    assert!(
        !falls_back(&patched(name, b"dfLa", false, 8, &[0x00])),
        "unmutated copy is served"
    );
    assert!(falls_back(&patched(name, b"dfLa", false, 4, &[0x01])), "version 1");
    assert!(
        falls_back(&patched(name, b"dfLa", false, 8, &[0x01])),
        "first block is not STREAMINFO"
    );
    assert!(
        falls_back(&patched(name, b"dfLa", false, 9, &[0x00, 0x00, 0x23])),
        "STREAMINFO of 35 bytes"
    );
    // The STREAMINFO says 44.1 kHz where the sample entry says 48 kHz.
    assert!(
        falls_back(&patched(name, b"dfLa", false, 22, &[0x0A, 0xC4, 0x40])),
        "rate disagrees"
    );
    // The STREAMINFO says 3 channels (bits 1 to 3 of its byte 12) where the entry says 2.
    assert!(
        falls_back(&patched(name, b"dfLa", false, 24, &[0x44])),
        "channels disagree"
    );
}

#[test]
fn alac_with_a_mutated_cookie_is_left_to_ffprobe() {
    let name = "t78_alac_st_44k16.m4a";
    assert!(
        !falls_back(&patched(name, b"alac", true, 4, &[0x00])),
        "unmutated copy is served"
    );
    assert!(
        falls_back(&patched(name, b"alac", true, 7, &[0x01])),
        "version and flags of the box"
    );
    assert!(
        falls_back(&patched(name, b"alac", true, 8, &[0, 0, 0, 0])),
        "frame length 0"
    );
    assert!(falls_back(&patched(name, b"alac", true, 13, &[20])), "sample depth 20");
    assert!(falls_back(&patched(name, b"alac", true, 13, &[12])), "sample depth 12");
    assert!(
        falls_back(&patched(name, b"alac", true, 17, &[0])),
        "zero channels in the cookie"
    );
    assert!(
        falls_back(&patched(name, b"alac", true, 17, &[3])),
        "channels disagree with the entry"
    );
    assert!(
        falls_back(&patched(name, b"alac", true, 17, &[9])),
        "more channels than the layout table"
    );
    assert!(
        falls_back(&patched(name, b"alac", true, 28, &48000u32.to_be_bytes())),
        "rate disagrees"
    );
}

#[test]
fn flac_and_alac_are_cut_short_without_a_panic() {
    for name in T78_FIXTURES {
        let bytes = std::fs::read(fixtures().join("mp4").join(name)).expect("fixture");
        for keep in [bytes.len() / 4, bytes.len() / 2, bytes.len() - 7] {
            let cut = bytes.get(..keep).expect("shorter than the file");
            let _ = falls_back(cut);
        }
    }
}

///, changed by the HLS remux still refuses ALAC (FLAC is served since; `audio_copy.rs`).
#[test]
fn remux_still_refuses_alac_in_mp4() {
    let name = "t78_h264_alac.mp4";
    let input_path = fixtures().join("mp4").join(name);
    let input_str = input_path.to_str().expect("UTF-8");
    let command_line = format!(
        "-nostdin -i {input_str} -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts \
         -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 \
         -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 -hls_segment_filename seg%d.mp4 \
         -hls_playlist_type vod -hls_list_size 0 -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8"
    );
    let strings: Vec<String> = command_line.split_whitespace().map(str::to_owned).collect();
    let command = sme_cli::args::parse(sme_cli::args::Program::Ffmpeg, &strings).expect("parses");
    let plan = sme_cli::remux_mode::plan(&command).expect("plan");
    match sme_cli::remux_mode::run(&plan) {
        sme_cli::remux_mode::RemuxOutcome::NotRun(reason) => {
            assert!(reason.starts_with("an audio codec other than"), "{name}: {reason}");
        }
        other => panic!("{name}: expected NotRun, got {other:?}"),
    }
}

/// MP4 cover art as a stream (JPEG and PNG).
#[test]
fn mp4_cover_art_streams_are_served_and_equal_to_the_reference() {
    for (name, golden) in [
        ("h264_aac_covr_jpeg.mp4", "h264_aac_covr_jpeg.mp4"),
        ("h264_aac_covr_png.mp4", "h264_aac_covr_png.mp4"),
        // The JPEG format follows the luma-to-chroma sampling ratio.
        ("h264_aac_covr_jpeg422.mp4", "h264_aac_covr_jpeg422.mp4"),
        ("h264_aac_covr_jpeg444.mp4", "h264_aac_covr_jpeg444.mp4"),
    ] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let size = std::fs::metadata(&path).expect("size").len();
        let filename = Path::new(name).file_name().and_then(|f| f.to_str()).unwrap_or(name);
        let json = write_json(&result, ALL, InputFile { filename, size });
        assert_eq!(
            parse_json(&json).expect("valid JSON"),
            reference(golden),
            "{name}: differs from the reference's output"
        );
    }
}

/// Corrupted cover art payload is left to ffprobe.
#[test]
fn mp4_cover_art_corrupted_is_left_to_ffprobe() {
    let name = "h264_aac_covr_jpeg.mp4";
    let path = fixtures().join(name);
    let mut bytes = std::fs::read(&path).expect("fixture");
    let target = b"covr";
    let pos = bytes
        .windows(target.len())
        .position(|w| w == target)
        .expect("covr in fixture");
    let data_pos = bytes[pos..].windows(4).position(|w| w == b"data").expect("data") + pos;
    bytes[data_pos + 12..data_pos + 16].fill(0);
    let path = std::env::temp_dir().join(format!("sme-gem21-{}-corrupt.mp4", std::process::id()));
    std::fs::write(&path, &bytes).expect("write");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("open")).expect("probes");
    std::fs::remove_file(&path).expect("remove");
    assert!(
        !missing_fields(&result, ALL).is_empty(),
        "corrupted cover art in MP4 must fall back to ffprobe"
    );
}

/// Fragmented MP4 fixtures served and equal to ffprobe goldens.
#[test]
fn fragmented_mp4_fixtures_served_equal_to_goldens() {
    for name in [
        "frag_duration.mp4",
        "frag_keyframe_empty_moov.mp4",
        "frag_separate_moof.mp4",
    ] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let size = std::fs::metadata(&path).expect("size").len();
        let filename = Path::new(name).file_name().and_then(|f| f.to_str()).unwrap_or(name);
        let json = write_json(&result, ALL, InputFile { filename, size });
        assert_eq!(
            parse_json(&json).expect("valid JSON"),
            reference(name),
            "{name}: differs from the reference's output"
        );
    }
}

/// Fragmented MP4 files with non-constant rates fall back to ffprobe.
#[test]
fn fragmented_mp4_irregular_rates_fall_back() {
    for (name, expected_missing) in [
        ("frag_every_frame.mp4", "streams.r_frame_rate"),
        ("h264_aac_fmp4.mp4", "streams.r_frame_rate"),
    ] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        let missing = missing_fields(&result, ALL);
        assert!(
            missing.contains(&expected_missing),
            "{name}: expected missing {expected_missing}, got {missing:?}"
        );
    }
}

/// Probes `hdr/<name>` and writes the JSON with the file name alone, as the goldens were made (in the fixture's folder).
fn hdr_ours(name: &str) -> (String, sme_media::ProbeResult) {
    let path = fixtures().join("hdr").join(name);
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    let size = std::fs::metadata(&path).expect("size").len();
    let json = write_json(&result, ALL, InputFile { filename: name, size });
    (json, result)
}

/// Matroska colour fields, mastering display and content light side data, with the container's values winning over
/// the bitstream's, the container's chroma siting, full-range pixel formats and HEVC; every file equals the reference's output
/// (`corpus/golden/fixtures-ffprobe/`, made by the reference build from files the reference build wrote).
#[test]
fn matroska_colour_and_hdr_are_served_and_equal_to_the_reference() {
    for name in [
        "hevc10_hdr10_mastering.mkv",
        "colour_h264_hdr10.mkv",
        "colour_hevc10_hdr10.mkv",
        "colour_hevc10_cll_only.mkv",
        "colour_hevc10_mastering_only.mkv",
        "colour_hevc10_odd_floats.mkv",
        "colour_hevc10_no_primaries.mkv",
        "colour_h264_container_differs.mkv",
        "colour_hevc10_container_differs.mkv",
        "colour_h264_siting.mkv",
        "colour_hevc_siting.mkv",
        "colour_h264_full_range.mkv",
        "colour_hevc_full_range.mkv",
        "colour_hevc_pyramid_aac.mkv",
    ] {
        let (json, result) = hdr_ours(name);
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        assert!(
            parse_json(&json).expect("valid JSON") == reference(name),
            "{name}: differs from the reference's output"
        );
    }
}

/// a colour number ffprobe cannot name, and 4:4:4 with RGB matrix coefficients (which the decoder turns into planar
/// RGB), are left to ffprobe.
#[test]
fn matroska_colour_shapes_that_were_not_measured_are_left_to_ffprobe() {
    for name in ["colour_h264_matrix_unnamed.mkv", "colour_h264_444_rgb.mkv"] {
        let (_, result) = hdr_ours(name);
        assert!(!missing_fields(&result, ALL).is_empty(), "{name} must fall back");
    }
}

/// full-range 8-bit video in MP4/MOV is `yuvj420p`/`yuvj422p`/`yuvj444p` as ffprobe prints it: from the VUI, from
/// `colr`, or with the two disagreeing either way (the container's range wins the printed `color_range`, the VUI's decides
/// the pixel format when it has a video signal type); 10-bit stays `yuv420p10le`. Every file equals the reference's output.
#[test]
fn mp4_full_range_pixel_formats_are_served_and_equal_to_the_reference() {
    for name in [
        "range_h264_vui_full.mp4",
        "range_h264_colr_full.mp4",
        "range_h264_colr_full_vui_limited.mp4",
        "range_h264_colr_limited_vui_full.mp4",
        "range_h264_422_full.mp4",
        "range_h264_444_full.mp4",
        "range_h264_10bit_full.mp4",
        "range_h264_full.mov",
        "range_hevc_full.mp4",
        "range_hevc_colr_limited_vui_full.mp4",
    ] {
        let path = fixtures().join("mp4").join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let size = std::fs::metadata(&path).expect("size").len();
        let json = write_json(&result, ALL, InputFile { filename: name, size });
        assert!(
            parse_json(&json).expect("valid JSON") == reference(name),
            "{name}: differs from the reference's output"
        );
    }
}

/// 4:4:4 H.264 with RGB matrix coefficients in `colr` is `gbrp` for the decoder: left to ffprobe.
#[test]
fn mp4_444_with_rgb_matrix_is_left_to_ffprobe() {
    let path = fixtures().join("mp4/range_h264_444_colr_rgb.mp4");
    let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
    assert!(!missing_fields(&result, ALL).is_empty());
}

/// An `hvc1` file without in-band parameter sets whose `hvcC` arrays are typed against their NAL units (the VPS array
/// as SPS, the SPS array as VPS, both swapped) is read as ffprobe reads it (the NAL unit's header decides) and equals its output.
#[test]
fn hevc_hvcc_with_mistyped_arrays_is_served_and_equal_to_the_reference() {
    for name in [
        "hevc_hvc1_hvcc_vps_typed_sps.mp4",
        "hevc_hvc1_hvcc_sps_typed_vps.mp4",
        "hevc_hvc1_hvcc_swapped.mp4",
    ] {
        let path = fixtures().join("mp4").join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("probes");
        assert_eq!(missing_fields(&result, ALL), Vec::<&str>::new(), "{name}");
        let size = std::fs::metadata(&path).expect("size").len();
        let json = write_json(&result, ALL, InputFile { filename: name, size });
        assert!(
            parse_json(&json).expect("valid JSON") == reference(name),
            "{name}: differs from the reference's output"
        );
    }
}
