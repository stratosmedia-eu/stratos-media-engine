// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! `-progress` on the served direct-stream command: the key=value block the reference build prints for the same
//! command (`corpus/golden/fixtures-hls/progress/`), on stdout for `pipe:1` and in a file for a path or `file:` URL;
//! nothing on stdout without `-progress`.

#![cfg(unix)]

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("progress-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

/// The command of the golden's README, with `extra` global options in front.
fn command(input: &Path, extra: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-v", "error", "-y"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    args.extend(extra.iter().map(|s| (*s).to_owned()));
    args.extend(["-nostats", "-i"].iter().map(|s| (*s).to_owned()));
    args.push(input.to_str().expect("UTF-8").to_owned());
    let rest = "-map 0:v:0 -map 0:a:0 -c:v:0 copy -c:a:0 copy -copyts -avoid_negative_ts disabled -f hls -hls_time 6 \
        -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename seg%d.mp4 \
        -hls_segment_options movflags=+frag_discont+skip_sidx -hls_playlist_type vod -hls_list_size 0 index.m3u8";
    args.extend(rest.split_whitespace().map(str::to_owned));
    args
}

fn run(dir: &Path, args: &[String]) -> (Option<i32>, String, String) {
    let out = Command::new(SME)
        .args(args)
        .current_dir(dir)
        .env_remove("SME_FFMPEG_PATH")
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    (
        out.status.code(),
        String::from_utf8_lossy(&out.stdout).into_owned(),
        String::from_utf8_lossy(&out.stderr).into_owned(),
    )
}

#[test]
fn progress_pipe_1_prints_the_reference_block_and_nothing_on_stderr() {
    for name in ["h264_aac.mp4", "mp4_bframes.mp4"] {
        let dir = temp(name);
        let input = root().join("crates/sme-media/tests/fixtures").join(name);
        let golden = std::fs::read_to_string(
            root()
                .join("corpus/golden/fixtures-hls/progress")
                .join(format!("{name}.txt")),
        )
        .expect("golden");
        let (code, stdout, stderr) = run(&dir, &command(&input, &["-progress", "pipe:1"]));
        assert_eq!((code, stderr.as_str()), (Some(0), ""), "{name}");
        assert_eq!(stdout, golden, "{name}");
        assert!(dir.join("index.m3u8").is_file());
    }
}

#[test]
fn progress_to_a_file_or_file_url_writes_the_block_there_and_stdout_stays_empty() {
    let input = root().join("crates/sme-media/tests/fixtures/h264_aac.mp4");
    let golden =
        std::fs::read_to_string(root().join("corpus/golden/fixtures-hls/progress/h264_aac.mp4.txt")).expect("golden");
    let dir = temp("file");
    let (code, stdout, _) = run(&dir, &command(&input, &["-progress", "p.txt"]));
    assert_eq!((code, stdout.as_str()), (Some(0), ""));
    assert_eq!(std::fs::read_to_string(dir.join("p.txt")).expect("p.txt"), golden);
    let url = format!("file:{}/q.txt", dir.display());
    let (code, stdout, _) = run(&dir, &command(&input, &["-progress", &url]));
    assert_eq!((code, stdout.as_str()), (Some(0), ""));
    assert_eq!(std::fs::read_to_string(dir.join("q.txt")).expect("q.txt"), golden);
}

#[test]
fn without_progress_a_served_run_prints_nothing() {
    let input = root().join("crates/sme-media/tests/fixtures/h264_aac.mp4");
    let dir = temp("none");
    let (code, stdout, stderr) = run(&dir, &command(&input, &[]));
    assert_eq!((code, stdout.as_str(), stderr.as_str()), (Some(0), "", ""));
}

#[test]
fn a_progress_target_sme_cannot_write_goes_to_the_fallback() {
    let dir = temp("fallback");
    let fake = dir.join("fake-ffmpeg");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    let input = root().join("crates/sme-media/tests/fixtures/h264_aac.mp4");
    let mut args = command(&input, &["-progress", "unix:/tmp/none"]);
    let out = Command::new(SME)
        .args(args.drain(..))
        .current_dir(&dir)
        .env("SME_FFMPEG_PATH", &fake)
        .output_locked()
        .expect("run");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "fallback-ran\n");
}
