// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Jellyfin's HLS line with the audio re-encoded to AC-3 (`-codec:a:0 ac3 -ac <n> -ab <b>`, video copied), the
//! first transcode `sme` serves itself. Inputs are `sme-media/tests/fixtures/ac3enc/<name>.mp4`; the reference's output
//! is `corpus/golden/fixtures-hls-ac3enc/<case>/`.
//!
//! What equals the reference's: the playlist, `init.mp4` (except `udta`, the encoder tag `sme` does not write) and the
//! `moof` of every segment (every timestamp, duration, size and flag of every packet). The copied video is
//! byte for byte; the encoded audio is compared by decoding both streams with the engine's own decoder (a tolerance, the
//! SNR below): the float decoder is within a few ulp of the reference's, which can move an encoder decision in a
//! frame here and there. The mono case, whose frames all agree, is byte for byte.

#![cfg(unix)]

mod support;

use sme_media::ac3::decoder::{Ac3Decoder, DecoderOptions, Pcm};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");

/// The decoded audio of `sme` against the reference's, in dB; below this the test fails.
const MIN_SNR_DB: f64 = 60.0;

fn root(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("ac3enc-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

/// The generation script's command (`ref()` in `gen-fixtures.sh`) for `input`.
fn line(input: &str, audio: &str, ss: Option<&str>) -> Vec<String> {
    line_of(input, audio, ss, 0)
}

/// [`line`] for the audio stream `index` (`-map 0:a:<index>`).
fn line_of(input: &str, audio: &str, ss: Option<&str>, index: usize) -> Vec<String> {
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

fn run(dir: &Path, args: &[String]) -> std::process::Output {
    Command::new(SME)
        .args(args)
        .current_dir(dir)
        .env_remove("SME_FFMPEG_PATH")
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme")
}

fn input(name: &str) -> String {
    // `mkv_*` fixtures are Matroska, the others MP4.
    let extension = if name.starts_with("mkv_") { "mkv" } else { "mp4" };
    root("crates/sme-media/tests/fixtures/ac3enc")
        .join(format!("{name}.{extension}"))
        .to_str()
        .expect("UTF-8")
        .to_owned()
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

fn be32(b: &[u8], at: usize) -> usize {
    u32::from_be_bytes(b[at..at + 4].try_into().expect("4 bytes")) as usize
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

/// A segment split into its `moof` bytes and the samples of the track `track_id` (the audio is 2).
fn segment_audio(segment: &[u8], track_id: usize) -> (Vec<u8>, Vec<Vec<u8>>) {
    let top = boxes(segment, 0, segment.len());
    let (_, moof_start, moof_end) = *top.iter().find(|b| &b.0 == b"moof").expect("moof");
    let mut samples = Vec::new();
    for (name, start, end) in boxes(segment, moof_start + 8, moof_end) {
        if &name != b"traf" {
            continue;
        }
        let children = boxes(segment, start + 8, end);
        let tfhd = children.iter().find(|b| &b.0 == b"tfhd").expect("tfhd");
        let flags = be32(segment, tfhd.1 + 8) & 0xFF_FFFF;
        if be32(segment, tfhd.1 + 12) != track_id {
            continue;
        }
        let mut at = tfhd.1 + 16;
        if flags & 1 != 0 {
            at += 8;
        }
        if flags & 2 != 0 {
            at += 4;
        }
        if flags & 8 != 0 {
            at += 4;
        }
        let default_size = if flags & 0x10 != 0 { be32(segment, at) } else { 0 };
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
        for _ in 0..count {
            if tflags & 0x100 != 0 {
                at += 4;
            }
            let size = if tflags & 0x200 != 0 {
                at += 4;
                be32(segment, at - 4)
            } else {
                default_size
            };
            if tflags & 0x400 != 0 {
                at += 4;
            }
            if tflags & 0x800 != 0 {
                at += 4;
            }
            samples.push(segment[data..data + size].to_vec());
            data += size;
        }
    }
    (segment[moof_start..moof_end].to_vec(), samples)
}

/// All decoded samples of the frames, one vector per channel.
fn decode(frames: &[Vec<u8>]) -> Vec<Vec<f32>> {
    let mut decoder = Ac3Decoder::new(DecoderOptions::default()).expect("decoder");
    let mut planes: Vec<Vec<f32>> = Vec::new();
    for frame in frames {
        let decoded = decoder.decode(frame).expect("decodes");
        let Pcm::Float(frame_planes) = decoded.frame.expect("a frame").pcm else {
            panic!("float");
        };
        if planes.is_empty() {
            planes = vec![Vec::new(); frame_planes.len()];
        }
        for (plane, new) in planes.iter_mut().zip(frame_planes) {
            plane.extend(new);
        }
    }
    planes
}

fn snr_db(reference: &[Vec<f32>], other: &[Vec<f32>]) -> f64 {
    assert_eq!(reference.len(), other.len(), "channel count");
    let (mut signal, mut noise) = (0.0f64, 0.0f64);
    for (a, b) in reference.iter().zip(other) {
        assert_eq!(a.len(), b.len(), "sample count");
        for (x, y) in a.iter().zip(b) {
            signal += f64::from(*x) * f64::from(*x);
            noise += (f64::from(*x) - f64::from(*y)).powi(2);
        }
    }
    if noise == 0.0 {
        f64::INFINITY
    } else {
        10.0 * (signal / noise).log10()
    }
}

/// Runs `sme` and compares with the golden folder `case`; returns (identical audio frames, frames, SNR).
fn check(case: &str, name: &str, audio: &str, ss: Option<&str>) -> (usize, usize, f64) {
    let dir = temp(case);
    let result = run(&dir, &line(&input(name), audio, ss));
    assert_eq!(
        result.status.code(),
        Some(0),
        "{case}: sme serves it itself: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let golden = root("corpus/golden/fixtures-hls-ac3enc").join(case);
    let read = |base: &Path, f: &str| std::fs::read(base.join(f)).unwrap_or_else(|e| panic!("{f}: {e}"));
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
    let (mut mine, mut theirs) = (Vec::new(), Vec::new());
    for n in 0.. {
        let segment = format!("seg{n}.mp4");
        if !golden.join(&segment).exists() {
            assert!(
                !dir.join(&segment).exists(),
                "{case}: no more segments than the reference"
            );
            break;
        }
        let (a, a_audio) = segment_audio(&read(&dir, &segment), 2);
        let (b, b_audio) = segment_audio(&read(&golden, &segment), 2);
        assert_eq!(a, b, "{case}: {segment} moof (every timestamp, size and flag)");
        mine.extend(a_audio);
        theirs.extend(b_audio);
    }
    let same = mine.iter().zip(&theirs).filter(|(a, b)| a == b).count();
    let snr = snr_db(&decode(&theirs), &decode(&mine));
    eprintln!(
        "{case}: {same} of {} audio frames identical, decoded SNR {snr:.1} dB",
        mine.len()
    );
    std::fs::remove_dir_all(&dir).expect("clean up");
    (same, mine.len(), snr)
}

#[test]
fn sme_serves_stereo_ac3_to_ac3_equal_to_the_reference() {
    let (_, _, snr) = check("stereo", "stereo", "-codec:a:0 ac3 -ac 2 -ab 96000", None);
    assert!(snr >= MIN_SNR_DB, "{snr} dB");
}

#[test]
fn sme_serves_ac3_at_44100_hz_equal_to_the_reference() {
    let (_, _, snr) = check("stereo_441", "stereo_441", "-codec:a:0 ac3 -ac 2 -ab 96000", None);
    assert!(snr >= MIN_SNR_DB, "{snr} dB");
}

#[test]
fn sme_serves_ac3_surround_to_ac3_at_another_bit_rate_equal_to_the_reference() {
    let (_, _, snr) = check("surround", "surround", "-codec:a:0 ac3 -ac 6 -ab 224000", None);
    assert!(snr >= MIN_SNR_DB, "{snr} dB");
}

#[test]
fn sme_serves_eac3_surround_to_ac3_equal_to_the_reference() {
    let (_, _, snr) = check(
        "eac3_surround",
        "eac3_surround",
        "-codec:a:0 ac3 -ac 6 -ab 192000",
        None,
    );
    assert!(snr >= MIN_SNR_DB, "{snr} dB");
}

#[test]
fn sme_cuts_the_audio_at_the_input_seek_like_the_reference() {
    let (_, _, snr) = check("stereo_ss1500", "stereo", "-codec:a:0 ac3 -ac 2 -ab 96000", Some("1.5"));
    assert!(snr >= MIN_SNR_DB, "{snr} dB");
}

#[test]
fn sme_writes_mono_ac3_byte_for_byte_like_the_reference() {
    let (same, frames, snr) = check("mono", "mono", "-codec:a:0 ac3 -ac 1 -ab 64000", None);
    assert_eq!(same, frames, "every frame");
    assert!(snr.is_infinite());
}

/// Runs `sme` and compares every file with the golden folder made by the reference without its SIMD code
/// (`-cpuflags 0`): the Rust decoder and encoder reproduce the scalar float code exactly, so all segments are equal.
fn check_scalar(case: &str, name: &str, audio: &str, ss: Option<&str>) {
    check_scalar_of(case, name, audio, ss, 0);
}

/// [`check_scalar`] for the audio stream `index`.
fn check_scalar_of(case: &str, name: &str, audio: &str, ss: Option<&str>, index: usize) {
    let dir = temp(case);
    let result = run(&dir, &line_of(&input(name), audio, ss, index));
    assert_eq!(
        result.status.code(),
        Some(0),
        "{case}: {}",
        String::from_utf8_lossy(&result.stderr)
    );
    let golden = root("corpus/golden/fixtures-hls-ac3enc").join(case);
    let mut compared = 0;
    for entry in std::fs::read_dir(&golden).expect("golden") {
        let name = entry.expect("entry").file_name();
        let (mine, theirs) = (std::fs::read(dir.join(&name)), std::fs::read(golden.join(&name)));
        if name == "init.mp4" {
            assert_eq!(
                mine.map(without_udta).ok(),
                theirs.map(without_udta).ok(),
                "{case}: init.mp4"
            );
        } else {
            assert!(mine.ok() == theirs.ok(), "{case}: {name:?} differs from the reference");
        }
        compared += 1;
    }
    assert!(compared >= 4, "{case}: playlist, init and segments");
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_surround() {
    check_scalar("surround_scalar", "surround", "-codec:a:0 ac3 -ac 6 -ab 224000", None);
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_after_a_seek() {
    check_scalar(
        "stereo_ss1500_scalar",
        "stereo",
        "-codec:a:0 ac3 -ac 2 -ab 96000",
        Some("1.5"),
    );
}

const DOWNMIX: &str = "-codec:a:0 ac3 -ac 2 -ab 192000";

#[test]
fn sme_serves_the_51_to_stereo_downmix_equal_to_the_reference() {
    // Libswresample's 5.1 to stereo rematrix with the frame's mix levels, then the AC-3 encoder.
    let (_, _, snr) = check("down_surround", "surround", DOWNMIX, None);
    assert!(snr >= MIN_SNR_DB, "{snr} dB");
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_the_51_downmix() {
    check_scalar("down_surround_scalar", "surround", DOWNMIX, None);
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_the_downmix_after_a_seek() {
    check_scalar("down_ss500_scalar", "surround", DOWNMIX, Some("0.5"));
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_the_eac3_downmix() {
    check_scalar(
        "down_eac3_scalar",
        "eac3_surround",
        "-codec:a:0 ac3 -ac 2 -ab 128000",
        None,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_with_other_mix_levels() {
    // The stream says centre -6 dB and surround -inf; the matrix follows the metadata.
    check_scalar(
        "down_mix_scalar",
        "surround_mix",
        "-codec:a:0 ac3 -ac 2 -ab 96000",
        None,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_a_loud_downmix() {
    // The mix sums to more than full scale: nothing normalises it, the encoder takes what it gets.
    check_scalar("down_loud_scalar", "surround_loud", DOWNMIX, None);
}

const DOWN_MKV: &str = "-codec:a:0 ac3 -ac 2 -ab 192000";

// The same lines on Matroska input.

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_matroska_ac3() {
    check_scalar(
        "mkv_surround_scalar",
        "mkv_surround",
        "-codec:a:0 ac3 -ac 6 -ab 224000",
        None,
    );
    check_scalar(
        "mkv_stereo_scalar",
        "mkv_stereo",
        "-codec:a:0 ac3 -ac 2 -ab 96000",
        None,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_the_matroska_downmix() {
    check_scalar("mkv_down_scalar", "mkv_surround", DOWN_MKV, None);
    check_scalar(
        "mkv_down_eac3_scalar",
        "mkv_eac3_surround",
        "-codec:a:0 ac3 -ac 2 -ab 128000",
        None,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_on_matroska_after_a_seek() {
    check_scalar("mkv_down_ss500_scalar", "mkv_surround", DOWN_MKV, Some("0.5"));
}

#[test]
fn sme_follows_the_reference_across_the_tick_jumps_of_matroska_at_44100_hz() {
    // A millisecond clock cannot hold 44.1 kHz frames: the decoder's `av_rescale_delta` moves the times by a few samples.
    check_scalar("mkv_down_441_scalar", "mkv_surround_441", DOWN_MKV, None);
}

#[test]
fn sme_serves_the_second_matroska_audio_track() {
    check_scalar_of(
        "mkv_a1_vol2_scalar",
        "mkv_two_audio",
        "-codec:a:0 ac3 -ac 2 -ab 192000 -af volume=2",
        None,
        1,
    );
}

#[test]
fn sme_matches_the_reference_with_simd_on_the_matroska_downmix_within_the_snr() {
    let (_, _, snr) = check("mkv_down", "mkv_surround", DOWN_MKV, None);
    assert!(snr >= MIN_SNR_DB, "{snr} dB");
}

// Jellyfin's downmix boost `-af volume=<n>`.

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_with_the_volume_boost() {
    check_scalar(
        "mkv_vol2_scalar",
        "mkv_surround",
        "-codec:a:0 ac3 -ac 2 -ab 192000 -af volume=2",
        None,
    );
    check_scalar(
        "mkv_vol2_loud_scalar",
        "mkv_surround_loud",
        "-codec:a:0 ac3 -ac 2 -ab 192000 -af volume=2",
        None,
    );
}

#[test]
fn sme_equals_the_reference_without_simd_byte_for_byte_with_a_gain_that_is_not_a_power_of_two() {
    check_scalar(
        "mkv_vol15_scalar",
        "mkv_surround",
        "-codec:a:0 ac3 -ac 6 -ab 224000 -af volume=1.5",
        None,
    );
}

/// A fake `ffmpeg` for the fallback: prints a marker and writes nothing.
fn fake_fallback(dir: &Path) -> PathBuf {
    let fake = dir.join("ffmpeg");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    fake
}

#[test]
fn sme_hands_every_other_shape_to_the_fallback_before_writing_a_file() {
    let dir = temp("fallback");
    let fake = fake_fallback(&dir);
    // (name, input, audio options): a channel conversion, a resample, a filter, an unmatched option, no bit rate,
    // a rate AC-3 does not take, Matroska-free inputs of other audio codecs are covered by the route tests.
    let cases = [
        (
            "downmix with a filter",
            "surround",
            "-codec:a:0 ac3 -ac 2 -ab 96000 -af volume=2dB",
        ),
        (
            "downmix to an unsupported rate",
            "surround",
            "-codec:a:0 ac3 -ac 2 -ab 96000 -ar 11025",
        ),
        ("upmix", "stereo", "-codec:a:0 ac3 -ac 6 -ab 224000"),
        ("unsupported rate", "stereo", "-codec:a:0 ac3 -ac 2 -ab 96000 -ar 11025"),
        (
            "filter",
            "stereo",
            "-codec:a:0 ac3 -ac 2 -ab 96000 -af volume=2,aresample=44100",
        ),
        (
            "a volume expression",
            "stereo",
            "-codec:a:0 ac3 -ac 2 -ab 96000 -af volume=1+1",
        ),
        ("three channels", "stereo", "-codec:a:0 ac3 -ac 3 -ab 96000"),
        ("no bit rate", "stereo", "-codec:a:0 ac3 -ac 2"),
        ("no channels", "stereo", "-codec:a:0 ac3 -ab 96000"),
        ("eac3 above the HLS cap", "stereo", "-codec:a:0 eac3 -ac 2 -ab 640001"),
        ("copy with -ab", "stereo", "-codec:a:0 copy -ab 96000"),
    ];
    for (what, name, audio) in cases {
        let work = dir.join(what.replace(' ', "-"));
        std::fs::create_dir_all(&work).expect("work");
        let result = Command::new(SME)
            .args(line(&input(name), audio, None))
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
