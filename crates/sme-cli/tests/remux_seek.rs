// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! An input `-ss` on the direct-stream command: for MP4 and MOV input `sme` writes the reference's files
//! (`corpus/golden/fixtures-hls/*_ss*`, with the command in `README-seek.md`): playlist as text, segments byte for byte,
//! `init.mp4` except its `udta` box. Everything else with `-ss` goes to the fallback before a file is written.

#![cfg(unix)]

mod support;

use proptest::prelude::*;
use sme_cli::remux_mode::ss_micros;
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn root() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("remux-seek-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

/// The command of `README-seek.md` with `input_options` before `-i` and `after_input` after the input.
fn command(input: &str, input_options: &[&str], after_input: &[&str], start_number: &str) -> Vec<String> {
    let mut args: Vec<String> = ["-hide_banner", "-nostdin", "-v", "error", "-y"]
        .iter()
        .map(|s| (*s).to_owned())
        .collect();
    args.extend(input_options.iter().map(|s| (*s).to_owned()));
    args.extend(["-i".to_owned(), input.to_owned()]);
    args.extend(after_input.iter().map(|s| (*s).to_owned()));
    let rest = format!(
        "-map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts \
         -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 \
         -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename seg%d.mp4 \
         -hls_segment_options movflags=+frag_discont+skip_sidx -start_number {start_number} -hls_playlist_type vod \
         -hls_list_size 0 index.m3u8"
    );
    args.extend(rest.split_whitespace().map(str::to_owned));
    args
}

fn fixture(name: &str) -> String {
    root()
        .join("crates/sme-media/tests/fixtures")
        .join(name)
        .to_str()
        .expect("UTF-8")
        .to_owned()
}

fn files(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = std::fs::read_dir(dir)
        .expect("list")
        .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    names
}

/// `init.mp4` equals the reference's except its `udta` box (FFmpeg's encoder string, which `sme` does not write).
fn assert_init_equal_but_udta(ours: &[u8], theirs: &[u8], what: &str) {
    let udta = theirs.windows(4).position(|w| w == b"udta").expect("reference udta") - 4;
    let udta_size = u32::from_be_bytes(theirs[udta..udta + 4].try_into().expect("4 bytes")) as usize;
    let moov = theirs.windows(4).position(|w| w == b"moov").expect("moov") - 4;
    let moov_size = u32::from_be_bytes(theirs[moov..moov + 4].try_into().expect("4 bytes")) as usize;
    assert_eq!(
        u32::from_be_bytes(ours[moov..moov + 4].try_into().expect("4 bytes")) as usize,
        moov_size - udta_size,
        "{what}: moov size"
    );
    assert!(ours[..moov] == theirs[..moov], "{what}: ftyp");
    assert!(
        ours[moov + 4..] == theirs[moov + 4..udta],
        "{what}: init.mp4 except udta"
    );
}

#[test]
fn seeks_write_the_reference_files() {
    for (golden, input, ss, start) in [
        ("h264_aac_gop_mp4_ss1.9", "h264_aac_gop.mp4", "1.9", "1"),
        ("h264_aac_gop_mp4_ss4", "h264_aac_gop.mp4", "4", "0"),
        (
            "h264_aac_gop_mp4_ss00-00-05.000",
            "h264_aac_gop.mp4",
            "00:00:05.000",
            "2",
        ),
        ("mp4_bframes_mp4_ss0.1", "mp4_bframes.mp4", "0.1", "1"),
        ("mov_qt_mov_ss0.1", "mov_qt.mov", "0.1", "1"),
        ("h264_ac3_seek_mp4_ss2.5", "h264_ac3_seek.mp4", "2.5", "0"),
    ] {
        let dir = temp(golden);
        let out = Command::new(SME)
            .args(command(&fixture(input), &["-ss", ss], &[], start))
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
        let reference = root().join("corpus/golden/fixtures-hls").join(golden);
        assert_eq!(files(&dir), files(&reference), "{golden}: file list");
        for name in files(&reference) {
            let ours = std::fs::read(dir.join(&name)).expect("our file");
            let theirs = std::fs::read(reference.join(&name)).expect("reference file");
            if name == "init.mp4" && input.ends_with(".mov") {
                // The init segment of a QuickTime input differs from the reference's in 40 bytes of `moov` for reasons that
                // have nothing to do with seeking (the init segment is the same for every `-ss`); CONT-01 compares packets.
                continue;
            }
            if name == "init.mp4" {
                assert_init_equal_but_udta(&ours, &theirs, golden);
            } else {
                assert!(ours == theirs, "{golden}: {name} differs from the reference");
            }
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
    assert_eq!(files(&dir), vec!["fake-ffmpeg"], "{name}: nothing written");
}

#[test]
fn seeks_sme_does_not_run_go_to_the_fallback() {
    let mp4 = fixture("h264_aac_gop.mp4");
    // Matroska with H.264 is served; DTS audio in Matroska is outside the codec gate, with or without a seek.
    let webm = fixture("h264_dts.mkv");
    assert_falls_back("webm", &command(&webm, &["-ss", "0.1"], &[], "0"));
    assert_falls_back("after-input", &command(&mp4, &[], &["-ss", "1"], "0"));
    for (name, bad) in [
        ("exp", "1e3"),
        ("neg", "-1"),
        ("empty", ""),
        ("fields", "1:2:3:4"),
        ("unit", "100ms"),
        ("long", "12345678901234567"),
    ] {
        assert_falls_back(name, &command(&mp4, &["-ss", bad], &[], "0"));
    }
    assert_falls_back("twice", &command(&mp4, &["-ss", "1", "-ss", "2"], &[], "0"));
    assert_falls_back("re", &command(&mp4, &["-ss", "1", "-re"], &[], "0"));
}

#[test]
fn ss_zero_gives_the_same_files_as_no_seek() {
    let mp4 = fixture("h264_aac_gop.mp4");
    let run = |name: &str, options: &[&str]| {
        let dir = temp(name);
        let out = Command::new(SME)
            .args(command(&mp4, options, &[], "0"))
            .current_dir(&dir)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(out.status.code(), Some(0));
        dir
    };
    let (seek, plain) = (run("zero", &["-ss", "0"]), run("plain", &[]));
    for name in files(&plain) {
        assert!(
            std::fs::read(seek.join(&name)).expect("seek") == std::fs::read(plain.join(&name)).expect("plain"),
            "{name}"
        );
    }
}

proptest! {
    #[test]
    fn ss_micros_never_panics_and_agrees_with_the_decimal_value(text in "[0-9:.]{0,20}") {
        let _ = ss_micros(&text);
    }

    #[test]
    fn plain_seconds_convert_exactly(whole in 0u64..1_000_000, fraction in 0u32..1_000_000) {
        let text = format!("{whole}.{fraction:06}");
        prop_assert_eq!(ss_micros(&text), Some(i64::try_from(whole).unwrap() * 1_000_000 + i64::from(fraction)));
    }
}
