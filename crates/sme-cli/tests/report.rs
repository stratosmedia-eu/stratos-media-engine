// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! `SME_REPORT` (CLI-06): one JSON line per run, served, fallback or failed, no paths or arguments in clear
//! text, and no effect on what `sme` does when the report is unset or cannot be written.

#![cfg(unix)]

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("report-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures")
}

/// A fake FFmpeg that prints to both streams.
fn fake(dir: &Path) -> PathBuf {
    let path = dir.join("fake-tool");
    support::write_executable(&path, "#!/bin/sh\necho out-from-fake\necho err-from-fake >&2\n", 0o755);
    path
}

fn run(args: &[&str], envs: &[(&str, &Path)], clear: &[&str], dir: &Path) -> Output {
    let mut command = Command::new(SME);
    command.args(args).current_dir(dir).stdin(Stdio::null());
    for name in clear {
        command.env_remove(name);
    }
    for (name, value) in envs {
        command.env(name, value);
    }
    command.output_locked().expect("run sme")
}

fn lines(report: &Path) -> Vec<String> {
    std::fs::read_to_string(report)
        .unwrap_or_default()
        .lines()
        .map(str::to_owned)
        .collect()
}

fn jellyfin(input: &str) -> Vec<String> {
    format!(
        "-nostdin -i {input} -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy \
         -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
         -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 \
         -hls_segment_filename seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 \
         -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

#[test]
fn unset_writes_nothing_and_the_fallback_output_is_unchanged() {
    let dir = temp("unset");
    let tool = fake(&dir);
    let out = run(
        &["-i", "secret-name.mkv", "-f", "null", "-"],
        &[("SME_FFMPEG_PATH", &tool)],
        &["SME_REPORT"],
        &dir,
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "out-from-fake\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "err-from-fake\n");
    let files: Vec<_> = std::fs::read_dir(&dir)
        .expect("list")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(files, vec![std::ffi::OsString::from("fake-tool")], "no report file");
}

#[test]
fn a_fallback_run_writes_one_fallback_line_without_the_arguments() {
    let dir = temp("fallback");
    let tool = fake(&dir);
    let report = dir.join("report.jsonl");
    let out = run(
        &["-i", "secret-name.mkv", "-f", "null", "-"],
        &[("SME_FFMPEG_PATH", &tool), ("SME_REPORT", &report)],
        &[],
        &dir,
    );
    // FFmpeg's streams are untouched.
    assert_eq!(String::from_utf8_lossy(&out.stdout), "out-from-fake\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "err-from-fake\n");
    let written = lines(&report);
    assert_eq!(written.len(), 1, "{written:?}");
    let line = &written[0];
    assert!(
        line.contains("\"mode\":\"fallback\",\"family\":null,\"reason\":\""),
        "{line}"
    );
    assert!(line.contains(&format!("\"version\":\"{}\"", sme_core::VERSION)));
    assert!(!line.contains("secret") && !line.contains("mkv"), "{line}");
    assert!(line.contains("\"args_hash\":\""), "{line}");
}

#[test]
fn a_parse_fallback_names_the_option_it_stopped_at_and_no_value() {
    let dir = temp("parse");
    let tool = fake(&dir);
    let report = dir.join("report.jsonl");
    run(
        &[
            "-i",
            "secret-name.mkv",
            "-bogus_option",
            "secret-value",
            "-f",
            "null",
            "-",
        ],
        &[("SME_FFMPEG_PATH", &tool), ("SME_REPORT", &report)],
        &[],
        &dir,
    );
    let written = lines(&report);
    assert_eq!(written.len(), 1, "{written:?}");
    assert!(
        written[0].contains("\"reason\":\"parse: unknown option -bogus_option\""),
        "{}",
        written[0]
    );
    assert!(!written[0].contains("secret"), "{}", written[0]);
}

#[test]
fn the_version_query_is_served_without_a_family() {
    let dir = temp("version");
    let report = dir.join("report.jsonl");
    let out = run(&["-version"], &[("SME_REPORT", &report)], &["SME_FFMPEG_PATH"], &dir);
    assert_eq!(out.status.code(), Some(0));
    let written = lines(&report);
    assert_eq!(written.len(), 1);
    assert!(
        written[0].contains("\"mode\":\"served\",\"family\":null,\"reason\":null"),
        "{}",
        written[0]
    );
}

#[test]
fn a_command_in_the_hls_family_is_served_or_handed_over_and_says_so() {
    let dir = temp("hls");
    let report = dir.join("report.jsonl");
    let input = fixtures().join("h264_aac.mp4");
    let args = jellyfin(input.to_str().expect("UTF-8"));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run(&args, &[("SME_REPORT", &report)], &["SME_FFMPEG_PATH"], &dir);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let written = lines(&report);
    assert_eq!(written.len(), 1);
    assert!(
        written[0].contains("\"mode\":\"served\",\"family\":\"hls-direct\",\"reason\":null"),
        "{}",
        written[0]
    );
    assert!(!written[0].contains("h264_aac"), "{}", written[0]);

    // A Matroska file with DTS audio in the same command shape is the family's command but not one the engine runs: handed over.
    let tool = fake(&dir);
    let mkv = fixtures().join("h264_dts.mkv");
    let args = jellyfin(mkv.to_str().expect("UTF-8"));
    let args: Vec<&str> = args.iter().map(String::as_str).collect();
    run(&args, &[("SME_REPORT", &report), ("SME_FFMPEG_PATH", &tool)], &[], &dir);
    let written = lines(&report);
    assert_eq!(written.len(), 2);
    assert!(
        written[1].contains("\"mode\":\"fallback\",\"family\":\"hls-direct\",\"reason\":\"not run: "),
        "{}",
        written[1]
    );
}

#[test]
fn a_probe_is_served_only_when_its_answer_matches_ffprobe_in_every_field() {
    // the progressive H.264/AAC MP4 is answered in full (byte for byte, `probe_parity.rs`); a Matroska file still
    // lacks fields (start times of its streams, the probe score), so with no fallback configured `sme` exits 125 and the
    // report says why.
    let dir = temp("probe-held");
    let report = dir.join("report.jsonl");
    let args = |input: &Path| {
        vec![
            "probe".to_owned(),
            "-print_format".to_owned(),
            "json".to_owned(),
            "-show_streams".to_owned(),
            "-i".to_owned(),
            input.to_str().expect("UTF-8").to_owned(),
        ]
    };
    let run_probe = |input: &Path| {
        let owned = args(input);
        let refs: Vec<&str> = owned.iter().map(String::as_str).collect();
        run(&refs, &[("SME_REPORT", &report)], &["SME_FFPROBE_PATH"], &dir)
    };
    assert_eq!(run_probe(&fixtures().join("h264_aac.mp4")).status.code(), Some(0));
    assert_eq!(run_probe(&fixtures().join("vp9_opus.webm")).status.code(), Some(125));
    let written = lines(&report);
    assert_eq!(written.len(), 2);
    assert!(
        written[0].contains("\"mode\":\"served\",\"family\":\"probe\""),
        "{}",
        written[0]
    );
    assert!(
        written[1].contains("\"mode\":\"fallback\",\"family\":\"probe\"") && written[1].contains("ffprobe_fields"),
        "{}",
        written[1]
    );
}

#[test]
fn a_probe_that_sme_cannot_answer_yet_is_a_fallback_in_the_probe_family() {
    let dir = temp("probe");
    let tool = fake(&dir);
    let report = dir.join("report.jsonl");
    // A VP9 stream has no SPS reader, so this probe goes to the fallback.
    let input = fixtures().join("vp9_opus.webm");
    run(
        &[
            "probe",
            "-print_format",
            "json",
            "-show_streams",
            "-i",
            input.to_str().expect("UTF-8"),
        ],
        &[("SME_FFPROBE_PATH", &tool), ("SME_REPORT", &report)],
        &[],
        &dir,
    );
    let written = lines(&report);
    assert_eq!(written.len(), 1);
    assert!(
        written[0].contains("\"mode\":\"fallback\",\"family\":\"probe\",\"reason\":\"not probed yet: "),
        "{}",
        written[0]
    );
    assert!(!written[0].contains("h264_aac"), "{}", written[0]);
}

#[test]
fn an_unwritable_report_changes_nothing_and_stays_silent() {
    let dir = temp("unwritable");
    let tool = fake(&dir);
    let missing = dir.join("no-such-folder/report.jsonl");
    let out = run(
        &["-f", "null", "-"],
        &[("SME_FFMPEG_PATH", &tool), ("SME_REPORT", &missing)],
        &[],
        &dir,
    );
    assert_eq!(String::from_utf8_lossy(&out.stdout), "out-from-fake\n");
    assert_eq!(String::from_utf8_lossy(&out.stderr), "err-from-fake\n");
    assert_eq!(out.status.code(), Some(0));
}

#[test]
fn concurrent_runs_append_whole_lines() {
    let dir = temp("concurrent");
    let report = dir.join("report.jsonl");
    let handles: Vec<_> = (0..16)
        .map(|i| {
            let (dir, report) = (dir.clone(), report.clone());
            std::thread::spawn(move || {
                for _ in 0..4 {
                    let arg = format!("arg-{i}");
                    run(
                        &["-version", &arg],
                        &[("SME_REPORT", &report)],
                        &["SME_FFMPEG_PATH"],
                        &dir,
                    );
                }
            })
        })
        .collect();
    for handle in handles {
        handle.join().expect("thread");
    }
    let written = lines(&report);
    assert_eq!(written.len(), 64);
    assert!(
        written
            .iter()
            .all(|l| l.starts_with("{\"time\":\"") && l.ends_with("\"}")),
        "{written:?}"
    );
}

/// Jellyfin's direct-stream line with a log level outside the allow-list falls back with the option's name, not
/// its value or a path.
#[test]
fn an_unsupported_value_fallback_names_the_option_and_no_value_or_path() {
    let dir = temp("value");
    let tool = fake(&dir);
    let report = dir.join("report.jsonl");
    let line = "-v secret-level -nostdin -i /secret/dir/name.mkv -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 \
        -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls \
        -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 \
        -hls_segment_filename seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 /secret/out/index.m3u8";
    let args: Vec<&str> = line.split_whitespace().collect();
    run(&args, &[("SME_FFMPEG_PATH", &tool), ("SME_REPORT", &report)], &[], &dir);
    let written = lines(&report);
    assert_eq!(written.len(), 1, "{written:?}");
    assert!(
        written[0].contains("\"reason\":\"unsupported_value: -v\""),
        "{}",
        written[0]
    );
    assert!(
        !written[0].contains("secret") && !written[0].contains("mkv"),
        "{}",
        written[0]
    );
}

fn cli_fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn assert_failed_report(report: &Path, family: &str, reason: &str, forbidden: &[&str]) {
    let written = lines(report);
    assert_eq!(written.len(), 1, "{written:?}");
    let expected = format!("\"mode\":\"failed\",\"family\":\"{family}\",\"reason\":\"{reason}\"");
    assert!(written[0].contains(&expected), "expected {expected} in {}", written[0]);
    assert!(!written[0].contains("\"mode\":\"served\""), "{}", written[0]);
    for needle in forbidden {
        assert!(
            !needle.is_empty() && !written[0].contains(needle),
            "leaked {needle} in {}",
            written[0]
        );
    }
}

fn run_subtitle_write_error(name: &str, out_name: &str, family: &str, build_args: impl FnOnce(&str) -> Vec<String>) {
    let dir = temp(name);
    let report = dir.join("report.jsonl");
    let bad_out = dir.join(out_name);
    std::fs::create_dir_all(&bad_out).expect("directory blocking file write");
    let args = build_args(bad_out.to_str().expect("UTF-8"));
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run(&refs, &[("SME_REPORT", &report)], &["SME_FFMPEG_PATH"], &dir);
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    let dir_text = dir.to_string_lossy();
    assert_failed_report(&report, family, "write_failed", &[out_name, dir_text.as_ref()]);
}

#[test]
fn a_probe_write_error_writes_failed_and_never_served() {
    let dir = temp("probe-failed");
    let report = dir.join("report.jsonl");
    let input = fixtures().join("h264_aac.mp4");
    let (reader, writer) = std::os::unix::net::UnixStream::pair().expect("socket pair");
    drop(reader);
    let mut command = Command::new(SME);
    command
        .args([
            "probe",
            "-print_format",
            "json",
            "-show_streams",
            "-i",
            input.to_str().expect("UTF-8"),
        ])
        .current_dir(&dir)
        .stdin(Stdio::null())
        .stdout(Stdio::from(std::os::fd::OwnedFd::from(writer)))
        .stderr(Stdio::piped())
        .env("SME_REPORT", &report)
        .env_remove("SME_FFPROBE_PATH");
    let out = command.spawn_locked().expect("spawn").wait_with_output().expect("wait");
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    let dir_text = dir.to_string_lossy();
    assert_failed_report(&report, "probe", "stdout_write", &["h264_aac", dir_text.as_ref()]);
}

#[test]
fn a_broken_hls_remux_without_fallback_writes_failed() {
    let dir = temp("hls-failed");
    let report = dir.join("report.jsonl");
    let input = cli_fixtures().join("s31_late_break.mkv");
    let args: Vec<String> = jellyfin(input.to_str().expect("UTF-8"))
        .into_iter()
        .map(|arg| if arg == "6" { "2".to_owned() } else { arg })
        .collect();
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run(&refs, &[("SME_REPORT", &report)], &["SME_FFMPEG_PATH"], &dir);
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    let dir_text = dir.to_string_lossy();
    assert_failed_report(
        &report,
        "hls-direct",
        "malformed",
        &["s31_late_break", "index.m3u8", dir_text.as_ref()],
    );
}

#[test]
fn a_midrun_handover_keeps_its_fallback_line() {
    let dir = temp("hls-handover");
    let report = dir.join("report.jsonl");
    let tool = dir.join("fake-ffmpeg-handover");
    support::write_executable(
        &tool,
        "#!/bin/sh\n\
         while [ $# -gt 0 ]; do [ \"$1\" = -start_number ] && n=$2; shift; done\n\
         printf FFMPEG-INIT > init.mp4\n\
         printf 'half' > \"seg$n.mp4\"\n\
         printf '#EXTM3U\\n#EXT-X-VERSION:7\\n#EXT-X-TARGETDURATION:2\\n#EXT-X-MEDIA-SEQUENCE:%s\\n\
         #EXT-X-PLAYLIST-TYPE:VOD\\n#EXT-X-MAP:URI=\"init.mp4\"\\n#EXTINF:2.000000,\\nseg%s.mp4\\n\
         #EXT-X-ENDLIST\\n' \"$n\" \"$n\" > index.m3u8\n",
        0o755,
    );
    let input = cli_fixtures().join("s31_late_break.mkv");
    let mut args = vec!["-progress".to_owned(), "progress.txt".to_owned()];
    args.extend(
        jellyfin(input.to_str().expect("UTF-8"))
            .into_iter()
            .map(|arg| if arg == "6" { "2".to_owned() } else { arg }),
    );
    let refs: Vec<&str> = args.iter().map(String::as_str).collect();
    let out = run(&refs, &[("SME_FFMPEG_PATH", &tool), ("SME_REPORT", &report)], &[], &dir);
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let written = lines(&report);
    assert_eq!(written.len(), 1, "{written:?}");
    assert!(
        written[0].contains("\"mode\":\"fallback\",\"family\":\"hls-direct\",\"reason\":\"mid-run hand-over\""),
        "{}",
        written[0]
    );
}

#[test]
fn a_broken_progressive_remux_after_first_fragment_writes_failed() {
    let dir = temp("progressive-failed");
    let report = dir.join("report.jsonl");
    let input = cli_fixtures().join("s31_late_break.mkv");
    let input_str = input.to_str().expect("UTF-8");
    let args = [
        "-nostdin",
        "-i",
        input_str,
        "-map",
        "0:v:0",
        "-map",
        "0:a:0",
        "-map",
        "-0:s",
        "-codec:v:0",
        "copy",
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-threads",
        "0",
        "-codec:a:0",
        "copy",
        "-f",
        "mp4",
        "-movflags",
        "frag_keyframe+empty_moov+delay_moov",
        "-y",
        "secret-out.mp4",
    ];
    let out = run(&args, &[("SME_REPORT", &report)], &["SME_FFMPEG_PATH"], &dir);
    assert_eq!(out.status.code(), Some(1), "{}", String::from_utf8_lossy(&out.stderr));
    let dir_text = dir.to_string_lossy();
    assert_failed_report(
        &report,
        "progressive-mp4",
        "malformed",
        &["s31_late_break", "secret-out", dir_text.as_ref()],
    );
}

#[test]
fn a_subtitle_to_srt_write_error_writes_failed() {
    let input = fixtures().join("to_srt/srt/basic.srt");
    let input_str = input.to_str().expect("UTF-8").to_owned();
    run_subtitle_write_error("subtitle-srt-failed", "secret-out.srt", "subtitle-srt", |out| {
        vec![
            "-y".to_owned(),
            "-i".to_owned(),
            input_str,
            "-c:s".to_owned(),
            "srt".to_owned(),
            out.to_owned(),
        ]
    });
}

#[test]
fn a_subtitle_extract_write_error_writes_failed() {
    let input = fixtures().join("extract_subs/four_tracks.mkv");
    let input_str = input.to_str().expect("UTF-8").to_owned();
    run_subtitle_write_error("subtitle-extract-failed", "secret-out.ass", "subtitle-extract", |out| {
        vec![
            "-y".to_owned(),
            "-i".to_owned(),
            input_str,
            "-map".to_owned(),
            "0:1".to_owned(),
            "-an".to_owned(),
            "-vn".to_owned(),
            "-c:s".to_owned(),
            "copy".to_owned(),
            "-flush_packets".to_owned(),
            "1".to_owned(),
            out.to_owned(),
        ]
    });
}

#[test]
fn a_subtitle_encode_write_error_writes_failed() {
    let input = fixtures().join("reencode_subs/mkv_srt.srt_basic.mkv");
    let input_str = input.to_str().expect("UTF-8").to_owned();
    run_subtitle_write_error("subtitle-encode-failed", "secret-out.vtt", "subtitle-encode", |out| {
        vec![
            "-y".to_owned(),
            "-i".to_owned(),
            input_str,
            "-map".to_owned(),
            "0:1".to_owned(),
            "-c:s".to_owned(),
            "webvtt".to_owned(),
            "-f".to_owned(),
            "webvtt".to_owned(),
            out.to_owned(),
        ]
    });
}
