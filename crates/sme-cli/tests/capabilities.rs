// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! CLI-02: the capability queries media servers send (`-version`, `-encoders`, `-decoders`, `-filters`, `-hwaccels`,
//! `-h filter=…`) go through `sme` to the configured FFmpeg and come back byte for byte: stdout, stderr and the exit code
//! equal those of FFmpeg run directly. Two ways: against the **reference build** (skipped with a reason when it is not on
//! this machine) and, always, against a fake FFmpeg that replays the golden outputs of `corpus/golden/capabilities/`.

#![cfg(unix)]

use std::path::{Path, PathBuf};
use std::process::{Command, Output, Stdio};

mod support;

use support::Locked;

const SME: &str = env!("CARGO_BIN_EXE_sme");

/// A capability query, the golden file its output is, and a short name.
struct Query {
    name: &'static str,
    args: &'static [&'static str],
    golden: &'static str,
}

/// The six commands of `corpus/golden/capabilities/README.md`.
const GOLDEN_QUERIES: [Query; 6] = [
    Query {
        name: "version",
        args: &["-version"],
        golden: "version.txt",
    },
    Query {
        name: "encoders",
        args: &["-hide_banner", "-encoders"],
        golden: "encoders.txt",
    },
    Query {
        name: "decoders",
        args: &["-hide_banner", "-decoders"],
        golden: "decoders.txt",
    },
    Query {
        name: "filters",
        args: &["-hide_banner", "-filters"],
        golden: "filters.txt",
    },
    Query {
        name: "hwaccels",
        args: &["-hide_banner", "-hwaccels"],
        golden: "hwaccels.txt",
    },
    Query {
        name: "h-filter",
        args: &["-hide_banner", "-h", "filter=scale_vaapi"],
        golden: "h-filter-scale_vaapi.txt",
    },
];

/// More queries a server sends or a user might (no golden file: the reference run is the expected output).
const MORE_QUERIES: [&[&str]; 14] = [
    &["-encoders"],
    &["-decoders"],
    &["-filters"],
    &["-hwaccels"],
    &["-h", "filter=scale_vaapi"],
    &["-h", "encoder=libx264"],
    &["-h", "decoder=h264"],
    &["-h", "muxer=hls"],
    &["-h", "demuxer=matroska"],
    &["-hide_banner", "-formats"],
    &["-hide_banner", "-pix_fmts"],
    &["-hide_banner", "-protocols"],
    &["-hide_banner", "-h", "filter=no_such_filter"],
    &["-hide_banner", "-buildconf"],
];

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn golden(file: &str) -> Vec<u8> {
    std::fs::read(repo().join("corpus/golden/capabilities").join(file)).expect("golden capability file")
}

/// The reference build: `SME_REFERENCE_FFMPEG`, else `tools/reference/…` in this checkout, else in the main checkout when
/// this is a git worktree (the reference build is a local download, not part of git).
fn reference_ffmpeg() -> Option<PathBuf> {
    const RELATIVE: &str = "tools/reference/jellyfin-ffmpeg-8.1.3-2/ffmpeg";
    if let Some(path) = std::env::var_os("SME_REFERENCE_FFMPEG") {
        return Some(PathBuf::from(path)).filter(|p| p.is_file());
    }
    let mut roots = vec![repo()];
    // In a worktree `.git` is a file: `gitdir: <main>/.git/worktrees/<name>`.
    if let Ok(text) = std::fs::read_to_string(repo().join(".git")) {
        if let Some(gitdir) = text.strip_prefix("gitdir: ").map(|s| PathBuf::from(s.trim())) {
            roots.extend(gitdir.ancestors().nth(3).map(Path::to_path_buf));
        }
    }
    roots.into_iter().map(|root| root.join(RELATIVE)).find(|p| p.is_file())
}

fn run_direct(program: &Path, args: &[&str]) -> Output {
    Command::new(program)
        .args(args)
        .stdin(Stdio::null())
        .output_locked()
        .expect("start the program")
}

fn run_sme(ffmpeg: &Path, args: &[&str]) -> Output {
    Command::new(SME)
        .args(args)
        .env("SME_FFMPEG_PATH", ffmpeg)
        .stdin(Stdio::null())
        .output_locked()
        .expect("start sme")
}

fn assert_same(direct: &Output, via_sme: &Output, what: &str) {
    assert_eq!(direct.status.code(), via_sme.status.code(), "{what}: exit code");
    assert_eq!(direct.stdout, via_sme.stdout, "{what}: stdout differs");
    assert_eq!(direct.stderr, via_sme.stderr, "{what}: stderr differs");
}

