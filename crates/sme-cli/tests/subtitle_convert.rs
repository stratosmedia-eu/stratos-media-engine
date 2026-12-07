// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Jellyfin's external subtitle conversion (`SubtitleEncoder.ConvertTextSubtitleToSrtInternal`) run by the
//! engine, with the output compared to the reference's (`crates/sme-media/tests/fixtures/to_srt/<format>/`), and
//! everything not proven equal sent to the fallback before the output exists.

use sme_cli::route::{FallbackReason, Family, Route, route_args};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/to_srt")
}

fn args(text: &str) -> Vec<String> {
    text.split_whitespace().map(str::to_owned).collect()
}

fn route(text: &str) -> Route {
    route_args(&args(text))
}

/// Runs `sme` without a fallback FFmpeg (so a command that is not served fails closed with exit 125).
fn sme(arguments: &[String]) -> i32 {
    let out = Command::new(SME)
        .args(arguments)
        .env_remove("SME_FFMPEG_PATH")
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .status()
        .expect("runs");
    out.code().unwrap_or(-1)
}

#[test]
fn route_serves_jellyfins_conversion_with_and_without_the_character_set() {
    for line in [
        "ffmpeg -y -i a.srt -c:s srt out.srt",
        "ffmpeg -y  -sub_charenc UTF-8 -i /m/a.vtt -c:s srt /cache/x.srt",
        "ffmpeg -y -sub_charenc utf8 -i a.SMI -c:s srt out.srt",
        "ffmpeg -y -sub_charenc windows-1252 -i a.srt -c:s srt out.srt",
        "ffmpeg -y -sub_charenc ISO-8859-16 -i a.srt -c:s srt out.srt",
        "ffmpeg -y -sub_charenc UTF-16LE -i a.srt -c:s srt out.srt",
        "ffmpeg -y -i a.STL -c:s srt out.srt",
        "ffmpeg -y -i a.JSS -c:s srt out.srt",
    ] {
        assert_eq!(route(line), Route::Handled(Family::SubtitleToSrt), "{line}");
    }
}

#[test]
fn route_refuses_what_the_conversion_does_not_reproduce() {
    for line in [
        "ffmpeg -i a.srt -c:s srt out.srt",
        "ffmpeg -y -sub_charenc ISO-8859-12 -i a.srt -c:s srt out.srt",
        "ffmpeg -y -sub_charenc UTF-8 -sub_charenc windows-1252 -i a.srt -c:s srt out.srt",
        "ffmpeg -y -i a.ass -c:s srt out.srt",
        "ffmpeg -y -i a.srt -c:s ass out.ass",
        "ffmpeg -y -i a.srt -c:s srt out.vtt",
        "ffmpeg -y -i a.srt -c:s srt -map 0:s:0 out.srt",
        "ffmpeg -y -i http://127.0.0.1:1/a.srt -c:s srt out.srt",
        "ffmpeg -y -i a.srt -c:s srt -",
        "ffmpeg -y -i a.srt -i b.srt -c:s srt out.srt",
        "ffmpeg -y -ss 5 -i a.srt -c:s srt out.srt",
    ] {
        assert!(matches!(route(line), Route::Fallback(_)), "{line}");
    }
}

#[test]
fn served_files_equal_the_reference_and_the_rest_fail_closed() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("subtitle-convert-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let (mut served, mut closed) = (0, 0);
    for (format, ext, name) in [
        ("srt", "srt", "basic"),
        ("srt", "srt", "unsorted"),
        ("webvtt", "vtt", "basic"),
        ("sami", "smi", "plain_two_lines"),
        ("microdvd", "sub", "basic"),
        ("lrc", "lrc", "basic"),
        ("subviewer", "sub", "basic"),
        ("stl", "stl", "basic"),
        ("stl", "stl", "bars"),
        ("mpsub", "sub", "basic"),
        ("mpsub", "sub", "neg_shift"),
        ("jacosub", "jss", "basic"),
        ("jacosub", "jss", "at_frames"),
        ("srt", "srt", "italic"),
        ("srt", "srt", "latin1"),
        ("stl", "stl", "direct_tie"),
        ("stl", "stl", "last_neg_dur"),
        ("mpsub", "sub", "low_score_fps"),
        ("mpsub", "sub", "zero_half_neg"),
        ("jacosub", "jss", "vplayer_tie"),
        ("jacosub", "jss", "crlf"),
    ] {
        let input = fixtures().join(format).join(format!("{name}.{ext}"));
        let out = dir.join(format!("{format}_{name}.srt"));
        let arguments = args(&format!(
            "-y -sub_charenc UTF-8 -i {} -c:s srt {}",
            input.display(),
            out.display()
        ));
        let code = sme(&arguments);
        match std::fs::read(fixtures().join(format).join(format!("{name}.expected_utf8"))) {
            Ok(expected) if code == 0 => {
                assert_eq!(std::fs::read(&out).expect("written"), expected, "{format}/{name}");
                served += 1;
            }
            _ => {
                assert_eq!(code, 125, "{format}/{name}: not served, no fallback configured");
                assert!(!out.exists(), "{format}/{name}: nothing written before the fallback");
                closed += 1;
            }
        }
    }
    assert!(served >= 8 && closed >= 4, "served {served}, failed closed {closed}");
}

