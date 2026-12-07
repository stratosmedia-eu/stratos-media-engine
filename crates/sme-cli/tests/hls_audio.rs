// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Jellyfin's audio-only HLS copy (`-vn -acodec copy`, no `-map`): `sme` writes the reference's files
//! (`corpus/golden/fixtures-hls-audio/`, the command in its README): playlist and segments byte for byte, the init
//! segment except its `udta`. Inputs and shapes it does not reproduce go to the fallback before a file exists.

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
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("hls-audio-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

fn fixture(name: &str) -> String {
    root()
        .join("crates/sme-media/tests/fixtures")
        .join(name)
        .to_str()
        .expect("UTF-8")
        .to_owned()
}

/// The README's command: Jellyfin's main playlist (`event`, `-hls_base_url`) or a segment request (`vod`, `-ss`).
fn command(input: &str, event: bool, ss: Option<&str>, start: &str, opus: bool) -> Vec<String> {
    let mut args: Vec<String> = vec!["-nostdin".into()];
    if let Some(ss) = ss {
        args.extend(["-ss".into(), ss.into()]);
    }
    args.extend(["-i".into(), input.into()]);
    args.extend(
        "-map_metadata -1 -map_chapters -1 -threads 0 -vn -acodec copy"
            .split_whitespace()
            .map(str::to_owned),
    );
    if opus {
        args.extend(["-strict", "-2"].map(str::to_owned));
    }
    args.extend(
        "-copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 2 \
         -hls_segment_type fmp4 -hls_fmp4_init_filename a1b2-1.mp4 -start_number"
            .split_whitespace()
            .map(str::to_owned),
    );
    args.push(start.into());
    if event {
        args.extend(["-hls_base_url", "hls/a1b2/"].map(str::to_owned));
    }
    args.extend(["-hls_segment_filename", "a1b2%d.mp4", "-hls_playlist_type"].map(str::to_owned));
    args.push(if event { "event" } else { "vod" }.into());
    args.extend(["-hls_list_size", "0", "-y", "a1b2.m3u8"].map(str::to_owned));
    args
}

/// The bytes of an init segment without the `udta` at the end of its `moov` (FFmpeg's encoder string).
fn without_udta(init: &[u8]) -> Vec<u8> {
    let size = |at: usize| {
        init.get(at..at + 4)
            .map(|b| u32::from_be_bytes(b.try_into().expect("4 bytes")) as usize)
    };
    let moov = init.windows(4).position(|w| w == b"moov").expect("moov") - 4;
    let moov_end = moov + size(moov).expect("moov size");
    let udta = init.windows(4).position(|w| w == b"udta").expect("reference udta") - 4;
    let udta_size = size(udta).expect("udta size");
    assert_eq!(udta + udta_size, moov_end, "udta ends the moov");
    let mut out = init[..udta].to_vec();
    out[moov..moov + 4].copy_from_slice(&u32::try_from(moov_end - moov - udta_size).expect("size").to_be_bytes());
    out.extend_from_slice(&init[moov_end..]);
    out
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

#[test]
fn audio_only_copies_write_the_reference_files() {
    for (golden, input, event, ss, start) in [
        ("aac_m4a_event", "audio_only_aac.m4a", true, None, "0"),
        ("aac_m4a_vod", "audio_only_aac.m4a", false, None, "0"),
        ("aac_m4a_ss2", "audio_only_aac.m4a", false, Some("00:00:02.000"), "1"),
        ("ac3_mp4_event", "audio_only_ac3.mp4", true, None, "0"),
        // The audio stream's own seek offset: AC-3's edit list starts inside its first frame.
        ("ac3_mp4_ss2.5", "audio_only_ac3.mp4", false, Some("00:00:02.500"), "1"),
        (
            "eac3_mp4_ss1.5",
            "audio_only_eac3.mp4",
            false,
            Some("00:00:01.500"),
            "1",
        ),
        ("opus_mp4_event", "audio_only_opus.mp4", true, None, "0"),
        ("opus_mp4_ss3", "audio_only_opus.mp4", false, Some("00:00:03.000"), "1"),
        // 44.1 kHz: the last segment is one frame shorter than 1024 samples, listed with the run's first packet's
        // duration (`hlsenc.c`'s `dpp`); the frame crosses the edit list's end and keeps its `stts` duration.
        ("aac44_m4a_event", "audio_only_aac44.m4a", true, None, "0"),
        (
            "aac44_m4a_ss2",
            "audio_only_aac44.m4a",
            false,
            Some("00:00:02.000"),
            "1",
        ),
        // Cover art (an attached picture): FFmpeg seeks the audio, not the picture.
        ("aac44_cover_m4a_vod", "audio_only_aac44_cover.m4a", false, None, "0"),
        (
            "aac44_cover_m4a_ss2",
            "audio_only_aac44_cover.m4a",
            false,
            Some("00:00:02.000"),
            "1",
        ),
        // The edit list ends inside the last frame, which keeps its `stts` duration (1024), as in FFmpeg's demuxer.
        (
            "aac44_edit_end_m4a_event",
            "audio_only_aac44_edit_end.m4a",
            true,
            None,
            "0",
        ),
    ] {
        let dir = temp(golden);
        let out = Command::new(SME)
            .args(command(&fixture(input), event, ss, start, input.contains("opus")))
            .current_dir(&dir)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{golden}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let reference = root().join("corpus/golden/fixtures-hls-audio").join(golden);
        assert_eq!(names(&dir), names(&reference), "{golden}: the same files");
        for name in names(&reference) {
            let ours = std::fs::read(dir.join(&name)).expect("our file");
            let theirs = std::fs::read(reference.join(&name)).expect("golden");
            let theirs = if name.ends_with("-1.mp4") {
                without_udta(&theirs)
            } else {
                theirs
            };
            assert!(ours == theirs, "{golden}: {name} differs from the reference");
        }
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}

/// Runs a command that must reach the fallback: the fake prints a marker and nothing may be written.
fn assert_falls_back(name: &str, args: &[String]) {
    let dir = temp(name);
    let fake = dir.join("fake-ffmpeg");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    let out = Command::new(SME)
        .args(args)
        .current_dir(&dir)
        .env("SME_FFMPEG_PATH", &fake)
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "fallback-ran\n", "{name}");
    assert_eq!(names(&dir), vec!["fake-ffmpeg"], "{name}: nothing written");
}

#[test]
fn audio_only_shapes_sme_does_not_run_go_to_the_fallback() {
    let aac = fixture("audio_only_aac.m4a");
    let base = command(&aac, true, None, "0", false);
    let changed = |from: &str, to: &[&str]| -> Vec<String> {
        let mut args = Vec::new();
        for arg in &base {
            if arg == from {
                args.extend(to.iter().map(|s| (*s).to_owned()));
            } else {
                args.push(arg.clone());
            }
        }
        args
    };
    for (name, args) in [
        // FFmpeg picks the "best" of two audio streams itself.
        (
            "two-audio",
            command(&fixture("h264_two_audio_aac.mp4"), true, None, "0", false),
        ),
        // Matroska (here also with a subtitle stream, which FFmpeg's own selection would add as WebVTT).
        (
            "matroska-subtitle",
            command(&fixture("h264_aac_srt.mkv"), true, None, "0", false),
        ),
        // FFmpeg seeks the video stream that `-vn` drops.
        (
            "seek-with-video",
            command(&fixture("h264_aac_gop.mp4"), false, Some("2"), "1", false),
        ),
        ("matroska", command(&fixture("h264_opus.mkv"), true, None, "0", true)),
        ("flac", command(&fixture("audio_flac.flac"), true, None, "0", false)),
        ("absolute-base", changed("hls/a1b2/", &["http://example.invalid/hls/"])),
        ("escaping-base", changed("hls/a1b2/", &["../"])),
        (
            "strict-other",
            changed("-acodec", &["-strict", "experimental", "-acodec"]),
        ),
        ("audio-map", changed("-vn", &["-vn", "-map", "0:a:0"])),
        ("audio-transcode", changed("copy", &["aac"])),
        (
            "segment-options",
            changed(
                "-y",
                &["-hls_segment_options", "movflags=+frag_discont+skip_sidx", "-y"],
            ),
        ),
        (
            "no-avoid-negative-ts",
            base.iter()
                .filter(|a| !matches!(a.as_str(), "-avoid_negative_ts" | "disabled"))
                .cloned()
                .collect(),
        ),
    ] {
        assert_falls_back(name, &args);
    }
}
