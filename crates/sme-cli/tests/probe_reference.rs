// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! CLI-03 against the reference ffprobe: `sme probe …` and `sme-probe …` print exactly what the reference build's `ffprobe`
//! prints (stdout, stderr and exit code) for the eight probe vectors V01 to V08 of `CLI-01-vectors-1.md`, on the tiny
//! fixtures and the synthetic corpus. With `SME_FFPROBE_PATH` unset a command SME can answer itself must give the
//! reference's stdout, and one it cannot answer must fail closed (125) with nothing on stdout. Skipped with a printed reason
//! when the reference build is not on this machine.

#![cfg(unix)]

#[path = "../../sme-media/tests/common/json.rs"]
mod json;

use json::{Json, parse_json};
use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

const SME: &str = env!("CARGO_BIN_EXE_sme");

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn fixture(name: &str) -> PathBuf {
    repo().join("crates/sme-media/tests/fixtures").join(name)
}

fn synthetic(name: &str) -> PathBuf {
    repo().join("corpus/media/synthetic").join(name)
}

/// The reference build's `ffprobe`: `SME_REFERENCE_FFPROBE`, else in this checkout, else in the main checkout when this is a
/// git worktree (the build is a local download, not part of git).
fn reference_ffprobe() -> Option<PathBuf> {
    const RELATIVE: &str = "tools/reference/jellyfin-ffmpeg-8.1.3-2/ffprobe";
    if let Some(path) = std::env::var_os("SME_REFERENCE_FFPROBE") {
        return Some(PathBuf::from(path)).filter(|p| p.is_file());
    }
    let mut roots = vec![repo()];
    if let Ok(text) = std::fs::read_to_string(repo().join(".git")) {
        if let Some(gitdir) = text.strip_prefix("gitdir: ").map(|s| PathBuf::from(s.trim())) {
            roots.extend(gitdir.ancestors().nth(3).map(Path::to_path_buf));
        }
    }
    roots.into_iter().map(|root| root.join(RELATIVE)).find(|p| p.is_file())
}

/// One vector: its ID, the options before `-i`, and the input.
struct Vector {
    id: &'static str,
    options: Vec<String>,
    input: PathBuf,
    /// The input is copied to a temporary file with this extension first (the committed fixtures have other names).
    extension: Option<&'static str>,
}

/// Every key `got` prints is in `want` at the same place and in its order, with the same value (the writer prints the fields
/// Jellyfin reads, not all of ffprobe's: `probe_json.rs` `assert_subset`).
fn subset_problem(got: &Json, want: &Json, at: &str) -> Option<String> {
    match (got, want) {
        (Json::Obj(fields), Json::Obj(want_fields)) => {
            let mut last = None;
            for (key, value) in fields {
                let Some(position) = want_fields.iter().position(|(k, _)| k == key) else {
                    return Some(format!("{at}.{key}: not in the reference output"));
                };
                if last >= Some(position) {
                    return Some(format!("{at}.{key}: out of ffprobe's order"));
                }
                last = Some(position);
                if key == "filename" {
                    continue;
                }
                if let Some((_, w)) = want_fields.get(position) {
                    if let Some(problem) = subset_problem(value, w, &format!("{at}.{key}")) {
                        return Some(problem);
                    }
                }
            }
            None
        }
        (Json::Arr(items), Json::Arr(want_items)) => {
            if items.len() != want_items.len() {
                return Some(format!(
                    "{at}: {} items, the reference has {}",
                    items.len(),
                    want_items.len()
                ));
            }
            items
                .iter()
                .zip(want_items)
                .enumerate()
                .find_map(|(i, (a, b))| subset_problem(a, b, &format!("{at}[{i}]")))
        }
        _ => (got != want).then(|| format!("{at}: {got:?} is not {want:?}")),
    }
}

/// `sme` answered itself: its stdout is the reference's, or (once the model holds every field Jellyfin reads) a
/// subset of it in order. Returns whether it was byte-identical.
fn assert_same_or_subset(got: &[u8], expected: &[u8], what: &str) -> bool {
    if got == expected {
        return true;
    }
    let parse = |bytes: &[u8]| parse_json(&String::from_utf8_lossy(bytes));
    let (Some(g), Some(w)) = (parse(got), parse(expected)) else {
        panic!("{what}: stdout differs from the reference and is not JSON");
    };
    if let Some(problem) = subset_problem(&g, &w, "") {
        panic!("{what}: stdout is not a subset of the reference's: {problem}");
    }
    false
}