#[test]
fn queries_through_sme_equal_the_reference_build_and_the_golden_files() {
    let Some(reference) = reference_ffmpeg() else {
        eprintln!(
            "skipped: the reference build (tools/reference/jellyfin-ffmpeg-8.1.3-2/ffmpeg) is not on this machine; set SME_REFERENCE_FFMPEG"
        );
        return;
    };
    for query in &GOLDEN_QUERIES {
        let direct = run_direct(&reference, query.args);
        let via_sme = run_sme(&reference, query.args);
        assert_same(&direct, &via_sme, query.name);
        assert_eq!(
            direct.status.code(),
            Some(0),
            "{}: the reference build answers",
            query.name
        );
        // The golden files hold stdout and stderr together; these queries write to stdout only.
        let mut combined = via_sme.stdout.clone();
        combined.extend_from_slice(&via_sme.stderr);
        assert_eq!(
            combined,
            golden(query.golden),
            "{}: differs from corpus/golden/capabilities/{}",
            query.name,
            query.golden
        );
    }
}

#[test]
fn more_queries_through_sme_equal_the_reference_build() {
    let Some(reference) = reference_ffmpeg() else {
        eprintln!("skipped: the reference build is not on this machine; set SME_REFERENCE_FFMPEG");
        return;
    };
    for args in MORE_QUERIES {
        assert_same(
            &run_direct(&reference, args),
            &run_sme(&reference, args),
            &args.join(" "),
        );
    }
}

/// A fake FFmpeg that prints the golden file belonging to the argument list it receives, or fails with 8 otherwise.
fn replaying_fake(dir: &Path) -> PathBuf {
    let mut body = String::from("#!/bin/sh\nkey=\"$*\"\ncase \"$key\" in\n");
    for query in &GOLDEN_QUERIES {
        body.push_str(&format!(
            "  '{}') cat '{}';;\n",
            query.args.join(" "),
            repo().join("corpus/golden/capabilities").join(query.golden).display()
        ));
    }
    body.push_str("  *) echo \"fake: unexpected arguments: $key\" >&2; exit 8;;\nesac\n");
    let path = dir.join("ffmpeg");
    support::write_executable(&path, body, 0o755);
    path
}

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("sme-cap-{}-{name}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).expect("create the test folder");
    dir
}

#[test]
fn queries_reach_a_fake_ffmpeg_with_the_exact_arguments_and_return_the_golden_bytes() {
    let dir = temp_dir("replay");
    let fake = replaying_fake(&dir);
    for query in &GOLDEN_QUERIES {
        let output = run_sme(&fake, query.args);
        assert_eq!(output.status.code(), Some(0), "{}", query.name);
        assert_eq!(output.stdout, golden(query.golden), "{}: stdout", query.name);
        assert!(output.stderr.is_empty(), "{}: stderr", query.name);
    }
    // An argument the fake does not know comes back as its exit code and message: nothing is rewritten on the way.
    let output = run_sme(&fake, &["-encoders", "extra"]);
    assert_eq!(output.status.code(), Some(8));
    assert_eq!(
        String::from_utf8_lossy(&output.stderr),
        "fake: unexpected arguments: -encoders extra\n"
    );
    std::fs::remove_dir_all(dir).expect("clean up");
}

#[test]
fn golden_files_have_the_line_counts_of_their_readme() {
    for (file, lines) in [
        ("encoders.txt", 228),
        ("decoders.txt", 561),
        ("filters.txt", 566),
        ("hwaccels.txt", 9),
        ("h-filter-scale_vaapi.txt", 35),
    ] {
        assert_eq!(golden(file).iter().filter(|&&b| b == b'\n').count(), lines, "{file}");
    }
}

#[test]
fn version_without_a_configured_ffmpeg_answers_with_the_sme_version_and_never_searches_path() {
    let output = Command::new(SME)
        .arg("-version")
        .env_remove("SME_FFMPEG_PATH")
        .stdin(Stdio::null())
        .output_locked()
        .expect("start sme");
    assert_eq!(output.status.code(), Some(0));
    assert!(String::from_utf8_lossy(&output.stdout).starts_with("sme "));
    // Any other query fails closed instead of looking for an `ffmpeg` on PATH.
    let output = Command::new(SME)
        .args(["-hide_banner", "-encoders"])
        .env_remove("SME_FFMPEG_PATH")
        .stdin(Stdio::null())
        .output_locked()
        .expect("start sme");
    assert_eq!(output.status.code(), Some(125));
    assert!(output.stdout.is_empty());
}
