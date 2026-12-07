// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! SUB-05: Jellyfin's explicit Matroska attachment extraction (`(-dump_attachment:IDX <path>)+ -i <file>
//! [-t 0 -f null null]`), routing, fail-closed fallbacks, and byte-exact extraction from `mkv_pgs_ass_font.mkv`.

use sme_cli::route::{Family, Route, route_args};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures")
}

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn route(text: &str) -> Route {
    route_args(&args(text))
}

fn sme(arguments: &[String]) -> i32 {
    let status = Command::new(SME)
        .args(arguments)
        .env_remove("SME_FFMPEG_PATH")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("runs");
    status.code().unwrap_or(-1)
}

#[test]
fn route_serves_explicit_dump_attachment_forms_and_refuses_unsafe_or_unknown() {
    for good in [
        "ffmpeg -dump_attachment:3 /cache/font.ttf -i /m/film.mkv -t 0 -f null null",
        "ffmpeg -y -dump_attachment:3 /cache/a.ttf -dump_attachment:4 /cache/b.otf -i /m/film.mkv -t 0 -f null null",
        "ffmpeg -dump_attachment:1 /cache/font.ttf -i /m/subs.mks",
        "ffmpeg -hide_banner -v error -dump_attachment:2 /cache/a.ttf -i /m/film.webm -f null -t 0 null",
    ] {
        assert_eq!(route(good), Route::Handled(Family::AttachmentDump), "{good}");
    }
    for bad in [
        // `-dump_attachment:t ""` takes names from the media file: must fall back (security.md).
        r#"ffmpeg -dump_attachment:t "" -y -i /m/film.mkv -t 0 -f null null"#,
        "ffmpeg -dump_attachment /cache/font.ttf -i /m/film.mkv -t 0 -f null null",
        "ffmpeg -dump_attachment:s:0 /cache/font.ttf -i /m/film.mkv -t 0 -f null null",
        "ffmpeg -dump_attachment:3 - -i /m/film.mkv -t 0 -f null null",
        "ffmpeg -dump_attachment:3 /cache/font.ttf -i /m/film.mp4 -t 0 -f null null",
        "ffmpeg -dump_attachment:3 /cache/font.ttf -i /m/film.mkv -t 1 -f null null",
        "ffmpeg -dump_attachment:3 /cache/font.ttf -i /m/film.mkv -t 0 -f mp4 out.mp4",
        "ffmpeg -y -n -dump_attachment:3 /cache/font.ttf -i /m/film.mkv -t 0 -f null null",
        "ffmpeg -dump_attachment:3 /cache/font.ttf -f concat -i /m/film.mkv -t 0 -f null null",
    ] {
        assert!(matches!(route(bad), Route::Fallback(_)), "{bad}");
    }
}

#[test]
fn dump_attachment_extracts_exact_bytes_and_falls_back_on_non_attachment_or_existing_without_y() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("attachment-dump-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");

    // `mkv_pgs_ass_font.mkv` has 4 tracks (0: video, 1: audio, 2: PGS, 3: ASS) and 1 attachment (stream 4: font).
    let input = fixtures().join("mkv_pgs_ass_font.mkv");
    let expected = {
        let bytes = std::fs::read(&input).expect("fixture");
        let mut src = sme_media::source::SliceSource::new(&bytes);
        let probed = sme_media::matroska::probe::probe_detailed(&mut src).expect("probe");
        assert!(probed.attachments.complete);
        assert_eq!(probed.tracks.len(), 4);
        assert_eq!(probed.attachments.files.len(), 1);
        let mut buf = Vec::new();
        assert!(
            sme_media::matroska::attachments::copy_attachment_data(&mut src, &probed.attachments.files[0], &mut buf)
                .expect("copy")
        );
        buf
    };

    // With `-t 0 -f null null`: extracts exact bytes and exits 0.
    let out1 = dir.join("extracted.ttf");
    let cmd1 = args(&format!(
        "-dump_attachment:4 {} -i {} -t 0 -f null null",
        out1.display(),
        input.display()
    ));
    assert_eq!(sme(&cmd1), 0);
    assert_eq!(std::fs::read(&out1).expect("written"), expected);

    // Without `-y` when target already exists: falls back (exit 125) and keeps existing bytes untouched.
    std::fs::write(&out1, b"SENTINEL").expect("sentinel");
    assert_eq!(sme(&cmd1), 125);
    assert_eq!(std::fs::read(&out1).expect("kept"), b"SENTINEL");

    // With `-y`: overwrites cleanly.
    let cmd_y = args(&format!(
        "-y -dump_attachment:4 {} -i {} -t 0 -f null null",
        out1.display(),
        input.display()
    ));
    assert_eq!(sme(&cmd_y), 0);
    assert_eq!(std::fs::read(&out1).expect("overwritten"), expected);

    // Without `-t 0 -f null null`: writes exact bytes and exits 1 (matching FFmpeg's exit code).
    let out2 = dir.join("no_null.ttf");
    let cmd2 = args(&format!("-dump_attachment:4 {} -i {}", out2.display(), input.display()));
    assert_eq!(sme(&cmd2), 1);
    assert_eq!(std::fs::read(&out2).expect("written"), expected);

    // Non-attachment stream indices (0 = video, 3 = ASS) and out-of-range index (9): fall back without creating files.
    for idx in [0usize, 3, 9] {
        let bad_out = dir.join(format!("bad_{idx}.bin"));
        let cmd = args(&format!(
            "-dump_attachment:{idx} {} -i {} -t 0 -f null null",
            bad_out.display(),
            input.display()
        ));
        assert_eq!(sme(&cmd), 125, "idx {idx}");
        assert!(!bad_out.exists(), "idx {idx}");
    }
}
