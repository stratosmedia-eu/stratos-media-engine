// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Jellyfin's progressive direct play: `sme` writes the reference's fragmented MP4 byte for byte except the
//! reference's `udta` (`corpus/golden/fixtures-progressive/`, the command in its README); every shape it does not
//! reproduce goes to the fallback before the output file exists.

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
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("progressive-{}-{name}", std::process::id()));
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

/// The README's command for `input` with an optional `-ss`, `-copyts …` and the maps.
fn command(input: &str, ss: Option<&str>, copyts: bool, maps: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = vec!["-nostdin".into()];
    if let Some(ss) = ss {
        args.extend(["-ss".into(), ss.into()]);
    }
    args.extend(["-i".into(), input.into()]);
    args.extend(maps.iter().map(|s| (*s).to_owned()));
    args.extend(["-map", "-0:s", "-codec:v:0", "copy"].map(str::to_owned));
    if copyts {
        args.extend(["-copyts", "-avoid_negative_ts", "disabled", "-start_at_zero"].map(str::to_owned));
    }
    let rest = "-map_metadata -1 -map_chapters -1 -threads 0 -codec:a:0 copy -f mp4 \
                -movflags frag_keyframe+empty_moov+delay_moov -y out.mp4";
    args.extend(rest.split_whitespace().map(str::to_owned));
    args
}

const ABSOLUTE: &[&str] = &["-map", "0:0", "-map", "0:1"];

#[test]
fn progressive_copies_write_the_reference_files() {
    for (golden, input, ss, copyts, maps) in [
        ("h264_aac_gop_mp4", "h264_aac_gop.mp4", None, false, ABSOLUTE),
        ("h264_aac_gop_mp4_ss4", "h264_aac_gop.mp4", Some("4"), false, ABSOLUTE),
        (
            "h264_aac_gop_mp4_ss2.5_copyts",
            "h264_aac_gop.mp4",
            Some("2.5"),
            true,
            ABSOLUTE,
        ),
        ("h264_aac_gop_mkv", "h264_aac_gop.mkv", None, false, ABSOLUTE),
        (
            "h264_aac_gop_mkv_ss00-00-05.000",
            "h264_aac_gop.mkv",
            Some("00:00:05.000"),
            false,
            ABSOLUTE,
        ),
        (
            "h264_aac_gop_mkv_ss3.5_copyts",
            "h264_aac_gop.mkv",
            Some("3.5"),
            true,
            ABSOLUTE,
        ),
        (
            "h264_aac_bf_44k_mkv_ss0.5",
            "h264_aac_bf_44k.mkv",
            Some("0.5"),
            false,
            ABSOLUTE,
        ),
        ("h264_ac3_mp4", "h264_ac3.mp4", None, false, ABSOLUTE),
        ("h264_ac3_51_mp4_ss0.5", "h264_ac3_51.mp4", Some("0.5"), false, ABSOLUTE),
        ("h264_eac3_mkv", "h264_eac3.mkv", None, false, ABSOLUTE),
        (
            "h264_eac3_51_mp4_ss0.5",
            "h264_eac3_51.mp4",
            Some("0.5"),
            false,
            ABSOLUTE,
        ),
        ("h264_opus_mp4", "h264_opus.mp4", None, false, ABSOLUTE),
        (
            "h264_opus_mkv_typed_maps",
            "h264_opus.mkv",
            None,
            false,
            &["-map", "0:v:0", "-map", "0:a:0"][..],
        ),
        ("hevc_aac_mkv", "hevc_aac.mkv", None, false, ABSOLUTE),
        ("hevc_hev1_mp4", "hevc_hev1.mp4", None, false, ABSOLUTE),
        (
            "h264_ac3_seek_mp4_ss2.5",
            "h264_ac3_seek.mp4",
            Some("2.5"),
            false,
            ABSOLUTE,
        ),
        (
            "h264_ac3_seek_mp4_ss2.5_copyts",
            "h264_ac3_seek.mp4",
            Some("2.5"),
            true,
            ABSOLUTE,
        ),
    ] {
        let dir = temp(golden);
        let out = Command::new(SME)
            .args(command(&fixture(input), ss, copyts, maps))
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
        let ours = std::fs::read(dir.join("out.mp4")).expect("our file");
        let theirs = std::fs::read(
            root()
                .join("corpus/golden/fixtures-progressive")
                .join(format!("{golden}.mp4")),
        )
        .expect("golden");
        assert!(ours == theirs, "{golden}: differs from the reference");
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
    let names: Vec<String> = std::fs::read_dir(&dir)
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["fake-ffmpeg"], "{name}: nothing written");
}

#[test]
fn progressive_shapes_sme_does_not_run_go_to_the_fallback() {
    let mp4 = fixture("h264_aac_gop.mp4");
    let base = command(&mp4, None, false, ABSOLUTE);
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
        (
            "other-movflags",
            changed("frag_keyframe+empty_moov+delay_moov", &["frag_keyframe+empty_moov"]),
        ),
        (
            "faststart",
            changed("frag_keyframe+empty_moov+delay_moov", &["+faststart"]),
        ),
        ("mov", changed("mp4", &["mov"])),
        ("keep-metadata", changed("-map_metadata", &["-map_chapters"])),
        ("copyts-alone", changed("-map_metadata", &["-copyts", "-map_metadata"])),
        (
            "audio-transcode",
            changed("-codec:a:0", &["-codec:a:0", "aac", "-b:a:0"]),
        ),
        ("progress", changed("-nostdin", &["-nostdin", "-progress", "pipe:1"])),
        ("vp9", command(&fixture("vp9_opus.webm"), None, false, ABSOLUTE)),
        (
            "second-video",
            command(&mp4, None, false, &["-map", "0:1", "-map", "0:0"]),
        ),
    ] {
        assert_falls_back(name, &args);
    }
}
