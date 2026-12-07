// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The EBML walker against the committed tiny fixtures and their element dumps (made by `scripts/corpus/ebmldump.py`
//! from the reference-built files), the golden dumps of the synthetic corpus (skipped with a reason when the media is not
//! generated), the element table against `ebml-elements.json`, and the hostile fixtures.

#[path = "common/json.rs"]
mod json;
#[path = "common/json_arr.rs"]
mod json_arr;
#[path = "common/json_get.rs"]
mod json_get;
#[path = "common/paths.rs"]
mod paths;

use json::parse_json;
use paths::fixtures;
use sme_media::malformed::Error;
use sme_media::matroska::ebml::{ElementNode, walk};
use sme_media::matroska::elements::{ELEMENTS, Kind};
use sme_media::source::{ReaderSource, SliceSource};
use std::fs::File;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn walk_path(path: &Path) -> Result<Vec<ElementNode>, Error> {
    let file = File::open(path).expect("file exists");
    walk(&mut ReaderSource::new(file).expect("length"))
}

fn label(node: &ElementNode) -> String {
    node.header
        .name()
        .map_or_else(|| format!("{:X}", node.header.id), str::to_owned)
}

/// `path id=HEX name=N offset=N size=N header=N` as `ebmldump.py` prints it.
fn lines(nodes: &[ElementNode]) -> Vec<String> {
    (0..nodes.len())
        .map(|i| {
            let mut names = Vec::new();
            let mut at = Some(i);
            while let Some(n) = at {
                names.push(label(&nodes[n]));
                at = nodes[n].parent;
            }
            names.reverse();
            let h = &nodes[i].header;
            let size = if h.unknown_size {
                "unknown".to_owned()
            } else {
                h.data_size.to_string()
            };
            format!(
                "{} id={:X} name={} offset={} size={} header={}",
                names.join("/"),
                h.id,
                h.name().unwrap_or("?"),
                h.offset,
                size,
                h.header_size
            )
        })
        .collect()
}

/// The dump lines of the file, without the `# name` comment line and the `malformed`/`depth-limit` notes.
fn dump_lines(text: &str) -> Vec<String> {
    text.lines()
        .filter(|l| !l.starts_with('#') && !l.starts_with("malformed") && !l.contains(" depth-limit "))
        .map(str::to_owned)
        .collect()
}

#[test]
fn walk_tiny_fixtures_equals_the_reference_dumps() {
    for name in ["h264_aac.mkv", "vp9_opus.webm"] {
        let nodes = walk_path(&fixtures().join(name)).expect("valid fixture");
        let expected = std::fs::read_to_string(fixtures().join(format!("{name}.ebml.txt"))).expect("dump");
        assert_eq!(lines(&nodes), dump_lines(&expected), "{name}");
    }
}

/// The structure of a dump: path and ID of every line up to the first `Cluster` (offsets, sizes and the number of
/// clusters depend on the encoder build that made the file, the golden dumps come from the reference build).
fn structure(lines: &[String]) -> Vec<String> {
    lines
        .iter()
        .take_while(|l| !l.starts_with("Segment/Cluster "))
        .map(|l| l.split(" offset=").next().unwrap_or_default().to_owned())
        .collect()
}

#[test]
fn walk_synthetic_corpus_has_the_structure_of_the_golden_dumps() {
    let media = repo().join("corpus/media/synthetic");
    let mut compared = 0;
    for (file, golden) in [
        ("h264_aac_stereo.mkv", "h264_aac_mkv"),
        ("hevc_aac_stereo.mkv", "hevc_aac_mkv"),
        ("av1_opus_stereo.mkv", "av1_opus_mkv"),
        ("opus_stereo.mka", "opus_stereo_mka"),
        ("flac_51.mka", "flac_51_mka"),
        ("ac3_51.mka", "ac3_51_mka"),
        ("h264_srt.mkv", "h264_srt_mkv"),
        ("h264_ass.mkv", "h264_ass_mkv"),
        ("hevc_hdr10_tags.mkv", "hevc_hdr10_tags_mkv"),
    ] {
        let path = media.join(file);
        if !path.is_file() {
            eprintln!("skipped {file}: corpus/media/synthetic is not generated (scripts/corpus)");
            continue;
        }
        let expected =
            std::fs::read_to_string(repo().join(format!("corpus/golden/ebml/{golden}.txt"))).expect("golden");
        let nodes = walk_path(&path).expect("valid corpus file");
        assert_eq!(structure(&lines(&nodes)), structure(&dump_lines(&expected)), "{file}");
        compared += 1;
    }
    eprintln!("compared {compared} of 9 synthetic files with the golden dumps");
}

