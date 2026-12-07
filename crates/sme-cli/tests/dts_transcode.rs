// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Jellyfin's HLS line with DTS audio in Matroska decoded and re-encoded to AC-3 or AAC (`-codec:a:0 ac3|aac -ac <n>
//! -ab <b>`, video copied). Inputs are `sme-media/tests/fixtures/dtsenc/` (the reference's `dca` encoder, and synthetic core
//! streams made by a script that use every coding tool the encoder does not); the reference's output is
//! `corpus/golden/fixtures-hls-dtsenc/<case>/`.
//!
//! Cases ending in `_scalar` were made by the reference without its SIMD code (`-cpuflags 0`): the Rust DTS decoder, mix and
//! encoders reproduce its C code exactly, so every file is equal (`init.mp4` without `udta`). The `_simd` cases were made
//! with its SIMD code, whose float rounding differs: everything but the encoded bytes is equal.

#![cfg(unix)]

mod support;

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn root(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("dtsenc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

/// The generation script's command (`ref()` in `gen-fixtures.sh`) for `input` and the audio stream `index`.
fn line(input: &str, audio: &str, ss: Option<&str>, index: usize) -> Vec<String> {
    let mut args: Vec<String> = vec!["-nostdin".into()];
    if let Some(ss) = ss {
        args.extend(["-ss".into(), ss.into()]);
    }
    let rest = format!(
        "-i {input} -map_metadata -1 -map_chapters -1 -threads 0 -map 0:v:0 -map 0:a:{index} -codec:v:0 copy {audio} -copyts \
         -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 1 \
         -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 -hls_segment_filename seg%d.mp4 \
         -hls_playlist_type vod -hls_list_size 0 -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8"
    );
    args.extend(rest.split_whitespace().map(str::to_owned));
    args
}

fn input(file: &str) -> String {
    root("crates/sme-media/tests/fixtures/dtsenc")
        .join(file)
        .to_str()
        .expect("UTF-8")
        .to_owned()
}

/// Runs `sme` itself (no fallback configured) in a fresh folder and returns it.
fn serve(case: &str, file: &str, audio: &str, ss: Option<&str>, index: usize) -> PathBuf {
    let dir = temp(case);
    let result = Command::new(SME)
        .args(line(&input(file), audio, ss, index))
        .current_dir(&dir)
        .env_remove("SME_FFMPEG_PATH")
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(
        result.status.code(),
        Some(0),
        "{case}: sme serves it itself: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    dir
}

fn golden(case: &str) -> PathBuf {
    root("corpus/golden/fixtures-hls-dtsenc").join(case)
}

/// `init.mp4` without its `udta` box and with the `moov` size zeroed, so the two files compare.
fn without_udta(mut bytes: Vec<u8>) -> Vec<u8> {
    let find = |bytes: &[u8], name: &[u8; 4]| bytes.windows(4).position(|w| w == name);
    if let Some(at) = find(&bytes, b"udta").and_then(|p| p.checked_sub(4)) {
        bytes.truncate(at);
    }
    if let Some(at) = find(&bytes, b"moov").and_then(|p| p.checked_sub(4)) {
        bytes[at..at + 4].fill(0);
    }
    bytes
}

fn read(dir: &Path, file: &str) -> Vec<u8> {
    std::fs::read(dir.join(file)).unwrap_or_else(|e| panic!("{}: {e}", dir.join(file).display()))
}

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().expect("4 bytes")) as usize
}

fn be64(b: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(b[at..at + 8].try_into().expect("8 bytes"))
}

/// The child boxes of `b[from..to]` as (name, start, end).
fn boxes(b: &[u8], from: usize, to: usize) -> Vec<([u8; 4], usize, usize)> {
    let mut out = Vec::new();
    let mut at = from;
    while at + 8 <= to {
        let size = be32(b, at);
        assert!(size >= 8 && at + size <= to, "a box inside its parent");
        out.push((b[at + 4..at + 8].try_into().expect("name"), at, at + size));
        at += size;
    }
    out
}

/// One track of a segment: its `tfdt` time, each sample's duration and each sample's bytes.
type Track = (u64, Vec<usize>, Vec<Vec<u8>>);

/// The track `track_id` of a segment (the video is 1, the audio 2).
fn segment_track(segment: &[u8], track_id: usize) -> Track {
    let top = boxes(segment, 0, segment.len());
    let (_, moof_start, moof_end) = *top.iter().find(|b| &b.0 == b"moof").expect("moof");
    for (name, start, end) in boxes(segment, moof_start + 8, moof_end) {
        if &name != b"traf" {
            continue;
        }
        let children = boxes(segment, start + 8, end);
        let tfhd = children.iter().find(|b| &b.0 == b"tfhd").expect("tfhd");
        if be32(segment, tfhd.1 + 12) != track_id {
            continue;
        }
        let flags = be32(segment, tfhd.1 + 8) & 0xFF_FFFF;
        let mut at = tfhd.1 + 16;
        for (bit, size) in [(1, 8), (2, 4)] {
            if flags & bit != 0 {
                at += size;
            }
        }
        let default_duration = if flags & 8 != 0 {
            at += 4;
            be32(segment, at - 4)
        } else {
            0
        };
        let default_size = if flags & 0x10 != 0 { be32(segment, at) } else { 0 };
        let tfdt = children.iter().find(|b| &b.0 == b"tfdt").expect("tfdt");
        let time = if segment[tfdt.1 + 8] == 1 {
            be64(segment, tfdt.1 + 12)
        } else {
            be32(segment, tfdt.1 + 12) as u64
        };
        let trun = children.iter().find(|b| &b.0 == b"trun").expect("trun");
        let tflags = be32(segment, trun.1 + 8) & 0xFF_FFFF;
        let count = be32(segment, trun.1 + 12);
        let mut at = trun.1 + 16;
        let mut data = moof_start;
        if tflags & 1 != 0 {
            data = moof_start + be32(segment, at);
            at += 4;
        }
        if tflags & 4 != 0 {
            at += 4;
        }
        let (mut durations, mut samples) = (Vec::new(), Vec::new());
        for _ in 0..count {
            let mut field = |bit: usize, default: usize| {
                if tflags & bit != 0 {
                    at += 4;
                    be32(segment, at - 4)
                } else {
                    default
                }
            };
            let duration = field(0x100, default_duration);
            let size = field(0x200, default_size);
            field(0x400, 0);
            field(0x800, 0);
            durations.push(duration);
            samples.push(segment[data..data + size].to_vec());
            data += size;
        }
        return (time, durations, samples);
    }
    panic!("no track {track_id}");
}

/// The reference made `case` without SIMD: every file equal (`init.mp4` without `udta`).
fn check_scalar(case: &str, file: &str, audio: &str, ss: Option<&str>, index: usize) {
    let dir = serve(case, file, audio, ss, index);
    let golden = golden(case);
    let mut compared = 0;
    for entry in std::fs::read_dir(&golden).expect("golden") {
        let name = entry.expect("entry").file_name();
        let name = name.to_str().expect("UTF-8");
        if name == "init.mp4" {
            assert_eq!(
                without_udta(read(&dir, name)),
                without_udta(read(&golden, name)),
                "{case}: init.mp4"
            );
        } else {
            assert!(
                read(&dir, name) == read(&golden, name),
                "{case}: {name} differs from the reference"
            );
        }
        compared += 1;
    }
    assert!(compared >= 4, "{case}: playlist, init and segments");
    let mine = std::fs::read_dir(&dir).expect("output").count();
    assert_eq!(mine, compared, "{case}: as many files as the reference");
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// The reference made `case` with its SIMD code: everything but the encoded audio bytes equal.
fn check_simd(case: &str, file: &str, audio: &str) {
    let dir = serve(case, file, audio, None, 0);
    let golden = golden(case);
    assert_eq!(
        read(&dir, "index.m3u8"),
        read(&golden, "index.m3u8"),
        "{case}: playlist"
    );
    assert_eq!(
        without_udta(read(&dir, "init.mp4")),
        without_udta(read(&golden, "init.mp4")),
        "{case}: init.mp4"
    );
    let mut differing = 0;
    for n in 0.. {
        let segment = format!("seg{n}.mp4");
        if !golden.join(&segment).exists() {
            assert!(
                !dir.join(&segment).exists(),
                "{case}: no more segments than the reference"
            );
            assert!(n >= 2, "{case}: segments compared");
            break;
        }
        let (mine, theirs) = (read(&dir, &segment), read(&golden, &segment));
        assert_eq!(
            segment_track(&mine, 1),
            segment_track(&theirs, 1),
            "{case}: {segment} video"
        );
        let (my_time, my_durations, my_frames) = segment_track(&mine, 2);
        let (their_time, their_durations, their_frames) = segment_track(&theirs, 2);
        assert_eq!(
            (my_time, &my_durations),
            (their_time, &their_durations),
            "{case}: {segment} audio times"
        );
        differing += my_frames.iter().zip(&their_frames).filter(|(a, b)| a != b).count();
    }
    eprintln!("{case}: {differing} audio frames differ from the SIMD reference (compared by SNR in the spike)");
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_stereo() {
    check_scalar(
        "st_scalar",
        "dts_stereo.mkv",
        "-codec:a:0 ac3 -ac 2 -ab 192000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_stereo_at_44100_hz() {
    check_scalar(
        "st441_scalar",
        "dts_stereo_441.mkv",
        "-codec:a:0 ac3 -ac 2 -ab 192000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_surround() {
    check_scalar(
        "s51_6_scalar",
        "dts_surround.mkv",
        "-codec:a:0 ac3 -ac 6 -ab 448000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_the_dts_51_downmix() {
    check_scalar(
        "s51_2_scalar",
        "dts_surround.mkv",
        "-codec:a:0 ac3 -ac 2 -ab 192000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_surround_at_44100_hz() {
    check_scalar(
        "s51_441_6_scalar",
        "dts_surround_441.mkv",
        "-codec:a:0 ac3 -ac 6 -ab 448000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_the_dts_downmix_at_44100_hz() {
    check_scalar(
        "s51_441_2_scalar",
        "dts_surround_441.mkv",
        "-codec:a:0 ac3 -ac 2 -ab 192000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_mono() {
    check_scalar("mono_scalar", "dts_mono.mkv", "-codec:a:0 ac3 -ac 1 -ab 96000", None, 0);
}

#[test]
fn sme_equals_the_reference_without_simd_after_a_seek_in_dts_stereo() {
    check_scalar(
        "st_ss_scalar",
        "dts_stereo.mkv",
        "-codec:a:0 ac3 -ac 2 -ab 192000",
        Some("0.7"),
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_after_a_seek_in_dts_surround() {
    check_scalar(
        "s51_ss_scalar",
        "dts_surround.mkv",
        "-codec:a:0 ac3 -ac 6 -ab 448000",
        Some("0.36"),
        0,
    );
}

#[test]
fn sme_encodes_the_second_dts_audio_track() {
    check_scalar(
        "a1_scalar",
        "dts_two_audio.mkv",
        "-codec:a:0 ac3 -ac 1 -ab 96000",
        None,
        1,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_with_the_volume_boost_on_dts() {
    check_scalar(
        "vol2_scalar",
        "dts_surround.mkv",
        "-codec:a:0 ac3 -ac 2 -ab 192000 -af volume=2",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_stereo_to_aac() {
    check_scalar(
        "aac_st_scalar",
        "dts_stereo.mkv",
        "-codec:a:0 aac -ac 2 -ab 256000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_the_dts_downmix_to_aac() {
    check_scalar(
        "aac_s51_2_scalar",
        "dts_surround.mkv",
        "-codec:a:0 aac -ac 2 -ab 192000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_to_aac_at_44100_hz() {
    check_scalar(
        "aac_441_scalar",
        "dts_stereo_441.mkv",
        "-codec:a:0 aac -ac 2 -ab 256000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_mono_to_aac() {
    check_scalar(
        "aac_mono_scalar",
        "dts_mono.mkv",
        "-codec:a:0 aac -ac 1 -ab 96000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_a_core_using_every_coding_tool() {
    check_scalar(
        "x_all51_scalar",
        "dts_x_all51.mkv",
        "-codec:a:0 ac3 -ac 6 -ab 448000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_short_dts_frames() {
    check_scalar(
        "x_blocks8_scalar",
        "dts_x_blocks8.mkv",
        "-codec:a:0 ac3 -ac 6 -ab 448000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_the_128_times_lfe() {
    check_scalar(
        "x_lfe128_scalar",
        "dts_x_lfe128.mkv",
        "-codec:a:0 ac3 -ac 6 -ab 448000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_crc_drc_and_sync_words() {
    check_scalar(
        "x_crc_scalar",
        "dts_x_crc_drc_sync.mkv",
        "-codec:a:0 ac3 -ac 2 -ab 192000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_on_dts_surround_to_six_channel_aac() {
    check_scalar(
        "aac_s51_6_scalar",
        "dts_surround.mkv",
        "-codec:a:0 aac -ac 6 -ab 384000",
        None,
        0,
    );
}

#[test]
fn sme_matches_the_simd_reference_in_everything_but_the_encoded_bytes_on_dts_stereo() {
    check_simd("st_simd", "dts_stereo.mkv", "-codec:a:0 ac3 -ac 2 -ab 192000");
}

#[test]
fn sme_matches_the_simd_reference_in_everything_but_the_encoded_bytes_on_the_dts_downmix() {
    check_simd("s51_2_simd", "dts_surround.mkv", "-codec:a:0 ac3 -ac 2 -ab 192000");
}

#[test]
fn sme_hands_every_dts_shape_it_does_not_decode_to_the_fallback_before_writing_a_file() {
    let dir = temp("fallback");
    let fake = dir.join("fallback.sh");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    let cases = [
        (
            "extension sub-stream",
            "dts_u_exss.mkv",
            "-codec:a:0 ac3 -ac 6 -ab 448000",
        ),
        ("core extension", "dts_u_ext.mkv", "-codec:a:0 ac3 -ac 6 -ab 448000"),
        ("96 kHz", "dts_u_96k.mkv", "-codec:a:0 ac3 -ac 6 -ab 448000"),
        ("little endian", "dts_u_le.mkv", "-codec:a:0 ac3 -ac 6 -ab 448000"),
        ("upmix", "dts_stereo.mkv", "-codec:a:0 ac3 -ac 6 -ab 448000"),
    ];
    for (what, file, audio) in cases {
        let work = dir.join(what.replace(' ', "-"));
        std::fs::create_dir_all(&work).expect("work");
        let result = Command::new(SME)
            .args(line(&input(file), audio, None, 0))
            .current_dir(&work)
            .env("SME_FFMPEG_PATH", &fake)
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(String::from_utf8_lossy(&result.stdout).trim(), "fallback-ran", "{what}");
        assert!(!work.join("index.m3u8").exists(), "{what}: nothing written");
        assert!(!work.join("init.mp4").exists(), "{what}: nothing written");
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}
