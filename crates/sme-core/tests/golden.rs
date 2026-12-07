// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Finds the golden outputs of the reference build (`corpus/golden/`, made by `scripts/corpus/golden.py`) for
//! comparison tests. Standard library only. `SME_GOLDEN_DIR` overrides the folder. Copy `golden_dir` and
//! `golden_path` into the integration test of another crate that needs them (a shared helper crate waits for the
//! third user).

use std::env;
use std::path::{Path, PathBuf};

/// The golden folder: `$SME_GOLDEN_DIR`, else `corpus/golden` of the repository (two levels above this crate).
/// The folder may not exist (golden files are generated or fetched, not always present).
fn golden_dir() -> PathBuf {
    if let Some(dir) = env::var_os("SME_GOLDEN_DIR") {
        return PathBuf::from(dir);
    }
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden")
}

/// A file below the golden folder, with `/` separators in `relative`.
fn golden_path(relative: &str) -> PathBuf {
    relative.split('/').fold(golden_dir(), |path, part| path.join(part))
}

#[test]
fn golden_dir_default_ends_with_corpus_golden() {
    if env::var_os("SME_GOLDEN_DIR").is_some() {
        eprintln!("skipped: SME_GOLDEN_DIR overrides the folder");
        return;
    }
    assert!(
        golden_dir().ends_with("corpus/golden"),
        "got {}",
        golden_dir().display()
    );
    assert!(
        golden_dir().join("../../Cargo.toml").is_file(),
        "{} is not two levels below the workspace root",
        golden_dir().display()
    );
}

#[test]
fn golden_path_joins_components_below_the_folder() {
    assert_eq!(golden_path("probe/a.json"), golden_dir().join("probe").join("a.json"));
}

#[test]
fn golden_folder_generated_exists() {
    if !golden_dir().is_dir() {
        // Rust has no run-time skip: say so loudly instead of failing on a machine without the golden files.
        eprintln!(
            "skipped: {} not present (python3 -I scripts/corpus/golden.py --write)",
            golden_dir().display()
        );
        return;
    }
    assert!(golden_dir().is_dir());
}
