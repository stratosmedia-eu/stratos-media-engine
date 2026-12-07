// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! LIVE-06 / E-26: URL user information (`user:secret@`) and query strings (`?token=secret`) must never appear in
//! `sme`'s stderr, logs, or `SME_REPORT` across all six command families (served and failing), while the fallback
//! still receives the command-line arguments unchanged.

#![cfg(unix)]

mod support;

use std::io::{BufRead, BufReader, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};
use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");
const SECRET: &str = "secret_token_pw123";

struct Server {
    port: u16,
}

fn serve(data: Vec<u8>) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let data = data.clone();
            std::thread::spawn(move || {
                let _ = answer(stream, &data);
            });
        }
    });
    Server { port }
}

fn answer(stream: TcpStream, data: &[u8]) -> std::io::Result<()> {
    let mut reader = BufReader::new(stream.try_clone()?);
    let mut range = None;
    loop {
        let mut line = String::new();
        reader.read_line(&mut line)?;
        let line = line.trim_end();
        if line.is_empty() {
            break;
        }
        if let Some(value) = line.to_ascii_lowercase().strip_prefix("range: bytes=") {
            let (a, b) = value.split_once('-').expect("range");
            range = Some((a.parse::<usize>().expect("first"), b.parse::<usize>().expect("last")));
        }
    }
    let mut out = stream;
    let total = data.len();
    let (first, last) = range.expect("Range header");
    let last = last.min(total - 1);
    let body = &data[first..=last];
    let head = format!(
        "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {first}-{last}/{total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
        body.len()
    );
    out.write_all(head.as_bytes())?;
    out.write_all(body)
}

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("no-secrets-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("temp dir");
    dir
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures")
}

fn cli_fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

fn fake_argv_printer(dir: &Path, name: &str) -> PathBuf {
    let path = dir.join(name);
    support::write_executable(
        &path,
        "#!/bin/sh\nfor a in \"$@\"; do printf '%s\\n' \"$a\"; done\n",
        0o755,
    );
    path
}

fn run(args: &[String], envs: &[(&str, &Path)], clear: &[&str], dir: &Path) -> Output {
    let mut command = Command::new(SME);
    command.args(args).current_dir(dir).stdin(Stdio::null());
    for key in clear {
        command.env_remove(key);
    }
    for (key, value) in envs {
        command.env(key, value);
    }
    command.output_locked().expect("run sme")
}

fn assert_no_secret_in_stderr_or_report(family: &str, out: &Output, report_path: &Path) {
    let stderr = String::from_utf8_lossy(&out.stderr);
    assert!(!stderr.contains(SECRET), "{family} stderr leaked secret: {stderr}");
    assert!(!stderr.contains("token="), "{family} stderr leaked query: {stderr}");
    assert!(!stderr.contains("user:"), "{family} stderr leaked userinfo: {stderr}");

    let report = std::fs::read_to_string(report_path).expect("SME_REPORT written");
    assert!(!report.contains(SECRET), "{family} report leaked secret: {report}");
    assert!(!report.contains("token="), "{family} report leaked query: {report}");
    assert!(!report.contains("user:"), "{family} report leaked userinfo: {report}");
}

fn s(items: &[&str]) -> Vec<String> {
    items.iter().map(|v| (*v).to_owned()).collect()
}

fn hls_args(input_flags: &[&str], hls_time: &str, out_m3u8: &str, seg_pattern: &str) -> Vec<String> {
    let mut args = vec!["-nostdin".to_owned()];
    args.extend(input_flags.iter().map(|v| (*v).to_owned()));
    args.extend(s(&[
        "-map_metadata",
        "-1",
        "-map_chapters",
        "-1",
        "-threads",
        "1",
        "-map",
        "0:v:0",
        "-map",
        "0:a:0",
        "-codec:v:0",
        "copy",
        "-codec:a:0",
        "copy",
        "-copyts",
        "-avoid_negative_ts",
        "disabled",
        "-max_muxing_queue_size",
        "2048",
        "-f",
        "hls",
        "-max_delay",
        "5000000",
        "-hls_time",
        hls_time,
        "-hls_segment_type",
        "fmp4",
        "-hls_fmp4_init_filename",
        "init.mp4",
        "-start_number",
        "0",
        "-hls_segment_filename",
        seg_pattern,
        "-hls_playlist_type",
        "vod",
        "-hls_list_size",
        "0",
        "-hls_segment_options",
        "movflags=+frag_discont+skip_sidx",
        "-y",
        out_m3u8,
    ]));
    args
}

