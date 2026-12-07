// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Finds the pinned libavcodec/libavutil build (scripts/native-libs.sh), checks its version, probes the struct layout
//! of its headers (probe/layout.c, compiled with the system C compiler) and tells Cargo how to link it. Nothing is
//! downloaded or built here (D-25: the native build script does that, once, before Cargo runs).

use std::env;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

/// The ABI this crate's declarations are written for (E-11: FFmpeg n8.1.3).
const AVCODEC_MAJOR: u32 = 62;
const AVUTIL_MAJOR: u32 = 60;

fn main() {
    println!("cargo:rerun-if-env-changed=SME_NATIVE_DIR");
    println!("cargo:rerun-if-env-changed=XDG_CACHE_HOME");
    println!("cargo:rerun-if-changed=probe/layout.c");
    let rid = rid();
    let prefix = native_dir().join("prefix").join(&rid).join("lgpl");
    let include = prefix.join("include");
    let lib = prefix.join("lib");
    if !include.join("libavcodec/avcodec.h").is_file() {
        fail(&format!(
            "libavcodec headers not found under {}; run `bash scripts/native-libs.sh {rid}` first (or set SME_NATIVE_DIR)",
            include.display()
        ));
    }
    println!("cargo:rerun-if-changed={}", prefix.join("../lgpl.stamp").display());
    check_major(
        &include.join("libavcodec/version_major.h"),
        "LIBAVCODEC_VERSION_MAJOR",
        AVCODEC_MAJOR,
    );
    check_major(
        &include.join("libavutil/version.h"),
        "LIBAVUTIL_VERSION_MAJOR",
        AVUTIL_MAJOR,
    );
    probe_layout(&include);
    println!("cargo:rustc-link-search=native={}", lib.display());
    if env::var_os("CARGO_FEATURE_DYNAMIC_LIBAV").is_some() {
        println!("cargo:rustc-link-lib=dylib=avcodec");
        println!("cargo:rustc-link-lib=dylib=avutil");
    } else {
        println!("cargo:rustc-link-lib=static=avcodec");
        println!("cargo:rustc-link-lib=static=avutil");
    }
    println!("cargo:rustc-link-lib=dylib=pthread");
    println!("cargo:rustc-link-lib=dylib=m");
    println!("cargo:include={}", include.display());
}

fn fail(message: &str) -> ! {
    eprintln!("error: {message}");
    std::process::exit(1);
}

/// The RID the native build script names its prefix after.
fn rid() -> String {
    let arch = env::var("CARGO_CFG_TARGET_ARCH").unwrap_or_default();
    let os = env::var("CARGO_CFG_TARGET_OS").unwrap_or_default();
    match (os.as_str(), arch.as_str()) {
        ("linux", "x86_64") => "linux-x64".to_owned(),
        _ => fail(&format!("no native libav build for {os}/{arch} yet (only linux-x64)")),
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

fn check_major(header: &Path, name: &str, want: u32) {
    let text = fs::read_to_string(header).unwrap_or_else(|e| fail(&format!("{}: {e}", header.display())));
    let found = text.lines().find_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("#define") && words.next() == Some(name))
            .then(|| words.next().and_then(|v| v.parse::<u32>().ok()))
            .flatten()
    });
    if found != Some(want) {
        fail(&format!(
            "{name} is {found:?} in {}, the declarations are for {want}",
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
        fail("the layout probe did not compile against the libav headers");
    }
    let output = Command::new(&exe)
        .output()
        .unwrap_or_else(|e| fail(&format!("cannot run the layout probe: {e}")));
    if !output.status.success() {
        fail("the layout probe failed");
    }
    fs::write(out.join("layout.rs"), &output.stdout).unwrap_or_else(|e| fail(&format!("layout.rs: {e}")));
}
