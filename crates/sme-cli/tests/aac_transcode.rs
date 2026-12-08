// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Jellyfin's HLS line with the audio re-encoded to AAC (`-codec:a:0 aac -ac <n> -ab <b>`, video copied), from
//! the AC-3 and E-AC-3 inputs of the AC-3 transcode tests (`sme-media/tests/fixtures/ac3enc/`). The reference's
//! output is `corpus/golden/fixtures-hls-aacenc/<case>/`.
//!
//! Cases ending in `_scalar` were made by the reference without its SIMD code (`-cpuflags 0`): the Rust decoder, mix
//! and encoder reproduce its C code exactly, so every file is equal (`init.mp4` without `udta`, the encoder tag `sme`
//! does not write). The other cases were made with its SIMD code, whose float rounding differs: the playlist, `init.mp4`,
//! the copied video and every audio packet's time and duration are equal; the encoded bytes are compared by SNR in the
//! spike (decoded by the reference: the same gap as the reference's own scalar build), since
//! the engine has no AAC decoder yet.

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
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("aacenc-{}-{name}", std::process::id()));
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
    root("crates/sme-media/tests/fixtures/ac3enc")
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
    root("corpus/golden/fixtures-hls-aacenc").join(case)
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
fn sme_equals_the_reference_without_simd_byte_for_byte_on_stereo() {
    check_scalar(
        "stereo_scalar",
        "stereo.mp4",
        "-codec:a:0 aac -ac 2 -ab 256000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_at_44100_hz() {
    check_scalar(
        "stereo_441_scalar",
        "stereo_441.mp4",
        "-codec:a:0 aac -ac 2 -ab 192000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_mono() {
    check_scalar("mono_scalar", "mono.mp4", "-codec:a:0 aac -ac 1 -ab 128000", None, 0);
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_surround_as_back_channels() {
    check_scalar(
        "surround_scalar",
        "surround.mp4",
        "-codec:a:0 aac -ac 6 -ab 640000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_the_51_downmix() {
    check_scalar(
        "down_scalar",
        "surround.mp4",
        "-codec:a:0 aac -ac 2 -ab 256000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_with_other_mix_levels() {
    check_scalar(
        "down_mix_scalar",
        "surround_mix.mp4",
        "-codec:a:0 aac -ac 2 -ab 192000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_the_eac3_downmix() {
    check_scalar(
        "eac3_down_scalar",
        "eac3_surround.mp4",
        "-codec:a:0 aac -ac 2 -ab 256000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_after_a_seek() {
    check_scalar(
        "stereo_ss1500_scalar",
        "stereo.mp4",
        "-codec:a:0 aac -ac 2 -ab 256000",
        Some("1.5"),
        0,
    );
}

#[test]
fn sme_takes_the_aac_low_profile() {
    check_scalar(
        "profile_scalar",
        "stereo.mp4",
        "-codec:a:0 aac -profile:a aac_low -ac 2 -ab 256000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_with_the_volume_boost() {
    check_scalar(
        "vol2_scalar",
        "surround_loud.mp4",
        "-codec:a:0 aac -ac 2 -ab 256000 -af volume=2",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_matroska() {
    check_scalar(
        "mkv_stereo_scalar",
        "mkv_stereo.mkv",
        "-codec:a:0 aac -ac 2 -ab 256000",
        None,
        0,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_the_matroska_downmix() {
    check_scalar(
        "mkv_down_scalar",
        "mkv_surround.mkv",
        "-codec:a:0 aac -ac 2 -ab 256000",
        None,
        0,
    );
}

#[test]
fn sme_follows_the_reference_across_the_tick_jumps_of_matroska_at_44100_hz() {
    check_scalar(
        "mkv_surround_441_scalar",
        "mkv_surround_441.mkv",
        "-codec:a:0 aac -ac 6 -ab 384000",
        None,
        0,
    );
}

#[test]
fn sme_encodes_the_second_matroska_audio_track() {
    check_scalar(
        "mkv_a1_scalar",
        "mkv_two_audio.mkv",
        "-codec:a:0 aac -ac 2 -ab 192000",
        None,
        1,
    );
}

#[test]
fn sme_matches_the_simd_reference_in_everything_but_the_encoded_bytes_on_stereo() {
    check_simd("stereo", "stereo.mp4", "-codec:a:0 aac -ac 2 -ab 256000");
}

#[test]
fn sme_matches_the_simd_reference_in_everything_but_the_encoded_bytes_on_surround() {
    check_simd("surround", "surround.mp4", "-codec:a:0 aac -ac 6 -ab 640000");
}

#[test]
fn sme_hands_every_other_aac_shape_to_the_fallback_before_writing_a_file() {
    let dir = temp("fallback");
    let fake = dir.join("fallback.sh");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    let cases = [
        (
            "unsupported rate",
            "stereo.mp4",
            "-codec:a:0 aac -ac 2 -ab 256000 -ar 12345",
        ),
        ("upmix", "stereo.mp4", "-codec:a:0 aac -ac 6 -ab 384000"),
        ("three channels", "stereo.mp4", "-codec:a:0 aac -ac 3 -ab 256000"),
        ("no bit rate", "stereo.mp4", "-codec:a:0 aac -ac 2"),
        ("no channels", "stereo.mp4", "-codec:a:0 aac -ab 256000"),
        (
            "another profile",
            "stereo.mp4",
            "-codec:a:0 aac -profile:a aac_he -ac 2 -ab 64000",
        ),
        (
            "profile without aac",
            "stereo.mp4",
            "-codec:a:0 ac3 -profile:a aac_low -ac 2 -ab 192000",
        ),
        (
            "a quality instead of a rate",
            "stereo.mp4",
            "-codec:a:0 aac -ac 2 -q:a 2",
        ),
        (
            "another aac coder",
            "stereo.mp4",
            "-codec:a:0 aac -aac_coder fast -ac 2 -ab 256000",
        ),
        (
            "a volume with a unit",
            "surround.mp4",
            "-codec:a:0 aac -ac 2 -ab 256000 -af volume=2dB",
        ),
        ("libfdk", "stereo.mp4", "-codec:a:0 libfdk_aac -ac 2 -ab 256000"),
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