#[test]
fn element_table_equals_the_spec_json() {
    let text = std::fs::read_to_string(repo().join("corpus/golden/specs/ebml-elements.json")).expect("spec");
    let json = parse_json(&text).expect("json");
    let rows = json.get("elements").arr();
    assert_eq!(rows.len(), ELEMENTS.len());
    for (row, info) in rows.iter().zip(ELEMENTS.iter()) {
        let id = u32::from_str_radix(row.get("id_hex").str().expect("id"), 16).expect("hex");
        let kind = match row.get("type").str().expect("type") {
            "master" => Kind::Master,
            "uint" => Kind::Uint,
            "float" => Kind::Float,
            "string" => Kind::String,
            "binary" => Kind::Binary,
            other => panic!("unknown type {other}"),
        };
        let parent = row.get("parent").str().expect("parent");
        let parent_id = rows
            .iter()
            .find(|r| r.get("name").str() == Some(parent))
            .map(|r| u32::from_str_radix(r.get("id_hex").str().expect("id"), 16).expect("hex"));
        assert_eq!(
            (info.id, info.name, info.kind, info.parent),
            (id, row.get("name").str().expect("name"), kind, parent_id),
            "{}",
            info.name
        );
    }
}

#[test]
fn walk_hostile_matroska_fixtures_never_panic_and_stay_inside_the_file() {
    for name in [
        "h264_aac_ebml_len_zero.mkv",
        "h264_aac_trunc_half.mkv",
        "vp9_opus_flips20.webm",
    ] {
        let path = fixtures().join("hostile").join(name);
        let len = std::fs::metadata(&path).expect("fixture").len();
        match walk_path(&path) {
            Ok(nodes) => {
                for n in &nodes {
                    assert!(n.header.end() <= len, "{name}: element past the end");
                }
            }
            Err(Error::Malformed(m)) => assert!(m.offset <= len, "{name}: offset {} past the end", m.offset),
            Err(other) => panic!("{name}: {other}"),
        }
    }
}

#[test]
fn walk_truncated_at_every_length_never_panics() {
    let data = std::fs::read(fixtures().join("h264_aac.mkv")).expect("fixture");
    for cut in 0..data.len() {
        match walk(&mut SliceSource::new(&data[..cut])) {
            Ok(nodes) => assert!(nodes.iter().all(|n| n.header.end() <= cut as u64), "cut {cut}"),
            Err(Error::Malformed(m)) => assert!(m.offset <= cut as u64, "cut {cut}"),
            Err(other) => panic!("cut {cut}: {other}"),
        }
    }
}

#[test]
fn walk_truncated_and_damaged_fixtures_report_where() {
    let trunc = walk_path(&fixtures().join("hostile/h264_aac_trunc_half.mkv"));
    match trunc {
        Err(Error::Malformed(m)) => {
            assert!(m.reason.contains("past the end"), "{m}");
        }
        other => panic!("expected Malformed, got {other:?}"),
    }
}

#[test]
fn walk_hostile_fixtures_outcomes_are_pinned() {
    // EBML header size 0: the header's children become top-level leaves, the rest of the file still walks.
    let nodes = walk_path(&fixtures().join("hostile/h264_aac_ebml_len_zero.mkv")).expect("walks");
    assert_eq!(nodes[0].header.data_size, 0);
    assert!(nodes.iter().any(|n| n.header.name() == Some("Tracks")));
    // Bit flips inside the payloads leave the structure walkable or end in a located Malformed; never a panic.
    let _ = walk_path(&fixtures().join("hostile/vp9_opus_flips20.webm"));
}
