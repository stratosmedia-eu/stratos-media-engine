// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! MP3 and FLAC audio copied by the direct-stream HLS remux (Matroska and MP4 input) against the reference. The
//! inputs are `sme-media/tests/fixtures/audio_copy/<name>.<mkv|mp4>`; the reference's output for Jellyfin's line (with
//! `-ss` where the folder name says so) is `corpus/golden/fixtures-hls-audio-copy/<name>_<mkv|mp4>[_ss<seconds>]/`
//!. `init.mp4` equals the reference's except for `udta` (the encoder tag `sme` does not write).

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn root(rel: &str) -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..").join(rel)
}

fn line(input: &Path, ss: Option<&str>) -> Vec<String> {
    let mut args: Vec<String> = vec!["-nostdin".into()];
    if let Some(ss) = ss {
        args.extend(["-ss".into(), ss.into()]);
    }
    let rest = format!(
        "-i {} -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy \
         -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 \
         -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 -hls_segment_filename seg%d.mp4 \
         -hls_playlist_type vod -hls_list_size 0 -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8",
        input.display()
    );
    args.extend(rest.split_whitespace().map(str::to_owned));
    args
}

/// `init.mp4` without its `udta` box and with the `moov` size zeroed, so the two files compare.
fn without_udta(mut bytes: Vec<u8>) -> Vec<u8> {
    if let Some(at) = bytes.windows(4).position(|w| w == b"udta").filter(|&a| a >= 4)
        && let Ok(size) = <[u8; 4]>::try_from(&bytes[at - 4..at])
    {
        let size = u32::from_be_bytes(size) as usize;
        bytes.drain(at - 4..(at - 4 + size).min(bytes.len()));
    }
    if let Some(at) = bytes.windows(4).position(|w| w == b"moov").filter(|&a| a >= 4) {
        bytes[at - 4..at].fill(0);
    }
    bytes
}

fn run(input: &Path, ss: Option<&str>, dir: &Path) -> Option<i32> {
    let _ = std::fs::remove_dir_all(dir);
    std::fs::create_dir_all(dir).expect("folder");
    Command::new(SME)
        .args(line(input, ss))
        .current_dir(dir)
        .env_remove("SME_FFMPEG_PATH")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("runs")
        .code()
}

#[test]
fn mp3_and_flac_copy_equals_the_reference() {
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("audio-copy-{}", std::process::id()));
    let mut folders: Vec<_> = std::fs::read_dir(root("corpus/golden/fixtures-hls-audio-copy"))
        .expect("goldens")
        .filter_map(|e| e.ok())
        .filter(|e| e.path().is_dir())
        .collect();
    folders.sort_by_key(|e| e.file_name());
    assert!(folders.len() >= 20);
    for folder in &folders {
        let name = folder.file_name().into_string().expect("UTF-8");
        let (stem, ss) = match name.split_once("_ss") {
            Some((stem, ss)) => (stem.to_owned(), Some(ss.to_owned())),
            None => (name.clone(), None),
        };
        let (stem, container) = stem.rsplit_once('_').expect("name_container");
        let input = root("crates/sme-media/tests/fixtures/audio_copy").join(format!("{stem}.{container}"));
        let out = tmp.join(&name);
        assert_eq!(run(&input, ss.as_deref(), &out), Some(0), "{name}: served");
        let mut files = 0;
        for file in std::fs::read_dir(folder.path()).expect("golden folder") {
            let file = file.expect("entry").file_name().into_string().expect("UTF-8");
            let (mut want, mut got) = (
                std::fs::read(folder.path().join(&file)).expect("golden"),
                std::fs::read(out.join(&file)).unwrap_or_else(|_| panic!("{name}/{file}: written")),
            );
            if file == "init.mp4" {
                (want, got) = (without_udta(want), without_udta(got));
            }
            assert!(want == got, "{name}/{file} differs from the reference");
            files += 1;
        }
        assert!(files >= 3, "{name}: {files} files");
    }
}

#[test]
fn a_seek_in_an_mp4_with_low_rate_flac_is_left_to_the_fallback() {
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("audio-copy-ss-{}", std::process::id()));
    let name = "flac_8k_mono.mp4";
    let input = root("crates/sme-media/tests/fixtures/audio_copy").join(name);
    assert_eq!(run(&input, Some("1"), &tmp.join(name)), Some(125), "{name}");
    assert!(!tmp.join(name).join("index.m3u8").exists());
}

#[test]
fn variable_bit_rate_mp3_is_left_to_the_fallback() {
    // The reference writes a bit rate into `esds` and `btrt` for VBR that the run does not.
    let tmp = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("audio-copy-vbr-{}", std::process::id()));
    let name = "mp3_vbr_stereo.mkv";
    let input = root("crates/sme-media/tests/fixtures/audio_copy").join(name);
    assert_eq!(run(&input, None, &tmp.join(name)), Some(125), "{name}");
    assert!(!tmp.join(name).join("index.m3u8").exists());
}
