// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Test helper: the fixture folder of this crate.

use std::path::{Path, PathBuf};

pub fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}
