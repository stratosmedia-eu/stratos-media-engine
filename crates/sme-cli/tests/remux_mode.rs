// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! CLI-04: Jellyfin's direct-stream HLS command (R1.3 §6) run by the engine for exact matches, with the
//! output compared to the reference build's (`crates/sme-media/tests/fixtures/hls/<set>/`), and everything else
//! sent to the fallback before any output file exists.

use sme_cli::args::{Program, parse};
use sme_cli::remux_mode::{plan, prepare};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use support::Locked;

mod support;

const SME: &str = env!("CARGO_BIN_EXE_sme");

/// Jellyfin's direct-stream command (the route tests' `REMUX`) for `input`.
fn jellyfin(input: &str) -> Vec<String> {
    format!(
        "-nostdin -i {input} -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy \
         -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
         -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 \
         -hls_segment_filename seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 \
         -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

fn planned(args: &[String]) -> Result<sme_cli::remux_mode::RemuxPlan, &'static str> {
    plan(&parse(Program::Ffmpeg, args).expect("parses"))
}

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures")
}

#[test]
fn plan_maps_the_jellyfin_command_onto_the_run_settings() {
    let p = planned(&jellyfin("in.mp4")).expect("an exact match");
    assert_eq!(p.input, sme_cli::input::Location::File("in.mp4".into()));
    assert_eq!(p.playlist, "index.m3u8");
    assert_eq!(p.config.hls_time_us, 6_000_000);
    assert_eq!(p.config.start_number, 0);
    assert_eq!(
        (p.config.init_name.as_str(), p.config.segment_pattern.as_str()),
        ("init.mp4", "seg%d.mp4")
    );
}

#[test]
fn matroska_video_compressor_name_follows_the_metadata_mapping() {
    let input = fixtures().join("h264_aac.mkv");
    let mut args = jellyfin(input.to_str().expect("UTF-8"));
    let dropped = planned(&args).expect("planned with metadata discarded");
    let mapping = args
        .iter()
        .position(|arg| arg == "-map_metadata")
        .expect("metadata option");
    args.drain(mapping..mapping + 2);
    let retained = planned(&args).expect("planned with metadata retained");

    let tag = b"Lavc62.28.103 libx264";
    let mut expected = [0; 32];
    expected[0] = u8::try_from(tag.len()).expect("tag length");
    expected[1..1 + tag.len()].copy_from_slice(tag);
    for (plan, expected) in [(dropped, [0; 32]), (retained, expected)] {
        let prepared = prepare(plan.selection()).expect("native Matroska remux");
        let entry = &prepared.tracks.first().expect("video track").init.sample_entry;
        assert_eq!(entry.get(4..8), Some(b"avc1".as_slice()));
        assert_eq!(entry.get(50..82), Some(expected.as_slice()));
    }
}

#[test]
fn plan_reads_an_input_seek_in_microseconds() {
    let seek = |ss: &str| {
        let line = jellyfin("in.mp4")
            .join(" ")
            .replace("-nostdin -i", &format!("-nostdin -ss {ss} -i"));
        planned(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>()).map(|p| p.start_us)
    };
    assert_eq!(seek("10"), Ok(Some(10_000_000)));
    assert_eq!(seek("00:00:01.500"), Ok(Some(1_500_000)));
    assert_eq!(planned(&jellyfin("in.mp4")).map(|p| p.start_us), Ok(None));
}

#[test]
fn plan_accepts_the_hvc1_tag_on_the_first_video_stream() {
    for tag in ["-tag:v:0 hvc1", "-tag:v hvc1"] {
        let args: Vec<String> = jellyfin("in.mp4")
            .join(" ")
            .replace("-codec:v:0 copy", &format!("-codec:v:0 copy {tag}"))
            .split_whitespace()
            .map(str::to_owned)
            .collect();
        assert!(planned(&args).expect("planned").tag_hvc1, "{tag}");
    }
}

#[test]
fn plan_refuses_what_the_engine_cannot_reproduce() {
    assert!(planned(&jellyfin("in.ts")).is_ok());
    let replace = |from: &str, to: &str| -> Vec<String> {
        jellyfin("in.mp4")
            .join(" ")
            .replace(from, to)
            .split_whitespace()
            .map(str::to_owned)
            .collect()
    };
    for (case, args) in [
        ("seek form", replace("-nostdin -i", "-nostdin -ss 1e3 -i")),
        ("no -y", replace(" -y ", " ")),
        ("dvh1 tag", replace("-codec:v:0 copy", "-codec:v:0 copy -tag:v:0 dvh1")),
        (
            "hvc1 on audio",
            replace("-codec:v:0 copy", "-codec:v:0 copy -tag:a:0 hvc1"),
        ),
        (
            "base URL",
            replace("-hls_list_size 0", "-hls_list_size 0 -hls_base_url http://h/"),
        ),
        ("no copyts", replace("-copyts ", "")),
        ("pattern without %d", replace("seg%d.mp4", "seg.mp4")),
        (
            "init in a folder",
            replace("-hls_fmp4_init_filename init.mp4", "-hls_fmp4_init_filename d/init.mp4"),
        ),
    ] {
        assert!(planned(&args).is_err(), "{case}");
    }
}