#[test]
fn an_output_folder_that_is_not_there_goes_to_the_fallback() {
    let input = fixtures().join("srt/basic.srt");
    let arguments = args(&format!("-y -i {} -c:s srt /no/such/folder/out.srt", input.display()));
    assert_eq!(sme(&arguments), 125);
}

fn extract_fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/extract_subs")
}

fn extraction(input: &str, outputs: &[(usize, &str)]) -> String {
    let mut line = format!("ffmpeg -y -i {input}");
    for (stream, out) in outputs {
        line.push_str(&format!(" -map 0:{stream} -an -vn -c:s copy -flush_packets 1 {out}"));
    }
    line
}

#[test]
fn route_serves_jellyfins_extraction_line_and_refuses_variants() {
    let line = extraction("/m/film.mkv", &[(2, "/c/a.srt"), (3, "/c/b.ass")]);
    assert_eq!(route(&line), Route::Handled(Family::SubtitleExtract));
    for sup in [
        line.replace("/c/b.ass", "/c/b.sup"),
        line.replace("/c/b.ass", "-f sup /c/b.sup"),
    ] {
        assert_eq!(route(&sup), Route::Handled(Family::SubtitleExtract), "{sup}");
    }
    for bad in [
        line.replace("-flush_packets 1", "-flush_packets 0"),
        line.replace("-c:s copy", "-c:s srt"),
        line.replace("-c:s copy", "-c:s copy -f matroska"),
        line.replace("/c/b.ass", "/c/b.idx"),
        line.replace("/c/b.ass", "/c/b.sub"),
        line.replace("/c/b.ass", "-f sup /c/b.ass"),
        line.replace("-an ", ""),
        line.replace("/m/film.mkv", "/m/film.avi"),
        line.replace("-y ", ""),
        line.replace("-map 0:3", "-map 0:s:0"),
        line.replace("-map 0:3", "-map 1:3"),
    ] {
        assert!(matches!(route(&bad), Route::Fallback(_)), "{bad}");
    }
}

#[test]
fn extraction_equals_the_reference_for_one_track_and_for_several_in_one_command() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("subtitle-extract-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let input = extract_fixtures().join("four_tracks.mkv");
    let outputs: Vec<(usize, String)> = [(1, "ass"), (2, "ass"), (3, "srt"), (4, "ass")]
        .iter()
        .map(|(i, ext)| (*i, dir.join(format!("out{i}.{ext}")).display().to_string()))
        .collect();
    let refs: Vec<(usize, &str)> = outputs.iter().map(|(i, p)| (*i, p.as_str())).collect();
    let arguments = args(&extraction(&input.display().to_string(), &refs));
    assert_eq!(sme(&arguments[1..]), 0);
    for (i, path) in &outputs {
        let ext = path.rsplit('.').next().expect("ext");
        let expected = std::fs::read(extract_fixtures().join(format!("four_tracks.{i}.{ext}"))).expect("answer");
        assert_eq!(std::fs::read(path).expect("written"), expected, "stream {i}");
    }
    // A video stream, a stream the file lacks or a name that does not fit the track: nothing is written.
    for bad in [(0, "v.srt"), (9, "x.srt"), (1, "wrong.srt")] {
        let out = dir.join(bad.1);
        let line = extraction(&input.display().to_string(), &[(bad.0, &out.display().to_string())]);
        assert_eq!(sme(&args(&line)[1..]), 125, "{bad:?}");
        assert!(!out.exists());
    }
}

