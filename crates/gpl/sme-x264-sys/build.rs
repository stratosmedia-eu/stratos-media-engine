// SPDX-License-Identifier: GPL-2.0-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Finds the pinned x264 build (scripts/native-libs.sh --with-x264, commit 0480cb05), checks `X264_BUILD`, probes the
//! struct layout of its header (probe/layout.c, compiled with the system C compiler) and tells Cargo to link it
//! statically. Nothing is downloaded or built here (D-25).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The x264 API these declarations are written for (E-11 D2: jellyfin-ffmpeg's pin, `x264 - core 165`).
const X264_BUILD: u32 = 165;

fn main() {
    println!("cargo:rerun-if-env-changed=SME_NATIVE_DIR");
    println!("cargo:rerun-if-env-changed=XDG_CACHE_HOME");
    println!("cargo:rerun-if-changed=probe/layout.c");
    let rid = rid();
    let prefix = native_dir().join("prefix").join(&rid).join("gpl");
    let include = prefix.join("include");
    let header = include.join("x264.h");
    if !header.is_file() {
        fail(&format!(
            "x264.h not found under {}; run `bash scripts/native-libs.sh {rid} --with-x264` first (or set SME_NATIVE_DIR)",
            include.display()
        ));
    }
    println!("cargo:rerun-if-changed={}", prefix.join("../gpl.stamp").display());
    check_build(&header);
    probe_layout(&include);
    println!("cargo:rustc-link-search=native={}", prefix.join("lib").display());
    println!("cargo:rustc-link-lib=static=x264");
    println!("cargo:rustc-link-lib=dylib=pthread");
    println!("cargo:rustc-link-lib=dylib=m");
    println!("cargo:rustc-link-lib=dylib=dl");
}

fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1);
}

fn rid() -> String {
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    match (os.as_str(), arch.as_str()) {
        ("linux", "x86_64") => "linux-x64".to_owned(),
        _ => fail(&format!("no native x264 build for {os}/{arch} yet (only linux-x64)")),
    }
}

/// `$SME_NATIVE_DIR`, else the per-user cache the native build script also defaults to.
fn native_dir() -> PathBuf {
    if let Some(dir) = env::var_os("SME_NATIVE_DIR") {
        return PathBuf::from(dir);
    }
    let cache = env::var_os("XDG_CACHE_HOME")
        .map(PathBuf::from)
        .or_else(|| env::var_os("HOME").map(|home| PathBuf::from(home).join(".cache")))
        .unwrap_or_else(|| fail("neither SME_NATIVE_DIR nor HOME is set"));
    cache.join("stratos-media-engine").join("native")
}

fn check_build(header: &Path) {
    let text = fs::read_to_string(header).unwrap_or_else(|e| fail(&format!("{}: {e}", header.display())));
    let found = text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("#define") && words.next() == Some("X264_BUILD"))
            .then(|| words.next().and_then(|v| v.parse::<u32>().ok()))
            .flatten()
    });
    if found != Some(X264_BUILD) {
        fail(&format!(
            "X264_BUILD is {found:?} in {}, the declarations are for {X264_BUILD}",
            header.display()
        ));
    }
}

fn probe_layout(include: &Path) {
    let out = PathBuf::from(env::var_os("OUT_DIR").unwrap_or_else(|| fail("OUT_DIR not set")));
    let exe = out.join("layout-probe");
    let cc = env::var_os("CC").unwrap_or_else(|| "cc".into());
    let status = Command::new(&cc)
        .arg("-I")
        .arg(include)
        .arg("probe/layout.c")
        .arg("-o")
        .arg(&exe)
        .status()
        .unwrap_or_else(|e| fail(&format!("cannot run the C compiler {cc:?}: {e}")));
    if !status.success() {
        fail("the layout probe did not compile against x264.h");
    }
    let output = Command::new(&exe)
        .output()
        .unwrap_or_else(|e| fail(&format!("cannot run the layout probe: {e}")));
    if !output.status.success() {
        fail("the layout probe failed");
    }
    fs::write(out.join("layout.rs"), &output.stdout).unwrap_or_else(|e| fail(&format!("layout.rs: {e}")));
}
