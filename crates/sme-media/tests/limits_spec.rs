// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The constants of `sme_media::limits` against `corpus/golden/specs/limits.json`: every limit with a numeric value
//! in the spec file has the same value here. Std only: the JSON is scanned line by line.

use sme_media::limits::*;
use std::path::Path;

fn spec() -> Option<String> {
    std::fs::read_to_string(Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/specs/limits.json")).ok()
}

/// (name, markdown_value) pairs; a null value is skipped.
fn numeric_limits(text: &str) -> Vec<(String, u64)> {
    let mut out = Vec::new();
    let mut name = None;
    for line in text.lines().map(str::trim) {
        if let Some(rest) = line.strip_prefix("\"name\": \"") {
            name = rest.split('"').next().map(str::to_owned);
        } else if let Some(rest) = line.strip_prefix("\"markdown_value\": ") {
            if let (Some(n), Ok(value)) = (name.take(), rest.trim_end_matches(',').parse::<u64>()) {
                out.push((n, value));
            }
        }
    }
    out
}

fn ours(name: &str) -> Option<u64> {
    Some(match name {
        "MAX_METADATA_BOX_SIZE" => MAX_METADATA_BOX_SIZE,
        "MAX_CONTAINER_DEPTH" => MAX_CONTAINER_DEPTH as u64,
        "MAX_TRACKS" => MAX_TRACKS as u64,
        "MAX_INDEX_ENTRIES" => MAX_INDEX_ENTRIES,
        "MAX_BOXES" => MAX_BOXES as u64,
        "MAX_CUE_LINES" => MAX_CUE_LINES as u64,
        "MAX_ASS_STYLES" => MAX_ASS_STYLES as u64,
        "MAX_SUBTITLE_LINE_BYTES" => MAX_SUBTITLE_LINE_BYTES as u64,
        "MAX_SUBTITLE_CUES" => MAX_SUBTITLE_CUES as u64,
        "MAX_PROBE_MEMORY_PER_FILE" => MAX_PROBE_MEMORY_PER_FILE,
        "MAX_PLAYLIST_SEGMENTS" => MAX_PLAYLIST_SEGMENTS as u64,
        "MAX_ELEMENT_ID_BYTES" => MAX_ELEMENT_ID_BYTES as u64,
        "MAX_VINT_BYTES" => MAX_VINT_BYTES as u64,
        _ => return None,
    })
}

#[test]
fn limits_equal_the_values_in_the_spec_file() {
    let Some(text) = spec() else {
        eprintln!("skipped: corpus/golden/specs/limits.json is not present");
        return;
    };
    let limits = numeric_limits(&text);
    assert!(
        limits.len() >= 9,
        "found only {} numeric limits in the spec file",
        limits.len()
    );
    for (name, value) in limits {
        assert_eq!(ours(&name), Some(value), "{name}");
    }
}