fn options(parts: &[&[&str]]) -> Vec<String> {
    parts.iter().flat_map(|p| p.iter().map(|s| (*s).to_owned())).collect()
}

/// V01 to V08 of `CLI-01-vectors-1.md`.
fn vectors() -> Vec<Vector> {
    const COMMON: &[&str] = &["-v", "warning", "-threads", "0", "-print_format", "json"];
    const LIVE: &[&str] = &["-analyzeduration", "3000000"];
    const FULL: &[&str] = &["-show_streams", "-show_chapters", "-show_format"];
    const PLAIN: &[&str] = &["-show_streams", "-show_format"];
    let vector = |id, options, input: PathBuf, extension| Vector {
        id,
        options,
        input,
        extension,
    };
    vec![
        vector("V01", options(&[COMMON, FULL]), fixture("h264_aac.mkv"), None),
        vector("V02", options(&[LIVE, COMMON, FULL]), fixture("h264_aac.mp4"), None),
        vector(
            "V03",
            options(&[LIVE, &["-probesize", "5000000"], COMMON, PLAIN]),
            fixture("vp9_opus.webm"),
            None,
        ),
        vector("V04", options(&[COMMON, PLAIN]), fixture("h264_aac.mp4"), Some("m4a")),
        vector("V05", options(&[COMMON, FULL]), fixture("mov_qt.mov"), None),
        vector("V06", options(&[COMMON, PLAIN]), synthetic("opus_stereo.mka"), None),
        vector("V07", options(&[COMMON, PLAIN]), synthetic("ogg_stereo.ogg"), None),
        vector("V08", options(&[COMMON, PLAIN]), fixture("h264_aac.ts"), None),
    ]
}

struct Temp(PathBuf);

