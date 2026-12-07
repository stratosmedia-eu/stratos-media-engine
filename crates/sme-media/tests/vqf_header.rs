// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The VQF header against the pinned reference ffprobe 8.1.3-1 on hand-built files (the reference has no VQF encoder, B2).
//! `tests/fixtures/vqf/` holds each file with the reference's answer: `<name>.ffprobe.jsonc` when it opened the file
//! (streams, format and the first packets) and `<name>.ffprobe.error` when it refused.

use std::fs;
use std::path::PathBuf;

use sme_media::vqf_header::{parse, probe_score};

/// Files the reference opens and this parser refuses, with why (module docs, "Where this differs").
const STRICTER: [(&str, &str); 2] = [
    (
        "vqf_comm_len_past_eof",
        "COMM says 1000 bytes in a 36-byte file: the reference ignores the failed skip and the loop ends on the end of the file",
    ),
    (
        "vqf_comm_len_int_max_half",
        "COMM says 1 GiB: the reference's seek past the end succeeds and the loop ends on the end of the file",
    ),
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/vqf")
}

fn names() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir())
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".vqf").map(str::to_owned)
        })
        .collect();
    names.sort();
    names
}

/// The text between two markers of the golden (to the end when the second is missing).
fn between<'a>(text: &'a str, from: &str, to: &str) -> &'a str {
    let start = text.find(from).map_or(0, |at| at + from.len());
    let rest = &text[start..];
    &rest[..rest.find(to).unwrap_or(rest.len())]
}

/// Every value of `"key": value` lines in a segment, quotes and commas removed.
fn values(segment: &str, key: &str) -> Vec<String> {
    let prefix = format!("\"{key}\": ");
    segment
        .lines()
        .filter_map(|line| line.trim().strip_prefix(prefix.as_str()))
        .map(|rest| rest.trim_end_matches(',').trim_matches('"').to_owned())
        .collect()
}

fn first(segment: &str, key: &str) -> Option<String> {
    values(segment, key).into_iter().next()
}

/// The `"tags": { ... }` lines of the format, in order, as (key, value).
fn golden_tags(format: &str) -> Vec<(String, String)> {
    let Some(at) = format.find("\"tags\": {") else {
        return Vec::new();
    };
    let block = between(&format[at..], "{\n", "\n        }");
    block
        .lines()
        .filter_map(|line| {
            let line = line.trim().trim_end_matches(',');
            let (key, value) = line.split_once("\": \"")?;
            Some((
                key.trim_start_matches('"').to_owned(),
                value.trim_end_matches('"').to_owned(),
            ))
        })
        .collect()
}

fn check_opened(name: &str, bytes: &[u8], golden: &str) {
    let header = parse(bytes).unwrap_or_else(|e| panic!("{name}: the reference opened it, we said {e}"));
    let streams = between(golden, "\"streams\": [", "\"format\": {");
    let format = between(golden, "\"format\": {", "\u{0}");
    let packets = between(golden, "\"packets\": [", "\"streams\": [");

    assert_eq!(first(streams, "codec_name").as_deref(), Some("twinvq"), "{name}");
    assert_eq!(
        first(streams, "sample_rate"),
        Some(header.sample_rate.to_string()),
        "{name} sample rate"
    );
    assert_eq!(
        first(streams, "channels"),
        Some(header.channels.to_string()),
        "{name} channels"
    );
    assert_eq!(
        first(streams, "bit_rate"),
        Some(header.bit_rate.to_string()),
        "{name} bit rate"
    );
    let (num, den) = header.time_base;
    assert_eq!(
        first(streams, "time_base"),
        Some(format!("{num}/{den}")),
        "{name} time base"
    );
    assert_eq!(
        first(streams, "start_time").as_deref(),
        Some("0.000000"),
        "{name} start time"
    );
    assert_eq!(
        first(streams, "extradata_size").as_deref(),
        Some("12"),
        "{name} extradata size"
    );
    assert_eq!(first(format, "format_name").as_deref(), Some("vqf"), "{name}");

    // The probe score: the reference's, or (a file the probe refused, found by its extension) ours is 0.
    let golden_score: u8 = first(format, "probe_score").unwrap().parse().unwrap();
    let expected_score = if golden_score >= 25 { golden_score } else { 0 };
    assert_eq!(probe_score(bytes), expected_score, "{name} probe score");

    // The tags, in the order ffprobe prints them (a list with a non-UTF-8 piece is marked incomplete and not compared).
    if header.tags.complete {
        assert_eq!(header.tags.entries, golden_tags(format), "{name} tags");
    } else {
        assert!(
            header.tags.entries.len() <= golden_tags(format).len(),
            "{name} incomplete tags"
        );
    }

    // The first packet starts at the data offset and has the size the frame bit length gives, plus two bytes.
    let positions = values(packets, "pos");
    let sizes = values(packets, "size");
    if let (Some(pos), Some(size)) = (positions.first(), sizes.first()) {
        assert_eq!(pos, &header.data_offset.to_string(), "{name} first packet position");
        let expected = u64::from(header.frame_bit_len).div_ceil(8) + 2;
        assert_eq!(size, &expected.to_string(), "{name} first packet size");
    }
    // Header values the golden's other fields repeat.
    assert_eq!(header.extradata.len(), 12);
}

fn check_refused(name: &str, bytes: &[u8], golden: &str) {
    let result = parse(bytes);
    if golden.contains("Could not open codec") {
        // The header reads; the reference's decoder is what refuses the stream.
        let header = result.unwrap_or_else(|e| panic!("{name}: the reference read the header, we said {e}"));
        assert!(!header.decoder_supported(), "{name}: the decoder should refuse it");
    } else {
        assert!(
            result.is_err(),
            "{name}: the reference refused it ({golden:?}), we parsed it"
        );
    }
}

#[test]
fn every_fixture_matches_the_reference_ffprobe() {
    let names = names();
    assert!(names.len() >= 80, "{} fixtures", names.len());
    let (mut opened, mut refused) = (0, 0);
    for name in &names {
        let bytes = fs::read(dir().join(format!("{name}.vqf"))).unwrap();
        if let Ok(golden) = fs::read_to_string(dir().join(format!("{name}.ffprobe.jsonc"))) {
            if let Some((_, why)) = STRICTER.iter().find(|(n, _)| n == name) {
                assert!(
                    parse(&bytes).is_err(),
                    "{name}: listed as stricter ({why}) but it parses"
                );
            } else {
                check_opened(name, &bytes, &golden);
            }
            opened += 1;
        } else {
            let golden = fs::read_to_string(dir().join(format!("{name}.ffprobe.error"))).unwrap();
            check_refused(name, &bytes, &golden);
            refused += 1;
        }
    }
    assert_eq!(opened + refused, names.len());
    assert!(opened >= 40 && refused >= 40, "opened {opened}, refused {refused}");
}

#[test]
fn no_prefix_of_any_fixture_panics() {
    for name in names() {
        let bytes = fs::read(dir().join(format!("{name}.vqf"))).unwrap();
        for len in 0..=bytes.len().min(600) {
            let _ = parse(&bytes[..len]);
            let _ = probe_score(&bytes[..len]);
        }
    }
}
