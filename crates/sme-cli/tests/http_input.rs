// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Loopback HTTP input and `file:` URLs for the served families: the way Stratos feeds every input
//! (`-protocol_whitelist http,tcp -i http://127.0.0.1:<port>/media/<lease>`, outputs as `file:<path>`). A test server
//! thread serves a fixture with ranges; the engine's output over HTTP must equal its output for the same local file.
//! Every response the client must refuse (404, redirect, `200` without ranges, short body, changed length) leaves the
//! command to the fallback before anything is written.

#![cfg(unix)]

mod support;

use sme_cli::input::{HttpReader, HttpUrl};
use std::io::{BufRead, BufReader, Read, Seek, SeekFrom, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};
use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");

/// How the test server answers.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Mode {
    Ranges,
    NotFound,
    Redirect,
    /// `200` with the whole file, ignoring `Range`.
    NoRanges,
    /// `206` whose body ends before its `Content-Length`.
    ShortBody,
    /// `Content-Range` total different from the first answer's from the second request on.
    ChangingLength,
}

struct Server {
    port: u16,
    requests: Arc<AtomicUsize>,
}

fn serve(data: Vec<u8>, mode: Mode) -> Server {
    let listener = TcpListener::bind("127.0.0.1:0").expect("bind");
    let port = listener.local_addr().expect("addr").port();
    let requests = Arc::new(AtomicUsize::new(0));
    let counter = Arc::clone(&requests);
    std::thread::spawn(move || {
        for stream in listener.incoming() {
            let Ok(stream) = stream else { return };
            let seen = counter.fetch_add(1, Ordering::SeqCst);
            let data = data.clone();
            std::thread::spawn(move || {
                let _ = answer(stream, &data, mode, seen);
            });
        }
    });
    Server { port, requests }
}