impl Temp {
    fn new(name: &str) -> Self {
        let dir = std::env::temp_dir().join(format!("sme-probe-ref-{}-{name}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).expect("create the test folder");
        Self(dir)
    }
}

impl Drop for Temp {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn run(program: &Path, args: &[String], ffprobe: Option<&Path>) -> Output {
    let mut command = Command::new(program);
    command.args(args).stdin(Stdio::null());
    match ffprobe {
        Some(path) => command.env("SME_FFPROBE_PATH", path),
        None => command.env_remove("SME_FFPROBE_PATH"),
    };
    command.output().expect("start the program")
}

fn args_of(vector: &Vector, input: &Path, prefix: &[&str]) -> Vec<String> {
    let mut args: Vec<String> = prefix.iter().map(|s| (*s).to_owned()).collect();
    args.extend(vector.options.iter().cloned());
    args.push("-i".to_owned());
    args.push(input.display().to_string());
    args
}

#[test]
fn sme_probe_prints_what_the_reference_ffprobe_prints_for_v01_to_v08() {
    let Some(reference) = reference_ffprobe() else {
        eprintln!("skipped: the reference ffprobe is not on this machine; set SME_REFERENCE_FFPROBE");
        return;
    };
    let temp = Temp::new("vectors");
    let sme_probe = temp.0.join("sme-probe");
    std::os::unix::fs::symlink(SME, &sme_probe).expect("link named sme-probe");
    let mut compared = 0;
    for vector in vectors() {
        if !vector.input.is_file() {
            eprintln!(
                "{}: skipped, {} is not on this machine",
                vector.id,
                vector.input.display()
            );
            continue;
        }
        let input = match vector.extension {
            Some(extension) => {
                let copy = temp.0.join(format!("in.{extension}"));
                std::fs::copy(&vector.input, &copy).expect("copy the input");
                copy
            }
            None => vector.input.clone(),
        };
        let expected = run(&reference, &args_of(&vector, &input, &[]), None);
        assert!(
            expected.status.success(),
            "{}: the reference reads the input",
            vector.id
        );

        // Fallback configured: every route gives the reference's output.
        for (label, program, prefix) in [
            ("sme probe", Path::new(SME), &["probe"][..]),
            ("sme-probe", sme_probe.as_path(), &[][..]),
        ] {
            let got = run(program, &args_of(&vector, &input, prefix), Some(&reference));
            assert_eq!(
                got.status.code(),
                expected.status.code(),
                "{} {label}: exit code",
                vector.id
            );
            assert_same_or_subset(&got.stdout, &expected.stdout, &format!("{} {label}", vector.id));
            assert_eq!(got.stderr, expected.stderr, "{} {label}: stderr", vector.id);
        }

        // No fallback configured: SME answers itself with the reference's bytes, or fails closed with nothing on stdout.
        let alone = run(Path::new(SME), &args_of(&vector, &input, &["probe"]), None);
        match alone.status.code() {
            Some(0) => {
                let same = assert_same_or_subset(&alone.stdout, &expected.stdout, vector.id);
                eprintln!(
                    "{}: answered by sme itself, {}",
                    vector.id,
                    if same {
                        "byte-identical"
                    } else {
                        "a subset of the reference's output in order"
                    }
                );
            }
            Some(125) => {
                assert!(alone.stdout.is_empty(), "{}: output before failing closed", vector.id);
                eprintln!("{}: not answered by sme yet (falls back to ffprobe)", vector.id);
            }
            other => panic!("{}: unexpected exit code {other:?}", vector.id),
        }
        compared += 1;
    }
    assert!(compared >= 5, "only {compared} vectors had their inputs");
}

#[test]
fn indexed_avi_matches_the_golden_without_fallback() {
    let output = Command::new(SME)
        .current_dir(fixture("riff"))
        .env_remove("SME_FFPROBE_PATH")
        .args([
            "probe",
            "-v",
            "error",
            "-show_streams",
            "-show_chapters",
            "-show_format",
            "-of",
            "json",
            "avi_mpeg4_mp3.avi",
        ])
        .output()
        .expect("run the native probe");
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let expected = include_str!("../../../corpus/golden/fixtures-ffprobe/avi_mpeg4_mp3.avi.json");
    assert_eq!(
        parse_json(&String::from_utf8_lossy(&output.stdout)).expect("native probe JSON"),
        parse_json(expected).expect("reference probe JSON"),
    );
}

#[test]
fn v07_and_v08_are_never_answered_by_sme_itself() {
    // Ogg and MPEG-TS are outside the first slice's containers (E-06): without a fallback the command fails closed.
    for vector in vectors().into_iter().filter(|v| v.id == "V07" || v.id == "V08") {
        if !vector.input.is_file() {
            continue;
        }
        let out = run(Path::new(SME), &args_of(&vector, &vector.input, &["probe"]), None);
        assert_eq!(out.status.code(), Some(125), "{}", vector.id);
        assert!(out.stdout.is_empty());
    }
}

#[test]
fn a_command_that_is_not_an_ffprobe_command_line_reaches_the_fallback_unchanged() {
    let Some(reference) = reference_ffprobe() else {
        eprintln!("skipped: the reference ffprobe is not on this machine");
        return;
    };
    for args in [
        vec!["-version".to_owned()],
        vec!["-h".to_owned()],
        vec![
            "-v".to_owned(),
            "error".to_owned(),
            "-i".to_owned(),
            "/no/such/file.mkv".to_owned(),
        ],
    ] {
        let expected = run(&reference, &args, None);
        let mut with_probe = vec!["probe".to_owned()];
        with_probe.extend(args.clone());
        let got = run(Path::new(SME), &with_probe, Some(&reference));
        assert_eq!(got.status.code(), expected.status.code(), "{args:?}: exit code");
        assert_eq!(got.stdout, expected.stdout, "{args:?}: stdout");
        assert_eq!(got.stderr, expected.stderr, "{args:?}: stderr");
    }
}

#[test]
fn flv_probe_uses_the_last_tag_when_metadata_has_no_duration() {
    let path = fixture("flv/flv_meta_no_duration.flv");
    let args = options(&[
        &["probe", "-v", "error", "-show_streams", "-show_format", "-of", "json"],
        &[path.to_str().expect("fixture path")],
    ]);
    let output = run(Path::new(SME), &args, None);
    assert!(output.status.success(), "{}", String::from_utf8_lossy(&output.stderr));
    assert!(output.stderr.is_empty());
    let json = String::from_utf8(output.stdout).expect("UTF-8 probe output");
    assert!(json.contains(r#""format_name": "flv""#));
    assert!(json.contains(r#""codec_name": "h264""#));
    assert!(json.contains(r#""codec_name": "aac""#));
    assert!(json.contains(r#""duration": "0.228000""#));
}
