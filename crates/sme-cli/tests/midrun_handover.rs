// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Hand-over to the fallback in the middle of a streamed run: a Matroska file whose seventh cluster is
//! broken (`s31_late_break.mkv`: 10 s, a key frame every second, the cluster's first element zeroed) fails after two
//! 2-second segments. `sme` then runs the fallback for the rest (`-ss` at the key frame of segment 2, `-start_number 2`),
//! keeps the init segment and the segments it wrote, completes the playlist and exits with the fallback's status. The
//! fallback here is a script that records its arguments; the byte comparison with the
//! reference was done by hand.

#![cfg(unix)]

mod support;

use std::path::{Path, PathBuf};
use std::process::Stdio;
use support::{Locked, write_executable};

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("midrun-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

fn fixture() -> String {
    Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/s31_late_break.mkv")
        .to_str()
        .expect("UTF-8")
        .to_owned()
}

/// Jellyfin's direct-stream line with 2-second segments.
fn command(input: &str, ss: &str) -> Vec<String> {
    format!(
        "-nostdin -ss {ss} -i {input} -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy \
         -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
         -hls_time 2 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 \
         -hls_segment_filename seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 \
         -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

/// A fallback that records its arguments, writes the segments from `-start_number` on, its own init segment and a
/// playlist of its own segments, and exits with `status`.
fn fake_ffmpeg(dir: &Path, status: u8) -> PathBuf {
    let path = dir.join("fake-ffmpeg");
    let script = format!(
        "#!/bin/sh\nprintf '%s\\n' \"$@\" > args.txt\nwhile [ $# -gt 0 ]; do [ \"$1\" = -start_number ] && n=$2; shift; done\n\
         printf FFMPEG-INIT > init.mp4\nprintf 'half' > \"seg$n.mp4\"\n\
         printf '#EXTM3U\\n#EXT-X-VERSION:7\\n#EXT-X-TARGETDURATION:2\\n#EXT-X-MEDIA-SEQUENCE:%s\\n#EXT-X-PLAYLIST-TYPE:VOD\\n\
         #EXT-X-MAP:URI=\"init.mp4\"\\n#EXTINF:2.000000,\\nseg%s.mp4\\n#EXT-X-ENDLIST\\n' \"$n\" \"$n\" > index.m3u8\nexit {status}\n"
    );
    write_executable(&path, script, 0o755);
    path
}

#[test]
fn late_break_hands_over_at_the_failing_segment() {
    let dir = temp("handover");
    let fallback = fake_ffmpeg(&dir, 0);
    let out = std::process::Command::new(SME)
        .args(command(&fixture(), "0"))
        .current_dir(&dir)
        .env("SME_FFMPEG_PATH", &fallback)
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    let args = std::fs::read_to_string(dir.join("args.txt")).expect("the fallback ran");
    let args: Vec<&str> = args.lines().collect();
    let value = |name: &str| args.iter().position(|a| *a == name).map(|i| args[i + 1]);
    assert_eq!(value("-ss"), Some("4.000000"), "{args:?}");
    assert_eq!(value("-start_number"), Some("2"));
    assert_eq!(args.iter().filter(|a| **a == "-ss").count(), 1);
    // The init segment is `sme`'s own, the two complete segments are `sme`'s (not the script's), the playlist is whole.
    let init = std::fs::read(dir.join("init.mp4")).expect("init");
    assert_ne!(init, b"FFMPEG-INIT");
    assert!(std::fs::read(dir.join("seg0.mp4")).expect("seg0").len() > 4);
    assert!(std::fs::read(dir.join("seg1.mp4")).expect("seg1").len() > 4);
    let playlist = std::fs::read_to_string(dir.join("index.m3u8")).expect("playlist");
    let listed: Vec<&str> = playlist.lines().filter(|l| l.starts_with("seg")).collect();
    assert_eq!(listed, ["seg0.mp4", "seg1.mp4", "seg2.mp4"]);
    assert!(playlist.contains("#EXT-X-MEDIA-SEQUENCE:0\n"), "{playlist}");
    assert!(playlist.ends_with("#EXT-X-ENDLIST\n"));
}

#[test]
fn the_fallback_status_is_the_exit_status() {
    let dir = temp("status");
    let fallback = fake_ffmpeg(&dir, 3);
    let out = std::process::Command::new(SME)
        .args(command(&fixture(), "0"))
        .current_dir(&dir)
        .env("SME_FFMPEG_PATH", &fallback)
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(out.status.code(), Some(3));
}

#[test]
fn without_a_fallback_the_run_still_ends_with_exit_one() {
    let dir = temp("none");
    let out = std::process::Command::new(SME)
        .args(command(&fixture(), "0"))
        .current_dir(&dir)
        .env("SME_FFMPEG_PATH", dir.join("missing"))
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(out.status.code(), Some(1));
    assert!(dir.join("seg1.mp4").exists());
    assert!(!dir.join("seg2.mp4").exists());
}