fn answer(stream: TcpStream, data: &[u8], mode: Mode, seen: usize) -> std::io::Result<()> {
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
    match mode {
        Mode::NotFound => out.write_all(b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"),
        Mode::Redirect => out.write_all(
            b"HTTP/1.1 302 Found\r\nLocation: http://127.0.0.1:1/x\r\nContent-Length: 0\r\nConnection: close\r\n\r\n",
        ),
        Mode::NoRanges => {
            out.write_all(
                format!("HTTP/1.1 200 OK\r\nContent-Length: {total}\r\nConnection: close\r\n\r\n").as_bytes(),
            )?;
            out.write_all(data)
        }
        Mode::Ranges | Mode::ShortBody | Mode::ChangingLength => {
            let (first, last) = range.expect("a Range header");
            let last = last.min(total - 1);
            let shown_total = if mode == Mode::ChangingLength && seen > 0 {
                total + 1
            } else {
                total
            };
            let body = &data[first..=last];
            let head = format!(
                "HTTP/1.1 206 Partial Content\r\nContent-Range: bytes {first}-{last}/{shown_total}\r\nContent-Length: {}\r\nConnection: close\r\n\r\n",
                body.len()
            );
            out.write_all(head.as_bytes())?;
            if mode == Mode::ShortBody && seen > 0 {
                out.write_all(&body[..body.len() / 2])
            } else {
                out.write_all(body)
            }
        }
    }
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures")
}

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("http-input-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

fn fake_ffmpeg(dir: &Path) -> PathBuf {
    let fake = dir.join("fake-ffmpeg");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    fake
}

/// Stratos's direct-stream shape (without `-ss`): the input as written, outputs below `out`.
fn remux_args(input: &[&str], out: &str, file_prefix: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-nostdin", "-y"].iter().map(|s| (*s).to_owned()).collect();
    args.extend(input.iter().map(|s| (*s).to_owned()));
    let rest = format!(
        "-map 0:v:0 -map 0:a:0 -c:v:0 copy -c:a:0 copy -map_metadata -1 -map_chapters -1 -copyts \
         -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_segment_type fmp4 \
         -hls_fmp4_init_filename init.mp4 -hls_segment_filename {file_prefix}{out}/seg%d.mp4 \
         -hls_segment_options movflags=+frag_discont+skip_sidx -start_number 0 -hls_playlist_type vod \
         -hls_list_size 0 {file_prefix}{out}/index.m3u8"
    );
    args.extend(rest.split_whitespace().map(str::to_owned));
    args
}

/// Stratos's own direct-stream command (`HlsCommandFactory`): the muxer's default timestamp and fragment
/// settings, an event playlist, `.m4s` segments, `-progress pipe:1`, `-output_ts_offset`, and a `file:` output.
fn stratos_args(input: &[&str], out: &str, offset: &str) -> Vec<String> {
    let mut args: Vec<String> = "-hide_banner -nostdin -v error -y -progress pipe:1 -nostats"
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    args.extend(input.iter().map(|s| (*s).to_owned()));
    let rest = format!(
        "-map 0:v:0 -map 0:a:0 -c:v copy -c:a copy -map_metadata -1 -map_chapters -1 -copyts \
         -output_ts_offset {offset} -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event \
         -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 \
         -hls_segment_filename file:{out}/%d.m4s -start_number 0 file:{out}/main.m3u8"
    );
    args.extend(rest.split_whitespace().map(str::to_owned));
    args
}

fn run(dir: &Path, args: &[String], fake: Option<&Path>) -> (Option<i32>, String) {
    let mut command = Command::new(SME);
    command.args(args).current_dir(dir).stdin(Stdio::null());
    match fake {
        Some(fake) => command.env("SME_FFMPEG_PATH", fake),
        None => command.env_remove("SME_FFMPEG_PATH"),
    };
    let out = command.output_locked().expect("run sme");
    (out.status.code(), String::from_utf8_lossy(&out.stdout).into_owned())
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

fn mp4() -> (Vec<u8>, PathBuf) {
    let path = fixtures().join("h264_aac.mp4");
    (std::fs::read(&path).expect("fixture"), path)
}

#[test]
fn http_input_and_file_outputs_give_the_same_files_as_the_local_run() {
    let (data, path) = mp4();
    let server = serve(data, Mode::Ranges);
    let url = format!("http://127.0.0.1:{}/media/lease-1", server.port);

    let local = temp("local");
    std::fs::create_dir_all(local.join("o")).expect("o");
    let (code, _) = run(
        &local,
        &remux_args(&["-i", path.to_str().expect("UTF-8")], "o", ""),
        None,
    );
    assert_eq!(code, Some(0));

    let over_http = temp("http");
    std::fs::create_dir_all(over_http.join("o")).expect("o");
    let out = over_http.join("o");
    let args = remux_args(
        &["-protocol_whitelist", "http,tcp", "-i", &url],
        out.to_str().expect("UTF-8"),
        "file:",
    );
    let (code, _) = run(&over_http, &args, None);
    assert_eq!(
        code,
        Some(0),
        "served by the engine, not the fallback (none is configured)"
    );
    assert!(
        server.requests.load(Ordering::SeqCst) > 1,
        "the input was read in ranges"
    );

    assert_eq!(files(&out), vec!["index.m3u8", "init.mp4", "seg0.mp4"]);
    for name in ["index.m3u8", "init.mp4", "seg0.mp4"] {
        assert!(
            std::fs::read(out.join(name)).expect("http output")
                == std::fs::read(local.join("o").join(name)).expect("local output"),
            "{name} differs"
        );
    }
}

#[test]
fn file_url_inputs_are_served() {
    let (_, path) = mp4();
    let dir = temp("fileurl");
    std::fs::create_dir_all(dir.join("o")).expect("o");
    let input = format!("file:{}", path.display());
    let (code, _) = run(&dir, &remux_args(&["-i", &input], "o", ""), None);
    assert_eq!(code, Some(0));
    assert_eq!(files(&dir.join("o")), vec!["index.m3u8", "init.mp4", "seg0.mp4"]);
}

#[test]
fn responses_the_client_refuses_go_to_the_fallback_before_anything_is_written() {
    let (data, _) = mp4();
    for (name, mode) in [
        ("404", Mode::NotFound),
        ("redirect", Mode::Redirect),
        ("norange", Mode::NoRanges),
    ] {
        let server = serve(data.clone(), mode);
        let url = format!("http://127.0.0.1:{}/media/x", server.port);
        let dir = temp(name);
        let fake = fake_ffmpeg(&dir);
        let out = dir.join("o");
        std::fs::create_dir_all(&out).expect("o");
        let args = remux_args(
            &["-protocol_whitelist", "http,tcp", "-i", &url],
            out.to_str().expect("UTF-8"),
            "file:",
        );
        let (_, stdout) = run(&dir, &args, Some(&fake));
        assert_eq!(stdout, "fallback-ran\n", "{name}");
        assert!(files(&out).is_empty(), "{name}: nothing written");
    }
}

#[test]
fn a_non_loopback_or_unlisted_host_is_never_contacted() {
    let (data, _) = mp4();
    let server = serve(data, Mode::Ranges);
    let dir = temp("never");
    let fake = fake_ffmpeg(&dir);
    std::fs::create_dir_all(dir.join("o")).expect("o");
    let url = format!("http://127.0.0.1:{}/media/x", server.port);
    // Whitelist without `tcp`, and without a whitelist entry for http at all: the command is FFmpeg's.
    for whitelist in ["http", "file"] {
        let (_, stdout) = run(
            &dir,
            &remux_args(&["-protocol_whitelist", whitelist, "-i", &url], "o", ""),
            Some(&fake),
        );
        assert_eq!(stdout, "fallback-ran\n", "{whitelist}");
    }
    // no whitelist at all, and two whitelists (FFmpeg obeys the last): FFmpeg's too.
    for input in [
        vec!["-i", url.as_str()],
        vec![
            "-protocol_whitelist",
            "file",
            "-protocol_whitelist",
            "http,tcp",
            "-i",
            url.as_str(),
        ],
        vec![
            "-protocol_whitelist",
            "http,tcp",
            "-protocol_whitelist",
            "file",
            "-i",
            url.as_str(),
        ],
    ] {
        let (_, stdout) = run(&dir, &remux_args(&input, "o", ""), Some(&fake));
        assert_eq!(stdout, "fallback-ran\n", "{input:?}");
    }
    let (_, stdout) = run(
        &dir,
        &remux_args(
            &["-protocol_whitelist", "http,tcp", "-i", "http://10.255.255.1:9/x"],
            "o",
            "",
        ),
        Some(&fake),
    );
    assert_eq!(stdout, "fallback-ran\n");
    assert_eq!(
        server.requests.load(Ordering::SeqCst),
        0,
        "no request reached the server"
    );
}

#[test]
fn a_resource_outside_the_codec_gate_over_http_goes_to_the_fallback() {
    // DTS audio in Matroska: Matroska is read, but the engine does not copy DTS.
    let data = std::fs::read(fixtures().join("h264_dts.mkv")).expect("fixture");
    let server = serve(data, Mode::Ranges);
    let url = format!("http://127.0.0.1:{}/media/x", server.port);
    let dir = temp("mkv");
    let fake = fake_ffmpeg(&dir);
    let out = dir.join("o");
    std::fs::create_dir_all(&out).expect("o");
    let args = remux_args(
        &["-protocol_whitelist", "http,tcp", "-i", &url],
        out.to_str().expect("UTF-8"),
        "file:",
    );
    let (_, stdout) = run(&dir, &args, Some(&fake));
    assert_eq!(stdout, "fallback-ran\n");
    assert!(files(&out).is_empty());
}

#[test]
fn the_probe_over_http_equals_the_probe_of_the_file() {
    let (data, path) = mp4();
    let server = serve(data, Mode::Ranges);
    let url = format!("http://127.0.0.1:{}/media/lease", server.port);
    let dir = temp("probe");
    let probe = |input: &[&str]| -> String {
        let mut args = vec![
            "probe",
            "-v",
            "error",
            "-print_format",
            "json",
            "-show_format",
            "-show_streams",
        ];
        args.extend_from_slice(input);
        let out = Command::new(SME)
            .args(args)
            .current_dir(&dir)
            .env_remove("SME_FFPROBE_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
        String::from_utf8(out.stdout).expect("UTF-8")
    };
    let local = probe(&["-i", path.to_str().expect("UTF-8")]);
    let remote = probe(&["-protocol_whitelist", "http,tcp", "-i", &url]);
    let normalise = |text: &str, name: &str| text.replace(name, "<input>");
    assert_eq!(
        normalise(&local, path.to_str().expect("UTF-8")),
        normalise(&remote, &url)
    );
}

fn reader(server: &Server) -> std::io::Result<HttpReader> {
    HttpReader::open(&HttpUrl {
        addr: format!("127.0.0.1:{}", server.port).parse().expect("addr"),
        host: format!("127.0.0.1:{}", server.port),
        target: "/media/x".to_owned(),
    })
}

#[test]
fn the_reader_reads_ranges_and_seeks_like_a_file() {
    let (data, _) = mp4();
    let server = serve(data.clone(), Mode::Ranges);
    let mut http = reader(&server).expect("open");
    assert_eq!(http.seek(SeekFrom::End(0)).expect("end"), data.len() as u64);
    http.seek(SeekFrom::Start(100)).expect("seek");
    let mut buf = vec![0; 50];
    http.read_exact(&mut buf).expect("read");
    assert_eq!(buf, &data[100..150]);
    http.seek(SeekFrom::End(-10)).expect("seek");
    let mut tail = Vec::new();
    http.read_to_end(&mut tail).expect("tail");
    assert_eq!(tail, &data[data.len() - 10..]);
    assert!(
        http.seek(SeekFrom::Current(-1_000_000_000)).is_err(),
        "before the start"
    );
}

#[test]
fn the_reader_fails_on_a_short_body_a_changed_length_and_a_server_without_ranges() {
    let (data, _) = mp4();
    let mut short = reader(&serve(data.clone(), Mode::ShortBody)).expect("first request is whole");
    short.seek(SeekFrom::Start(1)).expect("seek");
    assert!(short.read(&mut [0; 16]).is_err(), "the body ends early");
    let mut changing = reader(&serve(data.clone(), Mode::ChangingLength)).expect("open");
    changing.seek(SeekFrom::Start(1)).expect("seek");
    assert!(changing.read(&mut [0; 16]).is_err(), "the length changed");
    assert!(reader(&serve(data.clone(), Mode::NoRanges)).is_err());
    assert!(reader(&serve(data, Mode::Redirect)).is_err());
}

/// Bytes `0..len` of a resource whose every byte differs from its neighbours (`i mod 251`).
fn pattern(len: usize) -> Vec<u8> {
    (0..len).map(|i| (i % 251) as u8).collect()
}

/// D17 S21: a file whose audio and video lie in two far-apart regions (a non-interleaved MOV) is read alternately at
/// both; each switch used to fetch a whole new block.
#[test]
fn alternating_reads_between_two_far_regions_reuse_their_blocks() {
    let data = pattern(3 * 1024 * 1024);
    let server = serve(data.clone(), Mode::Ranges);
    let mut http = reader(&server).expect("open");
    let far = 5 * 1024 * 1024 / 2;
    let mut buf = [0u8; 16];
    for round in 0..50 {
        for at in [round * 16, far + round * 16] {
            http.seek(SeekFrom::Start(at as u64)).expect("seek");
            http.read_exact(&mut buf).expect("read");
            assert_eq!(&buf[..], &data[at..at + 16], "bytes at {at}");
        }
    }
    let requests = server.requests.load(Ordering::SeqCst);
    assert!(
        requests <= 3,
        "the open and one block per region, not {requests} requests"
    );
}

/// D17 S21: reads spread over more regions than the reader keeps fetch a block per read; a file can do that for every
/// sample. The bytes fetched per reader are limited to a multiple of the resource's length.
#[test]
fn reads_spread_over_more_regions_than_kept_stop_at_the_fetch_budget() {
    let block = 1024 * 1024;
    let data = pattern(8 * block);
    let server = serve(data, Mode::Ranges);
    let mut http = reader(&server).expect("open");
    let mut failure = None;
    'rounds: for _ in 0..100 {
        for region in 0..8u64 {
            http.seek(SeekFrom::Start(region * block as u64)).expect("seek");
            if let Err(err) = http.read_exact(&mut [0u8; 16]) {
                failure = Some(err);
                break 'rounds;
            }
        }
    }
    let err = failure.expect("the budget ends the reads");
    assert_eq!(err.kind(), std::io::ErrorKind::InvalidData, "{err}");
    let requests = server.requests.load(Ordering::SeqCst);
    assert!(requests <= 8 * 8 + 2, "{requests} requests");
}

#[test]
fn stratos_command_over_loopback_http_equals_the_reference_files() {
    let (data, _) = mp4();
    let server = serve(data, Mode::Ranges);
    let url = format!("http://127.0.0.1:{}/media/lease-2", server.port);
    let dir = temp("stratos");
    let out = dir.join("o");
    std::fs::create_dir_all(&out).expect("o");
    let args = stratos_args(
        &["-protocol_whitelist", "http,tcp", "-i", &url],
        out.to_str().expect("UTF-8"),
        "0",
    );
    let (code, stdout) = run(&dir, &args, None);
    assert_eq!(
        code,
        Some(0),
        "served by the engine, not the fallback (none is configured)"
    );
    assert!(stdout.ends_with("progress=end\n"), "{stdout}");
    assert_eq!(files(&out), vec!["0.m4s", "init.mp4", "main.m3u8"]);
    let golden =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/fixtures-hls/stratos-h264_aac_mp4");
    for name in ["main.m3u8", "0.m4s"] {
        assert!(
            std::fs::read(out.join(name)).expect("output") == std::fs::read(golden.join(name)).expect("golden"),
            "{name} differs from the reference"
        );
    }
}

#[test]
fn stratos_command_on_a_matroska_resource_over_loopback_http_equals_the_reference_files() {
    let data = std::fs::read(fixtures().join("h264_aac.mkv")).expect("fixture");
    let server = serve(data, Mode::Ranges);
    let url = format!("http://127.0.0.1:{}/media/lease-3", server.port);
    let dir = temp("stratos-mkv");
    let out = dir.join("o");
    std::fs::create_dir_all(&out).expect("o");
    let args = stratos_args(
        &["-protocol_whitelist", "http,tcp", "-i", &url],
        out.to_str().expect("UTF-8"),
        "0",
    );
    let (code, stdout) = run(&dir, &args, None);
    assert_eq!(
        code,
        Some(0),
        "served by the engine, not the fallback (none is configured)"
    );
    assert!(stdout.ends_with("progress=end\n"), "{stdout}");
    assert_eq!(files(&out), vec!["0.m4s", "init.mp4", "main.m3u8"]);
    let golden =
        PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/fixtures-hls/stratos-h264_aac_mkv");
    for name in ["main.m3u8", "0.m4s"] {
        assert!(
            std::fs::read(out.join(name)).expect("output") == std::fs::read(golden.join(name)).expect("golden"),
            "{name} differs from the reference"
        );
    }
}

/// Stratos's subtitle lines read its share-based library over loopback HTTP too (mail 2026-11-01 13:00): Jellyfin's
/// extraction line (Matroska copy, MP4 `mov_text` to SubRip) and Stratos's re-encoding line give the reference's files.
#[test]
fn subtitle_extraction_and_reencoding_over_http_give_the_reference_files() {
    let subs = fixtures().join("extract_subs");
    let dir = temp("subs");
    let fake = fake_ffmpeg(&dir);
    let whitelist = ["-protocol_whitelist", "http,tcp", "-i"];

    let server = serve(
        std::fs::read(subs.join("four_tracks.mkv")).expect("fixture"),
        Mode::Ranges,
    );
    let url = format!("http://127.0.0.1:{}/media/subs", server.port);
    let mut args: Vec<String> = ["-y"].into_iter().chain(whitelist).map(str::to_owned).collect();
    args.push(url);
    for (i, ext) in [(1, "ass"), (2, "ass"), (3, "srt"), (4, "ass")] {
        let line = format!("-map 0:{i} -an -vn -c:s copy -flush_packets 1 file:out{i}.{ext}");
        args.extend(line.split_whitespace().map(str::to_owned));
    }
    let (code, stdout) = run(&dir, &args, Some(&fake));
    assert_eq!((code, stdout.as_str()), (Some(0), ""), "served, not handed over");
    for (i, ext) in [(1, "ass"), (2, "ass"), (3, "srt"), (4, "ass")] {
        let expected = std::fs::read(subs.join(format!("four_tracks.{i}.{ext}"))).expect("answer");
        assert_eq!(
            std::fs::read(dir.join(format!("out{i}.{ext}"))).expect("written"),
            expected,
            "stream {i}"
        );
    }

    let server = serve(std::fs::read(subs.join("mov_two.mp4")).expect("fixture"), Mode::Ranges);
    let url = format!("http://127.0.0.1:{}/media/mov", server.port);
    let line = format!("-y -protocol_whitelist http,tcp -i {url} -map 0:1 -an -vn -c:s srt -flush_packets 1 mov.srt");
    let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    assert_eq!(run(&dir, &args, Some(&fake)), (Some(0), String::new()));
    let local = dir.join("local.srt");
    let line = format!(
        "-y -i {} -map 0:1 -an -vn -c:s srt -flush_packets 1 {}",
        subs.join("mov_two.mp4").display(),
        local.display()
    );
    let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    assert_eq!(run(&dir, &args, Some(&fake)), (Some(0), String::new()));
    assert_eq!(
        std::fs::read(dir.join("mov.srt")).expect("http"),
        std::fs::read(&local).expect("local")
    );

    let encode = fixtures().join("reencode_subs");
    for (file, codec, format) in [
        ("mkv_srt.srt_basic.mkv", "webvtt", "webvtt"),
        ("mp4_movtext.srt_basic.mp4", "ass", "ass"),
    ] {
        let server = serve(std::fs::read(encode.join(file)).expect("fixture"), Mode::Ranges);
        let url = format!("http://127.0.0.1:{}/media/enc", server.port);
        let out = format!("{file}.{format}.part");
        let line = format!("-y -protocol_whitelist http,tcp -i {url} -map 0:1 -c:s {codec} -f {format} file:{out}");
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        assert_eq!(run(&dir, &args, Some(&fake)), (Some(0), String::new()), "{file}");
        let local = dir.join(format!("local-{out}"));
        let line = format!(
            "-y -i {} -map 0:1 -c:s {codec} -f {format} {}",
            encode.join(file).display(),
            local.display()
        );
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        assert_eq!(run(&dir, &args, Some(&fake)), (Some(0), String::new()), "{file} local");
        assert_eq!(
            std::fs::read(dir.join(&out)).expect("http"),
            std::fs::read(&local).expect("local"),
            "{file}"
        );
    }
}

/// Over HTTP the codec of the extraction line says which container it expects; a Matroska resource asked for with
/// `-c:s srt` (the MP4 form), an HTTP input without the whitelist and a local file with an HTTP-only whitelist all go
/// to the fallback with nothing written.
#[test]
fn subtitle_lines_over_http_that_the_engine_does_not_prove_go_to_the_fallback() {
    let subs = fixtures().join("extract_subs");
    let dir = temp("subs-refused");
    let fake = fake_ffmpeg(&dir);
    let server = serve(
        std::fs::read(subs.join("four_tracks.mkv")).expect("fixture"),
        Mode::Ranges,
    );
    let url = format!("http://127.0.0.1:{}/media/subs", server.port);
    let local = subs.join("four_tracks.mkv");
    for line in [
        format!("-y -protocol_whitelist http,tcp -i {url} -map 0:3 -an -vn -c:s srt -flush_packets 1 x.srt"),
        format!("-y -i {url} -map 0:3 -an -vn -c:s copy -flush_packets 1 x.srt"),
        format!(
            "-y -protocol_whitelist http,tcp -i {} -map 0:3 -an -vn -c:s copy -flush_packets 1 x.srt",
            local.display()
        ),
        format!(
            "-y -protocol_whitelist http,tcp -protocol_whitelist http,tcp -i {url} -map 0:1 -c:s webvtt -f webvtt x.srt"
        ),
        format!("-y -protocol_whitelist http,tcp -i {url} -map 0:1 -c:s webvtt -f webvtt -flush_packets 1 x.srt"),
    ] {
        let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
        let (_, stdout) = run(&dir, &args, Some(&fake));
        assert_eq!(stdout, "fallback-ran\n", "{line}");
        assert!(!dir.join("x.srt").exists(), "{line}");
    }
}