#[test]
fn mov_text_tracks_of_mp4_are_converted_with_srt_and_the_rest_fail_closed() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("subtitle-mov-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let input = extract_fixtures().join("mov_two.mp4");
    let outputs = [(1, dir.join("a.srt")), (2, dir.join("b.srt"))];
    let mut line = format!("-y -i {}", input.display());
    for (stream, out) in &outputs {
        line.push_str(&format!(
            " -map 0:{stream} -an -vn -c:s srt -flush_packets 1 {}",
            out.display()
        ));
    }
    assert_eq!(sme(&args(&line)), 0);
    for (stream, out) in &outputs {
        let expected = std::fs::read(extract_fixtures().join(format!("mov_two.{stream}.srt"))).expect("answer");
        assert_eq!(std::fs::read(out).expect("written"), expected, "stream {stream}");
    }
    // Styled text, and `copy` of a `mov_text` track, are left to FFmpeg.
    let styled = extract_fixtures().join("mov_markup.mp4");
    let out = dir.join("styled.srt");
    let line = format!(
        "-y -i {} -map 0:1 -an -vn -c:s srt -flush_packets 1 {}",
        styled.display(),
        out.display()
    );
    assert_eq!(sme(&args(&line)), 125);
    assert!(!out.exists());
    let line = format!(
        "-y -i {} -map 0:1 -an -vn -c:s copy -flush_packets 1 {}",
        input.display(),
        out.display()
    );
    assert_eq!(sme(&args(&line)), 125);
}

fn encode_fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/reencode_subs")
}

#[test]
fn route_serves_stratos_embedded_subtitle_line_and_refuses_variants() {
    for (codec, format) in [("webvtt", "webvtt"), ("subrip", "srt"), ("ass", "ass")] {
        let line = format!("ffmpeg -y -i /m/film.mkv -map 0:2 -c:s {codec} -f {format} /c/sub.vtt.part");
        assert_eq!(route(&line), Route::Handled(Family::SubtitleEncode), "{line}");
    }
    let line = "ffmpeg -y -i /m/film.mkv -map 0:2 -c:s webvtt -f webvtt /c/sub.vtt.part";
    for bad in [
        line.replace("-f webvtt", "-f srt"),
        line.replace("-c:s webvtt", "-c:s srt"),
        line.replace("-y ", ""),
        line.replace("-map 0:2", "-map 0:s:0"),
        line.replace("-map 0:2 ", ""),
        line.replace("-f webvtt", "-f webvtt -flush_packets 1"),
        line.replace("/m/film.mkv", "/m/film.avi"),
        line.replace("/c/sub.vtt.part", "-"),
    ] {
        assert!(matches!(route(&bad), Route::Fallback(_)), "{bad}");
    }
}

#[test]
fn reencoding_equals_the_reference_and_what_is_not_proven_fails_closed() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("subtitle-encode-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let cases = [
        ("mkv_srt.srt_basic.mkv", "webvtt", "webvtt"),
        ("mkv_srt.srt_italic.mkv", "webvtt", "webvtt"),
        ("mkv_srt.srt_basic.mkv", "subrip", "srt"),
        ("mkv_srt.srt_basic.mkv", "ass", "ass"),
        ("mkv_ass16.ass_basic.mkv", "webvtt", "webvtt"),
        ("mkv_ass16.ass_italic_style.mkv", "webvtt", "webvtt"),
        ("mkv_vtt.vtt_markup.mkv", "webvtt", "webvtt"),
        ("mkv_vtt.vtt_basic.mkv", "ass", "ass"),
        ("mp4_movtext.srt_basic.mp4", "webvtt", "webvtt"),
        // Line ends inside the cues of a SubRip track (Stratos's Dr. No).
        ("mkv_son01.crlf_inside.mkv", "webvtt", "webvtt"),
        ("mkv_son01.crlf_inside.mkv", "subrip", "srt"),
        ("mkv_son01.cr_alone.mkv", "ass", "ass"),
        ("mkv_son01.mixed.mkv", "webvtt", "webvtt"),
        ("mkv_son01.markup_with_cr.mkv", "webvtt", "webvtt"),
        ("mkv_son01.blank_line_cut.mkv", "subrip", "srt"),
        ("mkv_srt.srt_italic.mkv", "subrip", "srt"),
        ("mkv_srt.srt_font.mkv", "subrip", "srt"),
        ("mkv_vtt.vtt_markup.mkv", "subrip", "srt"),
        ("mkv_ass.ass_styles.mkv", "subrip", "srt"),
        ("mkv_ass.ass_red_style.mkv", "subrip", "srt"),
        ("mkv_ass16.ass_tags.mkv", "subrip", "srt"),
        ("mkv_son01.space_edges.mkv", "subrip", "srt"),
        ("mkv_son01.markup_with_cr.mkv", "subrip", "srt"),
        ("mkv_son01.only_crlf.mkv", "subrip", "srt"),
        ("mkv_son01.empty_after_cut.mkv", "subrip", "srt"),
        ("mkv_srt.srt_italic.mkv", "ass", "ass"),
        ("mkv_srt.srt_font.mkv", "ass", "ass"),
        ("mkv_srt.srt_markup.mkv", "ass", "ass"),
        ("mkv_srt.srt_entity.mkv", "ass", "ass"),
        ("mkv_vtt.vtt_markup.mkv", "ass", "ass"),
        ("mkv_son01.space_edges.mkv", "ass", "ass"),
        ("mkv_son01.markup_with_cr.mkv", "ass", "ass"),
        ("mkv_son01.only_crlf.mkv", "ass", "ass"),
        ("mkv_son01.empty_after_cut.mkv", "ass", "ass"),
    ];
    for (file, codec, format) in cases {
        let out = dir.join(format!("{file}.{format}.part"));
        let line = format!(
            "-y -i {} -map 0:1 -c:s {codec} -f {format} {}",
            encode_fixtures().join(file).display(),
            out.display()
        );
        assert_eq!(sme(&args(&line)), 0, "{file} {format}");
        let answer = encode_fixtures().join(format!("{}.{format}", &file[..file.len() - 4]));
        assert_eq!(
            std::fs::read(&out).expect("written"),
            std::fs::read(answer).expect("answer"),
            "{file}"
        );
    }
    // Styled MP4 mov_text and a non-subtitle stream are left to FFmpeg.
    for (file, stream, codec, format) in [
        ("mp4_movtext.srt_italic.mp4", 1, "webvtt", "webvtt"),
        ("mp4_movtext.srt_italic.mp4", 1, "subrip", "srt"),
        ("mp4_movtext.srt_italic.mp4", 1, "ass", "ass"),
        ("mkv_srt.srt_basic.mkv", 0, "webvtt", "webvtt"),
    ] {
        let out = dir.join("styled.part");
        let line = format!(
            "-y -i {} -map 0:{stream} -c:s {codec} -f {format} {}",
            encode_fixtures().join(file).display(),
            out.display()
        );
        assert_eq!(sme(&args(&line)), 125, "{file} {codec}");
        assert!(!out.exists());
    }
}