fn progressive_args(input_flags: &[&str], out_mp4: &str) -> Vec<String> {
    let mut args = vec!["-nostdin".to_owned()];
    args.extend(input_flags.iter().map(|v| (*v).to_owned()));
    args.extend(s(&[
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
        out_mp4,
    ]));
    args
}

#[test]
fn served_runs_with_query_token_hide_secret_from_stderr_and_report() {
    let dir = temp("served");
    let clear = ["SME_FFMPEG_PATH", "SME_FFPROBE_PATH"];

    // 1. probe
    let mp4_server = serve(std::fs::read(fixtures().join("h264_aac.mp4")).expect("mp4"));
    let report = dir.join("probe.jsonl");
    let probe_url = format!("http://127.0.0.1:{}/x?token={SECRET}", mp4_server.port);
    let out = run(
        &s(&[
            "probe",
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
            "-show_chapters",
            "-protocol_whitelist",
            "http,tcp",
            "-i",
            &probe_url,
        ]),
        &[("SME_REPORT", &report)],
        &clear,
        &dir,
    );
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_no_secret_in_stderr_or_report("probe", &out, &report);

    // 2. hls-direct
    let report = dir.join("hls.jsonl");
    std::fs::create_dir_all(dir.join("hls_out")).expect("hls dir");
    let hls_url = format!("http://127.0.0.1:{}/x?token={SECRET}", mp4_server.port);
    let out = run(
        &hls_args(
            &["-protocol_whitelist", "http,tcp", "-i", &hls_url],
            "6",
            "hls_out/index.m3u8",
            "hls_out/seg%d.mp4",
        ),
        &[("SME_REPORT", &report)],
        &clear,
        &dir,
    );
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_no_secret_in_stderr_or_report("hls-direct", &out, &report);

    // 3. progressive-mp4
    let report = dir.join("prog.jsonl");
    let prog_url = format!("http://127.0.0.1:{}/x?token={SECRET}", mp4_server.port);
    let out = run(
        &progressive_args(&["-protocol_whitelist", "http,tcp", "-i", &prog_url], "prog.mp4"),
        &[("SME_REPORT", &report)],
        &clear,
        &dir,
    );
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_no_secret_in_stderr_or_report("progressive-mp4", &out, &report);

    // 4. subtitle-srt (local file: URL)
    let report = dir.join("subs_srt.jsonl");
    let srt_input = format!("file:{}", fixtures().join("to_srt/srt/basic.srt").display());
    let out = run(
        &s(&["-y", "-i", &srt_input, "-c:s", "srt", "file:served_sub.srt"]),
        &[("SME_REPORT", &report)],
        &clear,
        &dir,
    );
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_no_secret_in_stderr_or_report("subtitle-srt", &out, &report);

    // 5. subtitle-extract
    let extract_server = serve(std::fs::read(fixtures().join("extract_subs/four_tracks.mkv")).expect("mkv"));
    let report = dir.join("subs_extract.jsonl");
    let ext_url = format!("http://127.0.0.1:{}/x?token={SECRET}", extract_server.port);
    let out = run(
        &s(&[
            "-y",
            "-protocol_whitelist",
            "http,tcp",
            "-i",
            &ext_url,
            "-map",
            "0:1",
            "-an",
            "-vn",
            "-c:s",
            "copy",
            "-flush_packets",
            "1",
            "file:extracted.ass",
        ]),
        &[("SME_REPORT", &report)],
        &clear,
        &dir,
    );
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_no_secret_in_stderr_or_report("subtitle-extract", &out, &report);

    // 6. subtitle-encode
    let encode_server = serve(std::fs::read(fixtures().join("reencode_subs/mkv_srt.srt_basic.mkv")).expect("mkv"));
    let report = dir.join("subs_encode.jsonl");
    let enc_url = format!("http://127.0.0.1:{}/x?token={SECRET}", encode_server.port);
    let out = run(
        &s(&[
            "-y",
            "-protocol_whitelist",
            "http,tcp",
            "-i",
            &enc_url,
            "-map",
            "0:1",
            "-c:s",
            "webvtt",
            "-f",
            "webvtt",
            "file:encoded.vtt",
        ]),
        &[("SME_REPORT", &report)],
        &clear,
        &dir,
    );
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    assert_no_secret_in_stderr_or_report("subtitle-encode", &out, &report);
}