fn temp(name: &str) -> PathBuf {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("remux-mode-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    dir
}

#[test]
fn sme_runs_the_direct_stream_command_itself_and_writes_the_reference_output() {
    for (file, set) in [
        ("h264_aac.mp4", "h264_aac_mp4"),
        ("mp4_bframes.mp4", "mp4_bframes_mp4"),
        ("h264_aac.mkv", "h264_aac_mkv"),
        ("mkv_multi.mkv", "mkv_multi_mkv"),
        // QuickTime entries and a source without `btrt`: the reference rewrites the sample entries.
        ("mov_qt.mov", "mov_qt_mov"),
        ("h264_aac_fmp4.mp4", "h264_aac_fmp4"),
    ] {
        let dir = temp(set);
        let input = fixtures().join(file);
        // No SME_FFMPEG_PATH: the engine must run it, or `sme` would fail closed with exit 125.
        let out = Command::new(SME)
            .args(jellyfin(input.to_str().expect("UTF-8")))
            .current_dir(&dir)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{file}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let reference = fixtures().join("hls").join(set);
        for name in ["seg0.mp4", "index.m3u8"] {
            assert!(
                std::fs::read(dir.join(name)).ok() == std::fs::read(reference.join(name)).ok(),
                "{file}: {name} differs from the reference"
            );
        }
        // `init.mp4` equals the reference byte for byte except its `udta` box (FFmpeg's encoder string, which `sme` does not
        // write): the `moov` size is the reference's minus the `udta` size, everything else is equal.
        let ours = std::fs::read(dir.join("init.mp4")).expect("init segment");
        let theirs = std::fs::read(reference.join("init.mp4")).expect("reference init segment");
        let udta = theirs.windows(4).position(|w| w == b"udta").expect("reference udta") - 4;
        let udta_size = u32::from_be_bytes(theirs[udta..udta + 4].try_into().expect("4 bytes")) as usize;
        assert_eq!(udta + udta_size, theirs.len(), "{file}: udta is the last box");
        let moov = theirs.windows(4).position(|w| w == b"moov").expect("moov") - 4;
        let moov_size = u32::from_be_bytes(theirs[moov..moov + 4].try_into().expect("4 bytes")) as usize;
        assert_eq!(
            u32::from_be_bytes(ours[moov..moov + 4].try_into().expect("4 bytes")) as usize,
            moov_size - udta_size,
            "{file}: moov size"
        );
        assert_eq!(ours[..moov], theirs[..moov], "{file}: ftyp");
        assert_eq!(ours[moov + 4..], theirs[moov + 4..udta], "{file}: init.mp4 except udta");
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}

#[test]
fn sme_serves_the_command_with_jellyfins_global_and_input_options_and_writes_the_same_files() {
    let input = fixtures().join("h264_aac.mp4");
    let input = input.to_str().expect("UTF-8");
    let plain = temp("options-plain");
    let run = |dir: &Path, args: Vec<String>| {
        Command::new(SME)
            .args(args)
            .current_dir(dir)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme")
    };
    assert_eq!(run(&plain, jellyfin(input)).status.code(), Some(0));
    let with = temp("options-with");
    let line = jellyfin(input).join(" ").replace(
        "-nostdin -i",
        "-hide_banner -nostats -loglevel error -nostdin -analyzeduration 200M -probesize 1G -fflags +genpts -i",
    );
    let out = run(&with, line.split_whitespace().map(str::to_owned).collect());
    assert_eq!(out.status.code(), Some(0), "{}", String::from_utf8_lossy(&out.stderr));
    // `sme` prints nothing on stderr when it serves (FFmpeg would print its banner and progress lines).
    assert!(out.stderr.is_empty() && out.stdout.is_empty());
    for name in ["init.mp4", "seg0.mp4", "index.m3u8"] {
        assert_eq!(
            std::fs::read(plain.join(name)).expect("plain"),
            std::fs::read(with.join(name)).expect("with options"),
            "{name} differs with the options"
        );
    }
    std::fs::remove_dir_all(&plain).expect("clean up");
    std::fs::remove_dir_all(&with).expect("clean up");
}

#[test]
fn sme_hands_a_matroska_command_outside_the_codec_gate_to_the_fallback_before_writing_anything() {
    let dir = temp("mkv");
    let fake = dir.join("ffmpeg");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    // DTS audio is outside the engine's Matroska gate.
    let input = fixtures().join("h264_dts.mkv");
    let out = Command::new(SME)
        .args(jellyfin(input.to_str().expect("UTF-8")))
        .current_dir(&dir)
        .env("SME_FFMPEG_PATH", &fake)
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(String::from_utf8_lossy(&out.stdout), "fallback-ran\n");
    let written: Vec<_> = std::fs::read_dir(&dir)
        .expect("list")
        .map(|e| e.expect("entry").file_name())
        .collect();
    assert_eq!(written, vec![std::ffi::OsString::from("ffmpeg")], "no output files");
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn plan_refuses_output_format_values_the_engine_does_not_produce() {
    let base = jellyfin("in.mp4");
    for (from, to) in [
        ("hls", "mp4"),
        ("fmp4", "mpegts"),
        ("vod", "live"),
        ("movflags=+frag_discont+skip_sidx", "movflags=+faststart"),
    ] {
        let args: Vec<String> = base
            .iter()
            .map(|a| if a == from { to.to_owned() } else { a.clone() })
            .collect();
        assert!(planned(&args).is_err(), "{from} -> {to} must fall back");
    }
    // -hls_list_size 0 is the only list size served.
    let pos = base.iter().position(|a| a == "-hls_list_size").expect("in the command");
    let mut args = base.clone();
    args[pos + 1] = "5".to_owned();
    assert!(planned(&args).is_err(), "-hls_list_size 5 must fall back");
    // Jellyfin's two settings with Stratos's options (an event playlist, `.m4s` names, `-output_ts_offset`) are the hybrid
    // Stratos is moving to (T41b): run, as the goldens `hybrid-*` show.
    let event: Vec<String> = base
        .iter()
        .map(|a| if a == "vod" { "event".to_owned() } else { a.clone() })
        .collect();
    assert!(planned(&event).is_ok(), "event with Jellyfin's settings");
    let m4s: Vec<String> = base.iter().map(|a| a.replace("seg%d.mp4", "segment-%d.m4s")).collect();
    assert!(planned(&m4s).is_ok(), ".m4s names with Jellyfin's settings");
    let mut offset = base.clone();
    let at = offset.iter().position(|a| a == "-copyts").expect("in the command");
    offset.splice(at + 1..at + 1, ["-output_ts_offset".to_owned(), "5".to_owned()]);
    let plan = planned(&offset).expect("-output_ts_offset with Jellyfin's settings");
    assert_eq!(plan.config.output_ts_offset_us, 5_000_000);
    assert!(
        !plan.config.make_non_negative,
        "the timestamps are kept (-avoid_negative_ts disabled)"
    );
    // Only one of Jellyfin's two settings is still a mix the engine does not run.
    let mix: Vec<String> = offset
        .join(" ")
        .replace("-avoid_negative_ts disabled", "")
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    assert!(
        planned(&mix).is_err(),
        "-hls_segment_options without -avoid_negative_ts"
    );
    assert!(planned(&base).is_ok(), "the unchanged command is still run");
}

/// Stratos's direct-stream command (`HlsCommandFactory`, T41) for `input`, writing to `out`; `audio` is the `-map 0:a:<n>`
/// index and `extra` goes after the `-c:a copy`.
fn stratos(input: &str, out: &str, audio: usize, extra: &str) -> Vec<String> {
    format!(
        "-hide_banner -nostdin -v error -y -progress pipe:1 -nostats -i {input} -map 0:v:0 -map 0:a:{audio} -c:v copy \
         -c:a copy {extra} -map_metadata -1 -map_chapters -1 -copyts -output_ts_offset 0 -max_muxing_queue_size 2048 \
         -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 \
         -hls_fmp4_init_filename init.mp4 -hls_segment_filename file:{out}/%d.m4s -start_number 0 file:{out}/main.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

fn fake_fallback(dir: &Path) -> PathBuf {
    let fake = dir.join("ffmpeg");
    support::write_executable(&fake, "#!/bin/sh\necho fallback-ran\n", 0o755);
    fake
}

#[test]
fn sme_writes_the_second_audio_track_for_stratos_map_0_a_1_equal_to_the_reference() {
    let dir = temp("two-audio");
    let out = dir.join("o");
    std::fs::create_dir_all(&out).expect("o");
    let input = fixtures().join("h264_two_audio_aac.mp4");
    let result = Command::new(SME)
        .args(stratos(
            input.to_str().expect("UTF-8"),
            out.to_str().expect("UTF-8"),
            1,
            "",
        ))
        .current_dir(&dir)
        .env_remove("SME_FFMPEG_PATH")
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    let golden = fixtures().join("../../../../corpus/golden/fixtures-hls/stratos-two_audio_mp4_a1");
    for name in ["main.m3u8", "0.m4s"] {
        assert!(
            std::fs::read(out.join(name)).ok() == std::fs::read(golden.join(name)).ok(),
            "{name} differs from the reference"
        );
    }
    // The init segment is the reference's except its `udta` (the `btrt` boxes and the `esds` track ID included).
    let ours = std::fs::read(out.join("init.mp4")).expect("init");
    let theirs = std::fs::read(golden.join("init.mp4")).expect("golden init");
    let udta = theirs.windows(4).position(|w| w == b"udta").expect("udta") - 4;
    assert!(
        ours[36..] == theirs[36..udta],
        "init.mp4 except udta (after ftyp and the moov header)"
    );
    // A track the file does not have is not guessed: the fallback runs and nothing is written by the engine.
    let fake = fake_fallback(&dir);
    let missing = dir.join("missing");
    std::fs::create_dir_all(&missing).expect("folder");
    let result = Command::new(SME)
        .args(stratos(
            input.to_str().expect("UTF-8"),
            missing.to_str().expect("UTF-8"),
            5,
            "",
        ))
        .current_dir(&dir)
        .env("SME_FFMPEG_PATH", &fake)
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert!(String::from_utf8_lossy(&result.stdout).ends_with("fallback-ran\n"));
    assert_eq!(std::fs::read_dir(&missing).expect("list").count(), 0);
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn sme_hands_tag_hvc1_on_h264_and_a_cut_mp4_to_the_fallback_before_writing_anything() {
    let dir = temp("hvc1-cut");
    let fake = fake_fallback(&dir);
    let out = dir.join("o");
    std::fs::create_dir_all(&out).expect("o");
    let input = fixtures().join("h264_aac.mp4");
    let run = |args: Vec<String>| {
        Command::new(SME)
            .args(args)
            .current_dir(&dir)
            .env("SME_FFMPEG_PATH", &fake)
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme")
    };
    // `-tag:v hvc1` would rename the `avc1` sample entry: not reproduced, so the reference build runs.
    let result = run(stratos(
        input.to_str().expect("UTF-8"),
        out.to_str().expect("UTF-8"),
        0,
        "-tag:v hvc1",
    ));
    assert!(
        String::from_utf8_lossy(&result.stdout).ends_with("fallback-ran\n"),
        "hvc1 on H.264"
    );
    assert_eq!(
        std::fs::read_dir(&out).expect("list").count(),
        0,
        "hvc1: nothing written"
    );
    // A cut file (the last third gone) is malformed input: the fallback decides, the engine writes nothing and does not crash.
    let data = std::fs::read(&input).expect("fixture");
    let cut = dir.join("cut.mp4");
    std::fs::write(&cut, &data[..data.len() / 3]).expect("write");
    let result = run(stratos(
        cut.to_str().expect("UTF-8"),
        out.to_str().expect("UTF-8"),
        0,
        "",
    ));
    assert!(
        String::from_utf8_lossy(&result.stdout).ends_with("fallback-ran\n"),
        "cut file"
    );
    assert_eq!(
        std::fs::read_dir(&out).expect("list").count(),
        0,
        "cut file: nothing written"
    );
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn sme_serves_the_hybrid_and_the_codec_index_spellings_equal_to_the_reference() {
    let input = fixtures().join("mp4_bframes.mp4");
    let golden = |name: &str| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-hls")
            .join(name)
    };
    // The hybrid: Jellyfin's two settings with `-output_ts_offset`, an event playlist and `segment-%d.m4s`.
    let hybrid = |out: &str, codec: &str| -> Vec<String> {
        format!(
            "-hide_banner -nostdin -v error -y -progress pipe:1 -nostats -i {} -map 0:v:0 -map 0:a:0 {codec} \
             -map_metadata -1 -map_chapters -1 -copyts -avoid_negative_ts disabled -output_ts_offset 12.5 \
             -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 \
             -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 \
             -hls_segment_options movflags=+frag_discont+skip_sidx -hls_segment_filename file:{out}/segment-%d.m4s \
             -start_number 0 file:{out}/main.m3u8",
            input.display()
        )
        .split_whitespace()
        .map(str::to_owned)
        .collect()
    };
    let dir = temp("hybrid");
    for (n, codec) in [
        "-c:v copy -c:a copy",
        "-c:v:0 copy -c:a:0 copy",
        "-codec:v:0 copy -codec:a:0 copy",
    ]
    .into_iter()
    .enumerate()
    {
        let out = dir.join(format!("o{n}"));
        std::fs::create_dir_all(&out).expect("o");
        let result = Command::new(SME)
            .args(hybrid(out.to_str().expect("UTF-8"), codec))
            .current_dir(&dir)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            result.status.code(),
            Some(0),
            "{codec}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        for name in ["main.m3u8", "segment-0.m4s"] {
            assert!(
                std::fs::read(out.join(name)).ok()
                    == std::fs::read(golden("hybrid-mp4_bframes_mp4_ofs12.5").join(name)).ok(),
                "{codec}: {name} differs from the reference"
            );
        }
    }
    // Stratos's own shape with the indexed spellings gives the files of its golden.
    let out = dir.join("stratos");
    std::fs::create_dir_all(&out).expect("o");
    let args = stratos(input.to_str().expect("UTF-8"), out.to_str().expect("UTF-8"), 0, "")
        .join(" ")
        .replace("-c:v copy -c:a copy", "-c:v:0 copy -c:a:0 copy")
        .replace("-output_ts_offset 0", "-output_ts_offset 12.5");
    let result = Command::new(SME)
        .args(args.split_whitespace())
        .current_dir(&dir)
        .env_remove("SME_FFMPEG_PATH")
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for name in ["main.m3u8", "0.m4s"] {
        assert!(
            std::fs::read(out.join(name)).ok()
                == std::fs::read(golden("stratos-mp4_bframes_mp4_ofs12.5").join(name)).ok(),
            "{name} differs from the reference"
        );
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn plan_accepts_matroska_and_webm_inputs() {
    for input in ["in.mkv", "in.webm"] {
        assert!(planned(&jellyfin(input)).is_ok(), "{input}");
    }
}

#[test]
fn sme_serves_an_input_seek_on_matroska_equal_to_the_reference() {
    // Jellyfin's command with `-ss`, with and without `Cues` (goldens).
    for (fixture, tag) in [("h264_aac_gop.mkv", "mkv"), ("h264_aac_gop_nocues.mkv", "mkv_nocues")] {
        for ss in ["3", "4", "12"] {
            let dir = temp(&format!("mkv-ss-{tag}-{ss}"));
            let input = fixtures().join(fixture);
            let args = jellyfin(input.to_str().expect("UTF-8"))
                .join(" ")
                .replace("-nostdin -i", &format!("-nostdin -ss {ss} -i"))
                .replace("-start_number 0", "-start_number 1");
            let result = Command::new(SME)
                .args(args.split_whitespace())
                .current_dir(&dir)
                .env_remove("SME_FFMPEG_PATH")
                .stdin(Stdio::null())
                .output_locked()
                .expect("run sme");
            assert_eq!(
                result.status.code(),
                Some(0),
                "{fixture} -ss {ss}: {}",
                String::from_utf8_lossy(&result.stderr)
            );
            let golden = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("../../corpus/golden/fixtures-hls")
                .join(format!("jellyfin-h264_aac_gop_{tag}_ss{ss}"));
            for entry in std::fs::read_dir(&golden).expect("golden") {
                let name = entry.expect("entry").file_name();
                if name == "packets.json" || name == "init.mp4" {
                    continue;
                }
                assert!(
                    std::fs::read(dir.join(&name)).ok() == std::fs::read(golden.join(&name)).ok(),
                    "{fixture} -ss {ss}: {name:?} differs from the reference"
                );
            }
            std::fs::remove_dir_all(&dir).expect("clean up");
        }
    }
}

/// Stratos's running line (T41d): absolute `-map 0:<i>`, `-sn`, `segment-%d.m4s` names and an `ffmpeg.m3u8` playlist.
fn live(input: &str, out: &str, maps: &str) -> Vec<String> {
    format!(
        "-hide_banner -nostdin -v error -y -i {input} {maps} -map_metadata -1 -map_chapters -1 -sn -c:v copy -c:a copy \
         -copyts -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 \
         -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename file:{out}/segment-%d.m4s \
         -start_number 0 file:{out}/ffmpeg.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

#[test]
fn plan_accepts_absolute_maps_and_sn_dn_and_refuses_mixes_and_extra_maps() {
    let plan = planned(&live("in.mp4", "/t", "-map 0:0 -map 0:2")).expect("absolute maps");
    assert_eq!(plan.absolute_maps, Some([0, 2]));
    let typed = planned(&live("in.mp4", "/t", "-map 0:v:0 -map 0:a:1")).expect("typed maps");
    assert_eq!(typed.absolute_maps, None);
    assert_eq!(typed.audio_index, 1);
    assert!(
        planned(&live("in.mp4", "/t", "-map 0:0 -map 0:a:0")).is_err(),
        "a mix of both forms"
    );
    assert!(
        planned(&live("in.mp4", "/t", "-map 0:0 -map 0:1 -map 0:2")).is_err(),
        "three maps"
    );
    assert!(planned(&live("in.mp4", "/t", "-map 0:0")).is_err(), "one map");
    let dn: Vec<String> = live("in.mp4", "/t", "-map 0:0 -map 0:1")
        .join(" ")
        .replace("-sn", "-sn -dn")
        .split_whitespace()
        .map(str::to_owned)
        .collect();
    assert!(planned(&dn).is_ok(), "-sn -dn");
}

#[test]
fn sme_serves_stratos_live_line_equal_to_the_reference_and_hands_other_streams_to_the_fallback() {
    let dir = temp("live");
    let fake = fake_fallback(&dir);
    let golden = |name: &str| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-hls")
            .join(name)
    };
    // (fixture, maps, golden folder)
    for (n, (fixture, maps, folder)) in [
        ("h264_aac_bf_44k.mkv", "-map 0:0 -map 0:1", "live-h264_aac_bf_44k_mkv"),
        ("mkv_multi.mkv", "-map 0:0 -map 0:2", "live-mkv_multi_mkv_a2"),
        (
            "h264_two_audio_aac.mp4",
            "-map 0:0 -map 0:2",
            "live-h264_two_audio_aac_mp4_a2",
        ),
    ]
    .into_iter()
    .enumerate()
    {
        let out = dir.join(format!("o{n}"));
        std::fs::create_dir_all(&out).expect("o");
        let input = fixtures().join(fixture);
        let result = Command::new(SME)
            .args(live(input.to_str().expect("UTF-8"), out.to_str().expect("UTF-8"), maps))
            .current_dir(&dir)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            result.status.code(),
            Some(0),
            "{fixture}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        for name in ["ffmpeg.m3u8", "segment-0.m4s"] {
            assert!(
                std::fs::read(out.join(name)).ok() == std::fs::read(golden(folder).join(name)).ok(),
                "{fixture}: {name} differs from the reference"
            );
        }
        let ours = std::fs::read(out.join("init.mp4")).expect("init");
        let theirs = std::fs::read(golden(folder).join("init.mp4")).expect("golden init");
        let udta = theirs.windows(4).position(|w| w == b"udta").expect("udta") - 4;
        assert!(ours[36..] == theirs[36..udta], "{fixture}: init.mp4 except udta");
    }
    // Not the first video and an audio stream, in that order; and a video other than H.264: the reference runs them.
    let h264 = fixtures().join("h264_aac.mp4");
    let mjpeg = fixtures().join("mjpeg_aac.mov");
    let mjpeg_mp4 = fixtures().join("mjpeg_aac.mp4");
    let multi = fixtures().join("mkv_multi.mkv");
    // MP3 audio in MP4 (T44: audio copy is served for AAC, AC-3, E-AC-3 and Opus only).
    // `mkv_multi.mkv`: 0 video, 1 and 2 audio, 3 subtitle, 4 attachment (T41e: the open-time checks, named).
    for (n, (input, maps)) in [
        (&h264, "-map 0:1 -map 0:0"),
        (&h264, "-map 0:0 -map 0:0"),
        (&h264, "-map 0:0 -map 0:9"),
        (&mjpeg, "-map 0:0 -map 0:1"),
        (&mjpeg, "-map 0:v:0 -map 0:a:0"),
        (&mjpeg_mp4, "-map 0:0 -map 0:1"),
        (&mjpeg_mp4, "-map 0:v:0 -map 0:a:0"),
        (&multi, "-map 0:0 -map 0:3"),
        (&multi, "-map 0:0 -map 0:4"),
        (&multi, "-map 0:1 -map 0:2"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = dir.join(format!("f{n}"));
        std::fs::create_dir_all(&out).expect("f");
        let result = Command::new(SME)
            .args(live(input.to_str().expect("UTF-8"), out.to_str().expect("UTF-8"), maps))
            .current_dir(&dir)
            .env("SME_FFMPEG_PATH", &fake)
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert!(
            String::from_utf8_lossy(&result.stdout).ends_with("fallback-ran\n"),
            "{maps} on {}",
            input.display()
        );
        assert_eq!(
            std::fs::read_dir(&out).expect("list").count(),
            0,
            "nothing written by the engine"
        );
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn sme_serves_hevc_with_tag_hvc1_equal_to_the_reference_and_still_refuses_the_tag_on_h264() {
    // HEVC (`hvc1` and `hev1` entries) with Jellyfin's and Stratos's commands and `-tag:v hvc1`.
    let golden = |name: &str| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-hls")
            .join(name)
    };
    let dir = temp("hevc");
    for (n, (fixture, shape)) in [
        ("hevc_aac_probe", "jellyfin"),
        ("hevc_aac_probe", "stratos"),
        ("hevc_hev1", "jellyfin"),
        ("hevc_hev1", "stratos"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = dir.join(format!("o{n}"));
        std::fs::create_dir_all(&out).expect("o");
        let input = fixtures().join(format!("{fixture}.mp4"));
        let args: Vec<String> = if shape == "jellyfin" {
            // The command writes into the work folder: the process runs in `out`.
            jellyfin(input.to_str().expect("UTF-8"))
                .join(" ")
                .replace("-codec:v:0 copy", "-codec:v:0 copy -tag:v hvc1")
                .split_whitespace()
                .map(str::to_owned)
                .collect()
        } else {
            stratos(
                input.to_str().expect("UTF-8"),
                out.to_str().expect("UTF-8"),
                0,
                "-tag:v hvc1",
            )
        };
        let result = Command::new(SME)
            .args(&args)
            .current_dir(&out)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            result.status.code(),
            Some(0),
            "{fixture} {shape}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let reference = golden(&format!("hevc-{fixture}-{shape}-hvc1"));
        for entry in std::fs::read_dir(&reference).expect("golden") {
            let name = entry.expect("entry").file_name();
            let theirs = std::fs::read(reference.join(&name)).expect("golden file");
            let ours = std::fs::read(out.join(&name)).unwrap_or_else(|e| panic!("{fixture} {shape}: {name:?}: {e}"));
            if name == "init.mp4" {
                let udta = theirs.windows(4).position(|w| w == b"udta").expect("udta") - 4;
                assert!(
                    ours[36..] == theirs[36..udta],
                    "{fixture} {shape}: init.mp4 except udta"
                );
            } else {
                assert!(ours == theirs, "{fixture} {shape}: {name:?} differs from the reference");
            }
        }
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn sme_serves_ac3_eac3_and_opus_audio_from_mp4_equal_to_the_reference() {
    // the sync-frame durations of AC-3/E-AC-3, the `dby1` brand and the `dac3`/`dec3` bit rate.
    let golden = |name: &str| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-hls")
            .join(name)
    };
    let dir = temp("audio");
    for (n, (fixture, shape)) in [
        ("h264_ac3", "jellyfin"),
        ("h264_ac3", "stratos"),
        ("h264_eac3", "jellyfin"),
        ("h264_eac3", "stratos"),
        ("h264_opus", "jellyfin"),
        ("h264_opus", "stratos"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = dir.join(format!("o{n}"));
        std::fs::create_dir_all(&out).expect("o");
        let input = fixtures().join(format!("{fixture}.mp4"));
        let args = if shape == "jellyfin" {
            jellyfin(input.to_str().expect("UTF-8"))
        } else {
            stratos(input.to_str().expect("UTF-8"), out.to_str().expect("UTF-8"), 0, "")
        };
        let result = Command::new(SME)
            .args(&args)
            .current_dir(&out)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            result.status.code(),
            Some(0),
            "{fixture} {shape}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let reference = golden(&format!("audio-{fixture}-{shape}"));
        for entry in std::fs::read_dir(&reference).expect("golden") {
            let name = entry.expect("entry").file_name();
            let theirs = std::fs::read(reference.join(&name)).expect("golden file");
            let ours = std::fs::read(out.join(&name)).unwrap_or_else(|e| panic!("{fixture} {shape}: {name:?}: {e}"));
            if name == "init.mp4" {
                let udta = theirs.windows(4).position(|w| w == b"udta").expect("udta") - 4;
                // `ftyp` has a different length with `dby1`: compare the `moov` payload after both headers.
                let moov = |b: &[u8]| b.windows(4).position(|w| w == b"moov").expect("moov") + 4;
                assert!(
                    ours[..8] == theirs[..8] && ours[moov(&ours)..] == theirs[moov(&theirs)..udta],
                    "{fixture} {shape}: init.mp4 except udta"
                );
                let ftyp = |b: &[u8]| b[..moov(b) - 8].to_vec();
                assert_eq!(ftyp(&ours), ftyp(&theirs), "{fixture} {shape}: ftyp");
            } else {
                assert!(ours == theirs, "{fixture} {shape}: {name:?} differs from the reference");
            }
        }
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn sme_serves_ac3_eac3_and_opus_audio_from_matroska_equal_to_the_reference() {
    // the `dac3`/`dec3`/`dOps` entries built from the first packets and the `OpusHead`, the `btrt` of E-AC-3 and
    // the audio times of a 1 ms time base, against the reference's goldens.
    let golden = |name: &str| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-hls")
            .join(name)
    };
    let dir = temp("audio-mkv");
    for (n, (fixture, shape)) in [
        ("h264_ac3", "jellyfin"),
        ("h264_ac3", "stratos"),
        ("h264_eac3", "jellyfin"),
        ("h264_eac3", "stratos"),
        ("h264_opus", "jellyfin"),
        ("h264_opus", "stratos"),
        ("h264_opus_nobd", "jellyfin"),
        ("h264_opus_nobd", "stratos"),
    ]
    .into_iter()
    .enumerate()
    {
        let out = dir.join(format!("o{n}"));
        std::fs::create_dir_all(&out).expect("o");
        let input = fixtures().join(format!("{fixture}.mkv"));
        let args = if shape == "jellyfin" {
            jellyfin(input.to_str().expect("UTF-8"))
        } else {
            stratos(input.to_str().expect("UTF-8"), out.to_str().expect("UTF-8"), 0, "")
        };
        let result = Command::new(SME)
            .args(&args)
            .current_dir(&out)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            result.status.code(),
            Some(0),
            "{fixture} {shape}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let reference = golden(&format!("{shape}-{fixture}_mkv"));
        for entry in std::fs::read_dir(&reference).expect("golden") {
            let name = entry.expect("entry").file_name();
            if name == "packets.json" {
                continue;
            }
            let theirs = std::fs::read(reference.join(&name)).expect("golden file");
            let ours = std::fs::read(out.join(&name)).unwrap_or_else(|e| panic!("{fixture} {shape}: {name:?}: {e}"));
            if name == "init.mp4" {
                let udta = theirs.windows(4).position(|w| w == b"udta").expect("udta") - 4;
                // `ftyp` has a different length with `dby1`: compare the `moov` payload after both headers.
                let moov = |b: &[u8]| b.windows(4).position(|w| w == b"moov").expect("moov") + 4;
                assert!(
                    ours[..8] == theirs[..8] && ours[moov(&ours)..] == theirs[moov(&theirs)..udta],
                    "{fixture} {shape}: init.mp4 except udta"
                );
                let ftyp = |b: &[u8]| b[..moov(b) - 8].to_vec();
                assert_eq!(ftyp(&ours), ftyp(&theirs), "{fixture} {shape}: ftyp");
            } else {
                assert!(ours == theirs, "{fixture} {shape}: {name:?} differs from the reference");
            }
        }
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}

#[test]
fn sme_serves_hevc_from_matroska_equal_to_the_reference() {
    // `V_MPEGH/ISO/HEVC` (hvcC in CodecPrivate), both families, with and without `-tag:v hvc1`; 8-bit,
    // 10-bit and 23.976 fps.
    let golden = |name: &str| {
        PathBuf::from(env!("CARGO_MANIFEST_DIR"))
            .join("../../corpus/golden/fixtures-hls")
            .join(name)
    };
    let dir = temp("hevc-mkv");
    let mut cases: Vec<(&str, &str, bool, String)> = Vec::new();
    for shape in ["jellyfin", "stratos"] {
        for tag in [false, true] {
            let name = format!("hevc_aac_mkv_{shape}{}", if tag { "_hvc1" } else { "" });
            cases.push(("hevc_aac", shape, tag, name));
        }
        // `-tag:v hvc1` on the 10-bit and 23.976 fps files too.
        for fixture in ["hevc10_aac", "hevc_aac_2997"] {
            for tag in [false, true] {
                cases.push((
                    fixture,
                    shape,
                    tag,
                    format!("{shape}-{fixture}_mkv{}", if tag { "_hvc1" } else { "" }),
                ));
            }
        }
    }
    for (n, (fixture, shape, tag, golden_name)) in cases.into_iter().enumerate() {
        let out = dir.join(format!("o{n}"));
        std::fs::create_dir_all(&out).expect("o");
        let input = fixtures().join(format!("{fixture}.mkv"));
        let args: Vec<String> = if shape == "jellyfin" {
            let line = jellyfin(input.to_str().expect("UTF-8")).join(" ");
            let line = if tag {
                line.replace("-codec:v:0 copy", "-codec:v:0 copy -tag:v hvc1")
            } else {
                line
            };
            line.split_whitespace().map(str::to_owned).collect()
        } else {
            stratos(
                input.to_str().expect("UTF-8"),
                out.to_str().expect("UTF-8"),
                0,
                if tag { "-tag:v hvc1" } else { "" },
            )
        };
        let result = Command::new(SME)
            .args(&args)
            .current_dir(&out)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            result.status.code(),
            Some(0),
            "{golden_name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        let reference = golden(&golden_name);
        for entry in std::fs::read_dir(&reference).expect("golden") {
            let name = entry.expect("entry").file_name();
            if name == "packets.json" {
                continue;
            }
            let theirs = std::fs::read(reference.join(&name)).expect("golden file");
            let ours = std::fs::read(out.join(&name)).unwrap_or_else(|e| panic!("{golden_name}: {name:?}: {e}"));
            if name == "init.mp4" {
                let udta = theirs.windows(4).position(|w| w == b"udta").expect("udta") - 4;
                let moov = |b: &[u8]| b.windows(4).position(|w| w == b"moov").expect("moov") + 4;
                assert!(
                    ours[..moov(&ours) - 8] == theirs[..moov(&theirs) - 8]
                        && ours[moov(&ours)..] == theirs[moov(&theirs)..udta],
                    "{golden_name}: init.mp4 except udta"
                );
            } else {
                assert!(ours == theirs, "{golden_name}: {name:?} differs from the reference");
            }
        }
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// The fallback branch: an HEVC track whose `hvcC` has no readable SPS has no reorder depth to state, so the
/// command goes to the fallback before anything is written, with and without `-tag:v hvc1`; the unchanged file is served.
#[test]
fn sme_hands_hevc_in_matroska_without_a_readable_sps_to_the_fallback_before_writing_anything() {
    let dir = temp("hevc-no-sps");
    let fake = fake_fallback(&dir);
    let original = std::fs::read(fixtures().join("hevc_aac.mkv")).expect("fixture");
    // The `hvcC` array of NAL type 33 (SPS): `0x21`, one NAL (`00 01`), its length (`00 2a`), then the NAL header `42 01`.
    let sps = original
        .windows(7)
        .position(|w| w == [0x21, 0x00, 0x01, 0x00, 0x2a, 0x42, 0x01])
        .expect("the SPS array of hevc_aac.mkv");
    let mut cases: Vec<(&str, Vec<u8>)> = vec![("unchanged", original.clone())];
    // The NAL unit's header says another type (37), so the record holds no SPS. (The array's own type byte does not
    // count: `ff_hevc_decode_extradata` sorts the NAL units by their headers.)
    let mut other_type = original.clone();
    other_type[sps + 5] = 0x4a;
    cases.push(("nal type", other_type));
    for (name, bytes) in cases {
        for tag in ["", "-tag:v hvc1"] {
            let out = dir.join(format!("o-{}-{}", name.replace(' ', "_"), tag.len()));
            std::fs::create_dir_all(&out).expect("o");
            let input = dir.join(format!("in-{}.mkv", name.replace(' ', "_")));
            std::fs::write(&input, &bytes).expect("write");
            let result = Command::new(SME)
                .args(stratos(
                    input.to_str().expect("UTF-8"),
                    out.to_str().expect("UTF-8"),
                    0,
                    tag,
                ))
                .current_dir(&dir)
                .env("SME_FFMPEG_PATH", &fake)
                .stdin(Stdio::null())
                .output_locked()
                .expect("run sme");
            let fallback = String::from_utf8_lossy(&result.stdout).ends_with("fallback-ran\n");
            let written = std::fs::read_dir(&out).expect("list").count();
            if name == "unchanged" {
                assert!(!fallback && written > 0, "{name} {tag:?}: served by sme");
            } else {
                assert!(fallback, "{name} {tag:?}: handed to the fallback");
                assert_eq!(written, 0, "{name} {tag:?}: nothing written");
            }
        }
    }
    std::fs::remove_dir_all(&dir).expect("clean up");
}

/// a segment template or `-start_number` that FFmpeg refuses (or names differently) is not run.
#[test]
fn plan_refuses_segment_templates_and_start_numbers_ffmpeg_does_not_run_the_same() {
    let with = |from: &str, to: &str| {
        let line = jellyfin("in.mp4").join(" ").replace(from, to);
        planned(&line.split_whitespace().map(str::to_owned).collect::<Vec<_>>())
    };
    assert!(with("seg%d.mp4", "seg_%d.mp4").is_ok());
    // A second `%d` and any other `%` fail FFmpeg's run; `%%` and `%03d` name the files differently.
    for template in [
        "seg%d%d.mp4",
        "seg%d_%x.mp4",
        "seg%%%d.mp4",
        "seg%%d.mp4",
        "seg%03d.mp4",
    ] {
        assert!(with("seg%d.mp4", template).is_err(), "{template}");
    }
    // FFmpeg's segment counter overflows past INT64_MAX, so a start that close to it is not run.
    assert!(
        with("-start_number 0", "-start_number 9223372032559808511").is_ok(),
        "INT64_MAX - 2^32"
    );
    for start in ["9223372032559808512", "9223372036854775807", "9223372036854775808"] {
        assert!(
            with("-start_number 0", &format!("-start_number {start}")).is_err(),
            "{start}"
        );
    }
}

/// Stratos's server runs its command in the session folder with relative names (`-hls_segment_filename
/// file:segment-%d.m4s`, playlist `ffmpeg.m3u8` or `file:ffmpeg.m3u8`; mail 2026-10-25 14:45, where 0.1.12 fell back on
/// every film). The reference lists the segment as `file:segment-0.m4s` and writes `segment-0.m4s` (measured); sme does
/// the same, with the segment byte for byte the reference's (`stratos-h264_ac3_mkv`).
#[test]
fn sme_serves_stratos_relative_file_names_as_the_reference_writes_them() {
    let golden = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/fixtures-hls/stratos-h264_ac3_mkv");
    let input = fixtures().join("h264_ac3.mkv");
    for playlist in ["ffmpeg.m3u8", "file:ffmpeg.m3u8"] {
        let dir = temp(&format!("relative-{}", playlist.replace(':', "_")));
        let line = format!(
            "-hide_banner -nostdin -v error -y -i {} -map 0:0 -map 0:1 -map_metadata -1 -map_chapters -1 -sn -c:v copy \
             -c:a copy -copyts -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 \
             -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename file:segment-%d.m4s \
             -start_number 0 {playlist}",
            input.display()
        );
        let result = Command::new(SME)
            .args(line.split_whitespace())
            .current_dir(&dir)
            .env("SME_FFMPEG_PATH", fake_fallback(&dir))
            .stdout(Stdio::piped())
            .output_locked()
            .expect("runs");
        assert!(result.status.success(), "{playlist}: {result:?}");
        assert!(
            !String::from_utf8_lossy(&result.stdout).contains("fallback-ran"),
            "{playlist}: served"
        );
        let expected = std::fs::read_to_string(golden.join("main.m3u8"))
            .expect("golden")
            .replace("\n0.m4s\n", "\nfile:segment-0.m4s\n");
        assert_eq!(
            std::fs::read_to_string(dir.join("ffmpeg.m3u8")).expect("playlist"),
            expected,
            "{playlist}"
        );
        assert_eq!(
            std::fs::read(dir.join("segment-0.m4s")).expect("segment"),
            std::fs::read(golden.join("0.m4s")).expect("golden segment"),
            "{playlist}"
        );
    }
}

/// Helper to construct Jellyfin direct-stream arguments with specific stream map options.
fn jellyfin_map(input: &str, map_v: &str, map_a: &str) -> Vec<String> {
    format!(
        "-nostdin -i {input} -map_metadata -1 -map_chapters -1 -threads 1 {map_v} {map_a} -codec:v:0 copy \
         -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
         -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 \
         -hls_segment_filename seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 \
         -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

/// Jellyfin direct-stream command accepts any audio index (`-map 0:a:<n>`, here 1) on both MP4 and MKV
/// inputs (`h264_two_audio_aac.mp4` and `mkv_multi.mkv`), writing output that equals the reference's goldens.
#[test]
fn jellyfin_direct_stream_audio_index_1_mp4_and_mkv_equal_the_reference_goldens() {
    let test_cases = [
        (
            "h264_two_audio_aac.mp4",
            "jellyfin-two_audio_mp4_a1",
            "two-audio-mp4-a1",
        ),
        ("mkv_multi.mkv", "jellyfin-mkv_multi_mkv_a1", "two-audio-mkv-a1"),
    ];
    for (fixture_name, golden_name, temp_name) in test_cases {
        let dir = temp(temp_name);
        let golden =
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("../../corpus/golden/fixtures-hls/{golden_name}"));
        let input = fixtures().join(fixture_name);
        let args = jellyfin_map(input.to_str().expect("UTF-8"), "-map 0:v:0", "-map 0:a:1");
        let result = Command::new(SME)
            .args(&args)
            .current_dir(&dir)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            result.status.code(),
            Some(0),
            "{fixture_name}: {}",
            String::from_utf8_lossy(&result.stderr)
        );
        for name in ["index.m3u8", "seg0.mp4"] {
            assert!(
                std::fs::read(dir.join(name)).ok() == std::fs::read(golden.join(name)).ok(),
                "{fixture_name}: {name} differs from reference golden"
            );
        }
        let ours = std::fs::read(dir.join("init.mp4")).expect("init");
        let theirs = std::fs::read(golden.join("init.mp4")).expect("golden init");
        let udta = theirs.windows(4).position(|w| w == b"udta").expect("udta") - 4;
        assert!(
            ours[36..] == theirs[36..udta],
            "{fixture_name}: init.mp4 differs from reference golden except udta"
        );
    }
}

/// An audio index that does not exist in the input file (`-map 0:a:5`) is not guessed;
/// it falls back before writing anything.
#[test]
fn jellyfin_direct_stream_audio_absent_index_falls_back() {
    let dir = temp("jellyfin-absent-audio");
    let fake = fake_fallback(&dir);
    let input = fixtures().join("h264_two_audio_aac.mp4");
    let args = jellyfin_map(input.to_str().expect("UTF-8"), "-map 0:v:0", "-map 0:a:5");
    let result = Command::new(SME)
        .args(&args)
        .current_dir(&dir)
        .env("SME_FFMPEG_PATH", &fake)
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert!(
        String::from_utf8_lossy(&result.stdout).contains("fallback-ran"),
        "expected fallback-ran, got: {}",
        String::from_utf8_lossy(&result.stdout)
    );
    let written: Vec<_> = std::fs::read_dir(&dir)
        .expect("list")
        .filter_map(|e| e.ok())
        .filter(|e| e.file_name() != "ffmpeg")
        .collect();
    assert!(written.is_empty(), "nothing written by sme on fallback");
}

/// Absolute stream maps `-map 0:0 -map 0:2` in Jellyfin's shape are served and equal
/// the same stream selected with the typed form `-map 0:v:0 -map 0:a:1`.
#[test]
fn jellyfin_direct_stream_absolute_maps_served_and_equals_typed_index() {
    let dir = temp("jellyfin-absolute-maps");
    let golden =
        Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/fixtures-hls/jellyfin-two_audio_mp4_a1");
    let input = fixtures().join("h264_two_audio_aac.mp4");
    let args = jellyfin_map(input.to_str().expect("UTF-8"), "-map 0:0", "-map 0:2");
    let result = Command::new(SME)
        .args(&args)
        .current_dir(&dir)
        .env_remove("SME_FFMPEG_PATH")
        .stdin(Stdio::null())
        .output_locked()
        .expect("run sme");
    assert_eq!(
        result.status.code(),
        Some(0),
        "{}",
        String::from_utf8_lossy(&result.stderr)
    );
    for name in ["index.m3u8", "seg0.mp4"] {
        assert_eq!(
            std::fs::read(dir.join(name)).ok(),
            std::fs::read(golden.join(name)).ok(),
            "{name} differs from golden"
        );
    }
}

/// Negative audio map `-map -0:a:1` or optional `-map 0:a:1?` falls back.
#[test]
fn jellyfin_direct_stream_negative_or_optional_audio_map_falls_back() {
    let dir = temp("jellyfin-neg-opt-map");
    let fake = fake_fallback(&dir);
    let input = fixtures().join("h264_two_audio_aac.mp4");
    for (map_v, map_a) in [("-map 0:v:0", "-map -0:a:1"), ("-map 0:v:0", "-map 0:a:1?")] {
        let args = jellyfin_map(input.to_str().expect("UTF-8"), map_v, map_a);
        let result = Command::new(SME)
            .args(&args)
            .current_dir(&dir)
            .env("SME_FFMPEG_PATH", &fake)
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert!(
            String::from_utf8_lossy(&result.stdout).contains("fallback-ran"),
            "expected fallback for {map_a}"
        );
    }
}

/// `progress=continue` blocks during served runs driven by an injected clock (no sleeps).
#[test]
fn progress_continue_blocks_written_with_injected_clock() {
    use sme_cli::remux_mode::{Clock, ProgressTarget, RemuxOutcome, run_with_clock};

    struct SteppingClock {
        step: std::time::Duration,
        current: std::cell::Cell<std::time::Duration>,
    }

    impl SteppingClock {
        fn new(step: std::time::Duration) -> Self {
            Self {
                step,
                current: std::cell::Cell::new(std::time::Duration::ZERO),
            }
        }
    }

    impl Clock for SteppingClock {
        fn elapsed(&self) -> std::time::Duration {
            let val = self.current.get();
            self.current.set(val + self.step);
            val
        }
    }

    let dir = temp("progress-continue");
    let input = fixtures().join("h264_aac_gop.mp4");
    let prog_file = dir.join("progress.txt");
    let playlist = dir.join("main.m3u8");

    let mut args = jellyfin(input.to_str().expect("UTF-8"));
    let seg_pos = args.iter().position(|a| a == "seg%d.mp4").expect("seg");
    args[seg_pos] = dir.join("seg%d.mp4").to_str().expect("UTF-8").to_owned();
    let pl_pos = args.iter().position(|a| a == "index.m3u8").expect("pl");
    args[pl_pos] = playlist.to_str().expect("UTF-8").to_owned();
    let y_pos = args.iter().position(|a| a == "-y").expect("-y");
    args.splice(
        y_pos..y_pos,
        ["-progress".to_owned(), prog_file.to_str().expect("UTF-8").to_owned()],
    );

    let plan = planned(&args).expect("planned");
    assert!(matches!(plan.progress, Some(ProgressTarget::File(_))));

    // Advance clock by 150 ms per packet check: with dozens of packets, several 500 ms periods elapse
    let clock = SteppingClock::new(std::time::Duration::from_millis(150));
    let outcome = run_with_clock(&plan, &clock);
    assert!(matches!(outcome, RemuxOutcome::Done), "{outcome:?}");

    let content = std::fs::read_to_string(&prog_file).expect("progress file");
    let continue_count = content.matches("progress=continue\n").count();
    let end_count = content.matches("progress=end\n").count();

    assert!(
        continue_count >= 2,
        "expected multiple progress=continue blocks, got {continue_count}: {content}"
    );
    assert_eq!(end_count, 1, "expected exactly one progress=end block");
    assert!(content.ends_with("progress=end\n"));
}

/// Jellyfin's TS copy line (TS-05, `crates/sme-media/tests/fixtures/hls_ts/README.md`).
fn jellyfin_ts(seek: Option<&str>, input: &str, bsf: &str, start: u32) -> Vec<String> {
    let seek = seek.map(|s| format!("-ss {s} ")).unwrap_or_default();
    format!(
        "-nostdin -v error {seek}-i {input} -map_metadata -1 -map_chapters -1 -threads 0 -map 0:v:0 -map 0:a:0 \
         -map -0:s -codec:v:0 copy {bsf} -start_at_zero -codec:a:0 copy -copyts -avoid_negative_ts disabled \
         -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 1 -hls_segment_type mpegts \
         -start_number {start} -hls_segment_filename seg%d.ts -hls_playlist_type vod -hls_list_size 0 -y index.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

#[test]
fn plan_maps_jellyfins_ts_line_and_refuses_other_ts_settings() {
    let line = jellyfin_ts(None, "in.mkv", "-bsf:v h264_mp4toannexb", 0);
    let p = planned(&line).expect("Jellyfin's TS line");
    assert_eq!(
        p.ts,
        Some(sme_cli::remux_mode::TsPlan {
            max_delay_us: 5_000_000,
            explicit_bsf: Some(false),
            start_at_zero: true
        })
    );
    assert!(!p.config.make_non_negative);
    let joined = line.join(" ");
    for (from, to) in [
        ("-map_metadata -1 ", ""),
        ("-avoid_negative_ts disabled ", ""),
        ("-bsf:v h264_mp4toannexb", "-bsf:v h264_metadata"),
        ("-bsf:v h264_mp4toannexb", "-bsf:a aac_adtstoasc"),
        ("-hls_list_size 0", "-hls_list_size 0 -hls_fmp4_init_filename i.mp4"),
        ("-codec:a:0 copy", "-codec:a:0 aac -ac 2 -ab 128000"),
    ] {
        let changed: Vec<String> = joined.replace(from, to).split_whitespace().map(str::to_owned).collect();
        assert!(
            planned(&changed).is_err(),
            "{to:?} in place of {from:?} is the reference's"
        );
    }
    // The TS line's own options are refused on an fMP4 line.
    let fmp4 = jellyfin("in.mp4")
        .join(" ")
        .replace("-copyts", "-copyts -start_at_zero");
    assert!(planned(&fmp4.split_whitespace().map(str::to_owned).collect::<Vec<_>>()).is_err());
}

#[test]
fn sme_writes_ts_segments_and_playlist_equal_to_the_reference() {
    const H264: &str = "-bsf:v h264_mp4toannexb";
    const HEVC: &str = "-tag:v:0 hvc1 -bsf:v hevc_mp4toannexb";
    for (set, file, seek, bsf, start) in [
        ("h264_ac3_mp4", "h264_ac3.mp4", None, H264, 0),
        ("h264_eac3_mkv", "h264_eac3.mkv", None, H264, 0),
        ("hevc_aac_mkv", "hevc_aac.mkv", None, HEVC, 0),
        ("hevc_hev1_mp4", "hevc_hev1.mp4", None, HEVC, 0),
        ("mov_qt_mov", "mov_qt.mov", None, H264, 0),
        ("mp4_bframes_mp4", "mp4_bframes.mp4", None, "", 0),
        ("ss_h264_ac3_seek_mp4", "h264_ac3_seek.mp4", Some("2"), H264, 3),
    ] {
        let dir = temp(&format!("ts-{set}"));
        let input = fixtures().join(file);
        let out = Command::new(SME)
            .args(jellyfin_ts(seek, input.to_str().expect("UTF-8"), bsf, start))
            .current_dir(&dir)
            .env_remove("SME_FFMPEG_PATH")
            .stdin(Stdio::null())
            .output_locked()
            .expect("run sme");
        assert_eq!(
            out.status.code(),
            Some(0),
            "{set}: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let reference = fixtures().join("hls_ts").join(set);
        let mut names: Vec<String> = std::fs::read_dir(&reference)
            .expect("reference folder")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        names.sort();
        let mut ours: Vec<String> = std::fs::read_dir(&dir)
            .expect("output folder")
            .map(|e| e.expect("entry").file_name().to_string_lossy().into_owned())
            .collect();
        ours.sort();
        assert_eq!(ours, names, "{set}: the files written");
        for name in &names {
            assert!(
                std::fs::read(dir.join(name)).ok() == std::fs::read(reference.join(name)).ok(),
                "{set}: {name} differs from the reference"
            );
        }
        std::fs::remove_dir_all(&dir).expect("clean up");
    }
}