/// Stratos's fallback shape 2 (158 lines): its one-pass extraction writes every text track in one run;
/// real films gave 23 to 27 outputs.
#[test]
fn route_serves_up_to_sixty_four_reencoded_outputs_in_one_run() {
    let one = "-map 0:2 -c:s webvtt -f webvtt /c/sub.vtt.part";
    for count in [2, 4, 16, 27, 64] {
        let line = format!("ffmpeg -y -i /m/film.mkv {}", vec![one; count].join(" "));
        assert_eq!(route(&line), Route::Handled(Family::SubtitleEncode), "{count} outputs");
    }
    let line = format!("ffmpeg -y -i /m/film.mkv {}", vec![one; 65].join(" "));
    assert_eq!(route(&line), Route::Fallback(FallbackReason::WrongFileCount));
    let bad = format!("ffmpeg -y -i /m/film.mkv {one} -map 0:3 -c:s webvtt -f srt /c/b.part");
    assert!(matches!(route(&bad), Route::Fallback(_)), "{bad}");
}

#[test]
fn several_outputs_equal_the_reference_and_one_unproven_track_writes_none() {
    let dir = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join(format!("subtitle-encode-many-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("folder");
    let input = encode_fixtures().join("mkv_srt.srt_basic.mkv");
    let (vtt, srt) = (dir.join("a.vtt.part"), dir.join("b.srt.part"));
    let line = format!(
        "-y -i {} -map 0:1 -c:s webvtt -f webvtt {} -map 0:1 -c:s subrip -f srt {}",
        input.display(),
        vtt.display(),
        srt.display()
    );
    assert_eq!(sme(&args(&line)), 0);
    for (out, ext) in [(&vtt, "webvtt"), (&srt, "srt")] {
        let answer = encode_fixtures().join(format!("mkv_srt.srt_basic.{ext}"));
        assert_eq!(
            std::fs::read(out).expect("written"),
            std::fs::read(answer).expect("answer"),
            "{ext}"
        );
    }
    // The second output maps the audio stream: the whole run goes to FFmpeg and the first file is not written either.
    let (first, second) = (dir.join("c.vtt.part"), dir.join("d.vtt.part"));
    let line = format!(
        "-y -i {} -map 0:1 -c:s webvtt -f webvtt {} -map 0:0 -c:s webvtt -f webvtt {}",
        input.display(),
        first.display(),
        second.display()
    );
    assert_eq!(sme(&args(&line)), 125);
    assert!(!first.exists() && !second.exists());
}