#[test]
fn failing_runs_and_credentialed_urls_hide_secret_from_stderr_and_report_and_fallback_gets_unchanged_args() {
    let dir = temp("failing");
    let clear = ["SME_FFMPEG_PATH", "SME_FFPROBE_PATH"];
    let cred_url = format!("http://user:{SECRET}@127.0.0.1:9/x?token={SECRET}");
    let out_query_dot = format!("http://user:{SECRET}@127.0.0.1:9/x?token=a.{SECRET}");

    let late_server = serve(std::fs::read(cli_fixtures().join("s31_late_break.mkv")).expect("s31 mkv"));
    let query_url = format!("http://127.0.0.1:{}/x?token={SECRET}", late_server.port);
    let mp4_server = serve(std::fs::read(fixtures().join("h264_aac.mp4")).expect("mp4"));
    let probe_query_url = format!("http://127.0.0.1:{}/x?token={SECRET}", mp4_server.port);
    let extract_server = serve(std::fs::read(fixtures().join("extract_subs/four_tracks.mkv")).expect("mkv"));
    let ext_query_url = format!("http://127.0.0.1:{}/x?token={SECRET}", extract_server.port);
    let encode_server = serve(std::fs::read(fixtures().join("reencode_subs/mkv_srt.srt_basic.mkv")).expect("mkv"));
    let enc_query_url = format!("http://127.0.0.1:{}/x?token={SECRET}", encode_server.port);

    // Block subtitle writes with directories whose names contain a query token to trigger SubtitleOutcome::Failed.
    let bad_srt = dir.join(format!("fail?token={SECRET}.srt"));
    let bad_ass = dir.join(format!("fail?token={SECRET}.ass"));
    let bad_vtt = dir.join(format!("fail?token={SECRET}"));
    for p in [&bad_srt, &bad_ass, &bad_vtt] {
        std::fs::create_dir_all(p).expect("blocking dir");
    }
    let bad_srt_url = format!("file:{}", bad_srt.display());
    let bad_ass_url = format!("file:{}", bad_ass.display());
    let bad_vtt_url = format!("file:{}", bad_vtt.display());
    let local_srt = fixtures().join("to_srt/srt/basic.srt");
    let local_srt = local_srt.to_str().expect("UTF-8");

    // (a) Probe post-start stdout_write failure
    let (reader, writer) = std::os::unix::net::UnixStream::pair().expect("socket pair");
    drop(reader);
    let probe_fail_report = dir.join("fail_probe.jsonl");
    let mut cmd = Command::new(SME);
    cmd.args([
        "probe",
        "-v",
        "error",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-protocol_whitelist",
        "http,tcp",
        "-i",
        &probe_query_url,
    ])
    .current_dir(&dir)
    .stdin(Stdio::null())
    .stdout(Stdio::from(std::os::fd::OwnedFd::from(writer)))
    .stderr(Stdio::piped())
    .env("SME_REPORT", &probe_fail_report)
    .env_remove("SME_FFPROBE_PATH");
    let probe_fail = cmd.spawn_locked().expect("spawn").wait_with_output().expect("wait");
    assert_eq!(probe_fail.status.code(), Some(1));
    assert_no_secret_in_stderr_or_report("probe-failed", &probe_fail, &probe_fail_report);

    // (b) Other 5 families post-start failures (exit 1, mode: failed)
    let post_start_cases: Vec<(&str, Vec<String>)> = vec![
        (
            "hls-direct-failed",
            hls_args(
                &["-protocol_whitelist", "http,tcp", "-i", &query_url],
                "2",
                "fail_hls.m3u8",
                "fail_seg%d.mp4",
            ),
        ),
        (
            "progressive-mp4-failed",
            progressive_args(&["-protocol_whitelist", "http,tcp", "-i", &query_url], "fail_prog.mp4"),
        ),
        (
            "subtitle-srt-failed",
            s(&["-y", "-i", local_srt, "-c:s", "srt", &bad_srt_url]),
        ),
        (
            "subtitle-extract-failed",
            s(&[
                "-y",
                "-protocol_whitelist",
                "http,tcp",
                "-i",
                &ext_query_url,
                "-map",
                "0:1",
                "-an",
                "-vn",
                "-c:s",
                "copy",
                "-flush_packets",
                "1",
                &bad_ass_url,
            ]),
        ),
        (
            "subtitle-encode-failed",
            s(&[
                "-y",
                "-protocol_whitelist",
                "http,tcp",
                "-i",
                &enc_query_url,
                "-map",
                "0:1",
                "-c:s",
                "webvtt",
                "-f",
                "webvtt",
                &bad_vtt_url,
            ]),
        ),
    ];
    for (name, args) in post_start_cases {
        let report = dir.join(format!("{name}.jsonl"));
        let out = run(&args, &[("SME_REPORT", &report)], &clear, &dir);
        assert_eq!(
            out.status.code(),
            Some(1),
            "{name}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        assert_no_secret_in_stderr_or_report(name, &out, &report);
    }

    // (c) Credentialed URL on each family + unsupported output with a dotted query token:
    // without fallback (exit 125) and with fallback (receives arguments unchanged).
    let fake_ffmpeg = fake_argv_printer(&dir, "fake-ffmpeg");
    let fake_ffprobe = fake_argv_printer(&dir, "fake-ffprobe");
    let cred_cases: Vec<(&str, &str, &Path, Vec<String>, usize)> = vec![
        (
            "probe-cred",
            "SME_FFPROBE_PATH",
            &fake_ffprobe,
            s(&[
                "probe",
                "-v",
                "error",
                "-print_format",
                "json",
                "-show_streams",
                "-protocol_whitelist",
                "http,tcp",
                "-i",
                &cred_url,
            ]),
            1, // "probe" subcommand is stripped before invoking ffprobe
        ),
        (
            "hls-direct-cred",
            "SME_FFMPEG_PATH",
            &fake_ffmpeg,
            hls_args(
                &["-protocol_whitelist", "http,tcp", "-i", &cred_url],
                "6",
                "cred_hls.m3u8",
                "cred_seg%d.mp4",
            ),
            0,
        ),
        (
            "hls-direct-cred-out",
            "SME_FFMPEG_PATH",
            &fake_ffmpeg,
            hls_args(
                &["-protocol_whitelist", "http,tcp", "-i", &cred_url],
                "6",
                &out_query_dot,
                "cred_seg%d.mp4",
            ),
            0,
        ),
        (
            "progressive-mp4-cred",
            "SME_FFMPEG_PATH",
            &fake_ffmpeg,
            progressive_args(&["-protocol_whitelist", "http,tcp", "-i", &cred_url], "cred_prog.mp4"),
            0,
        ),
        (
            "subtitle-srt-cred",
            "SME_FFMPEG_PATH",
            &fake_ffmpeg,
            s(&["-y", "-i", &cred_url, "-c:s", "srt", "cred_out.srt"]),
            0,
        ),
        (
            "subtitle-extract-cred",
            "SME_FFMPEG_PATH",
            &fake_ffmpeg,
            s(&[
                "-y",
                "-protocol_whitelist",
                "http,tcp",
                "-i",
                &cred_url,
                "-map",
                "0:1",
                "-an",
                "-vn",
                "-c:s",
                "copy",
                "-flush_packets",
                "1",
                "cred_out.ass",
            ]),
            0,
        ),
        (
            "subtitle-encode-cred",
            "SME_FFMPEG_PATH",
            &fake_ffmpeg,
            s(&[
                "-y",
                "-protocol_whitelist",
                "http,tcp",
                "-i",
                &cred_url,
                "-map",
                "0:1",
                "-c:s",
                "webvtt",
                "-f",
                "webvtt",
                &out_query_dot,
            ]),
            0,
        ),
    ];

    for (name, env_var, fake_tool, args, skip_args) in cred_cases {
        let closed_report = dir.join(format!("{name}-closed.jsonl"));
        let closed = run(&args, &[("SME_REPORT", &closed_report)], &clear, &dir);
        assert_eq!(closed.status.code(), Some(125), "{name}");
        assert_no_secret_in_stderr_or_report(name, &closed, &closed_report);

        let fb_report = dir.join(format!("{name}-fb.jsonl"));
        let fb = run(&args, &[(env_var, fake_tool), ("SME_REPORT", &fb_report)], &clear, &dir);
        assert_eq!(
            fb.status.code(),
            Some(0),
            "{name}: {}",
            String::from_utf8_lossy(&fb.stderr)
        );
        let expected_argv = format!("{}\n", args[skip_args..].join("\n"));
        assert_eq!(
            String::from_utf8_lossy(&fb.stdout),
            expected_argv,
            "{name} unchanged argv"
        );
        assert_no_secret_in_stderr_or_report(&format!("{name}-fb"), &fb, &fb_report);
    }
}
