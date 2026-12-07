// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! `-n` on the served commands. Where `-y` is served, `-n` is served with the same files when no output
//! exists (the HLS muxer overwrites with `-n` too, as the reference does); with an output that exists the command goes to
//! the fallback, which does what the reference does.

use sme_cli::route::{Family, Route, route_args};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use support::Locked;

mod support;

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures")
}

fn fake_fallback(dir: &Path) -> PathBuf {
    let fake = dir.join("ffmpeg");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    fake
}

#[test]
fn route_takes_exactly_one_of_y_and_n() {
    let line = "ffmpeg -y -i /m/film.mkv -map 0:2 -c:s webvtt -f webvtt /c/sub.vtt.part";
    assert_eq!(route_args(&args(line)), Route::Handled(Family::SubtitleEncode));
    assert_eq!(
        route_args(&args(&line.replace("-y", "-n"))),
        Route::Handled(Family::SubtitleEncode)
    );
    for bad in [
        line.replace("-y ", ""),
        line.replace("-y", "-y -n"),
        line.replace("-y", "-n -y"),
    ] {
        assert!(matches!(route_args(&args(&bad)), Route::Fallback(_)), "{bad}");
    }
    let hls = "ffmpeg -nostdin -n -i /m/film.mkv -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 \
               -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled -f hls -hls_time 6 \
               -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 -hls_segment_filename seg%d.mp4 \
               -hls_playlist_type vod -hls_list_size 0 -hls_segment_options movflags=+frag_discont+skip_sidx index.m3u8";
    assert_eq!(route_args(&args(hls)), Route::Handled(Family::DirectStreamHls));
}

#[test]
fn n_writes_a_new_output_and_hands_an_existing_one_to_the_fallback() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("no-overwrite-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let fake = fake_fallback(&dir);
    let input = fixtures().join("reencode_subs/mkv_srt.srt_basic.mkv");
    let out = dir.join("o.vtt.part");
    let line = format!(
        "-n -i {} -map 0:1 -c:s webvtt -f webvtt {}",
        input.display(),
        out.display()
    );
    let run = |fallback: Option<&Path>| {
        let mut command = Command::new(SME);
        command.args(args(&line)).stderr(Stdio::null());
        match fallback {
            Some(path) => command.env("SME_FFMPEG_PATH", path),
            None => command.env_remove("SME_FFMPEG_PATH"),
        };
        command.output_locked().expect("runs")
    };
    // No output yet: served, without any fallback.
    let first = run(None);
    assert_eq!(first.status.code(), Some(0));
    let written = std::fs::read(&out).expect("written");
    assert!(written.starts_with(b"WEBVTT\n"));
    // The output exists: the fallback runs and the file is not touched.
    std::fs::write(&out, b"old\n").expect("old");
    let second = run(Some(&fake));
    assert_eq!(String::from_utf8_lossy(&second.stdout), "fallback-ran\n");
    assert_eq!(std::fs::read(&out).expect("kept"), b"old\n");
    // Without a fallback it fails closed (exit 125) and still leaves the file alone.
    assert_eq!(run(None).status.code(), Some(125));
    assert_eq!(std::fs::read(&out).expect("kept"), b"old\n");
}
