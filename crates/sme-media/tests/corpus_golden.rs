// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! CORPUS-02 in Rust: probes every generated file of `corpus/media/synthetic/` and every downloaded file of
//! `corpus/media/downloads/` that a Rust reader exists for, and compares the result with the golden probe subsets
//! (`corpus/golden/probe-subset/`, `probe-subset-downloads/`) by the rules of `scripts/corpus/compare.py`: every field exact,
//! except `duration` (0.001 s absolute) and `bit_rate` (5 %). One summary line per file is printed (run with
//! `--nocapture`); a file whose media is not on this machine is skipped with its reason. A difference passes only when
//! it is listed in [`KNOWN`] with the reason it cannot match yet, and a listed difference that no longer occurs fails
//! the test (so the list cannot go stale).

#[path = "common/json.rs"]
mod json;
#[path = "common/json_arr.rs"]
mod json_arr;
#[path = "common/json_get.rs"]
mod json_get;

use json::{Json, parse_json};
use sme_media::malformed::Error;
use sme_media::matroska::probe::probe_detailed as mkv_probe;
use sme_media::mp4::probe::{Mp4Probe, probe_detailed as mp4_probe};
use sme_media::probe::ProbeResult;
use sme_media::source::ReaderSource;
use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// Differences that cannot match yet: `(golden id, path)` and why. Anything else must be equal.
///
/// These three are predicted from the golden files and the codec maps, not observed: the downloads are not on the machine
/// this was written on. If one does not occur when the media is there, the stale-entry check below fails and the entry goes.
const KNOWN: [(&str, &str, &str); 4] = [
    (
        "ietf_mkv_test1",
        "streams[0].codec_name",
        "V_MS/VFW/FOURCC: the codec comes from the FourCC in CodecPrivate (msmpeg4v2), which the codec map does not read yet",
    ),
    (
        "mkv_vobsub",
        "streams[3].width",
        "S_VOBSUB: the picture size is the `size:` line of the .idx text in CodecPrivate",
    ),
    ("mkv_vobsub", "streams[3].height", "S_VOBSUB: same as the width"),
    (
        "ac4_believer",
        "streams[0].duration",
        "predicted: the stream duration of this fragmented MP4 follows the fragments, the golden has 205.013333",
    ),
];

#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
struct Difference {
    path: String,
    expected: String,
    actual: String,
}

fn show(value: &Json) -> String {
    match value {
        Json::Null => "null".to_owned(),
        Json::Str(s) => s.clone(),
        Json::Num(n) => n.to_string(),
        other => format!("{other:?}"),
    }
}

/// Numbers and numeric strings are equal within an absolute or relative allowance (the `compare.py` rule).
fn within(expected: &str, actual: &str, amount: f64, relative: bool) -> bool {
    match (expected.parse::<f64>(), actual.parse::<f64>()) {
        (Ok(a), Ok(b)) => (a - b).abs() <= if relative { a.abs() * amount } else { amount } + 1e-9,
        _ => false,
    }
}

fn compare(
    probe: &ProbeResult,
    extra: &[(Option<&'static str>, Option<&'static str>)],
    golden: &Json,
) -> Vec<Difference> {
    let mut out = Vec::new();
    let mut check = |path: String, expected: String, actual: String, tolerance: Option<(f64, bool)>| {
        let equal = match tolerance {
            Some((amount, relative)) => within(&expected, &actual, amount, relative) || expected == actual,
            None => expected == actual,
        };
        if !equal {
            out.push(Difference { path, expected, actual });
        }
    };
    let secs = |ms: Option<u64>| ms.map_or("null".to_owned(), |ms| format!("{}", ms as f64 / 1000.0));
    let format = golden.get("format");
    check(
        "format.format_name".into(),
        show(format.get("format_name")),
        probe.format.format_name().into(),
        None,
    );
    check(
        "format.duration".into(),
        show(format.get("duration")),
        secs(probe.format.duration_ms()),
        Some((0.001, false)),
    );
    let rate = |v: Option<u64>| v.map_or("null".to_owned(), |v| v.to_string());
    check(
        "format.bit_rate".into(),
        show(format.get("bit_rate")),
        rate(probe.format.bit_rate),
        Some((0.05, true)),
    );
    let streams = golden.get("streams").arr();
    check(
        "streams.length".into(),
        streams.len().to_string(),
        probe.streams.len().to_string(),
        None,
    );
    for (i, (want, got)) in streams.iter().zip(&probe.streams).enumerate() {
        let at = |field: &str| format!("streams[{i}].{field}");
        let opt = |v: Option<u32>| v.map_or("null".to_owned(), |v| v.to_string());
        check(
            at("codec_type"),
            show(want.get("codec_type")),
            got.kind.name().into(),
            None,
        );
        check(
            at("codec_name"),
            show(want.get("codec_name")),
            got.codec_name().to_owned(),
            None,
        );
        check(at("width"), show(want.get("width")), opt(got.width), None);
        check(at("height"), show(want.get("height")), opt(got.height), None);
        check(
            at("sample_rate"),
            show(want.get("sample_rate")),
            opt(got.sample_rate),
            None,
        );
        check(at("channels"), show(want.get("channels")), opt(got.channels), None);
        check(
            at("channel_layout"),
            show(want.get("channel_layout")),
            got.channel_layout.unwrap_or("null").into(),
            None,
        );
        check(
            at("time_base"),
            show(want.get("time_base")),
            got.time_base.to_string(),
            None,
        );
        check(
            at("duration"),
            show(want.get("duration")),
            secs(got.duration_ms()),
            Some((0.001, false)),
        );
        check(
            at("language"),
            show(&match want.get("language") {
                Json::Null => Json::Str("und".into()),
                other => other.clone(),
            }),
            got.language.clone().unwrap_or_else(|| "und".to_owned()),
            None,
        );
        let d = want.get("disposition");
        check(
            at("disposition.default"),
            show(d.get("default")),
            u8::from(got.disposition.default).to_string(),
            None,
        );
        check(
            at("disposition.forced"),
            show(d.get("forced")),
            u8::from(got.disposition.forced).to_string(),
            None,
        );
        if let Some((profile, pix_fmt)) = extra.get(i) {
            check(
                at("profile"),
                show(want.get("profile")),
                profile.unwrap_or("null").into(),
                None,
            );
            check(
                at("pix_fmt"),
                show(want.get("pix_fmt")),
                pix_fmt.unwrap_or("null").into(),
                None,
            );
        }
    }
    out
}

/// The outcome of probing one file with whichever reader exists.
enum Probed {
    Done(ProbeResult, Vec<(Option<&'static str>, Option<&'static str>)>),
    NoReader,
    Refused(String),
}

fn probe_file(path: &Path) -> Probed {
    let extension = path
        .extension()
        .and_then(|e| e.to_str())
        .unwrap_or_default()
        .to_ascii_lowercase();
    let open = || ReaderSource::new(File::open(path).expect("file opens")).expect("length");
    let refused = |e: Error| Probed::Refused(e.to_string());
    match extension.as_str() {
        "mp4" | "m4a" | "mov" | "m4v" => match mp4_probe(&mut open()) {
            Ok(Mp4Probe { probe, tracks, .. }) => Probed::Done(
                probe,
                tracks.iter().map(|t| (t.codec.profile, t.codec.pix_fmt)).collect(),
            ),
            Err(e) => refused(e),
        },
        // Profile and pixel format of Matroska tracks need the codec bitstream; they are not compared.
        "mkv" | "mka" | "webm" => match mkv_probe(&mut open()) {
            Ok(found) => Probed::Done(found.probe, Vec::new()),
            Err(e) => refused(e),
        },
        _ => Probed::NoReader,
    }
}

/// `(id, file)` pairs of `corpus/media/synthetic/generated.json` (the `items` object) and `scripts/corpus/downloads.py`.
fn synthetic_files() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(repo().join("corpus/media/synthetic/generated.json")).unwrap_or_default();
    let Some(json) = parse_json(&text) else {
        return Vec::new();
    };
    match json.get("items") {
        Json::Obj(items) => items
            .iter()
            .filter_map(|(id, v)| Some((id.clone(), v.get("file").str()?.to_owned())))
            .collect(),
        _ => Vec::new(),
    }
}

fn download_files() -> Vec<(String, String)> {
    let text = std::fs::read_to_string(repo().join("scripts/corpus/downloads.py")).expect("manifest");
    let quoted = |line: &str, key: &str| {
        line.trim()
            .strip_prefix(&format!("\"{key}\": \""))?
            .split('"')
            .next()
            .map(str::to_owned)
    };
    let (mut id, mut out) = (None, Vec::new());
    for line in text.lines() {
        if let Some(found) = quoted(line, "id") {
            id = Some(found);
        } else if let (Some(file), Some(id)) = (quoted(line, "file"), id.take()) {
            out.push((id, file));
        }
    }
    out
}

struct Run {
    compared: usize,
    compared_ids: BTreeSet<String>,
    unexpected: Vec<String>,
    seen_known: BTreeSet<(String, String)>,
}

fn run(kind: &str, media: &Path, golden_dir: &str, files: &[(String, String)]) -> Run {
    let mut run = Run {
        compared: 0,
        compared_ids: BTreeSet::new(),
        unexpected: Vec::new(),
        seen_known: BTreeSet::new(),
    };
    for (id, file) in files {
        let golden_path = repo().join("corpus/golden").join(golden_dir).join(format!("{id}.json"));
        let Ok(golden_text) = std::fs::read_to_string(&golden_path) else {
            eprintln!("{kind} {id}: SKIP no golden file {}", golden_path.display());
            continue;
        };
        let path = media.join(file);
        if !path.is_file() {
            eprintln!("{kind} {id}: SKIP media {file} is not on this machine");
            continue;
        }
        let golden = parse_json(&golden_text).expect("golden json");
        match probe_file(&path) {
            Probed::NoReader => eprintln!(
                "{kind} {id}: SKIP no Rust reader for .{} yet",
                path.extension().and_then(|e| e.to_str()).unwrap_or("?")
            ),
            Probed::Refused(why) => {
                eprintln!("{kind} {id}: DIFF the probe refused the file: {why}");
                run.unexpected.push(format!("{id}: refused: {why}"));
            }
            Probed::Done(probe, extra) => {
                let all = compare(&probe, &extra, &golden);
                let mut open = Vec::new();
                for d in &all {
                    if let Some((_, _, why)) = KNOWN.iter().find(|(k, p, _)| *k == id && *p == d.path) {
                        run.seen_known.insert((id.clone(), d.path.clone()));
                        eprintln!(
                            "{kind} {id}: known {} expected {} got {} ({why})",
                            d.path, d.expected, d.actual
                        );
                    } else {
                        open.push(d);
                    }
                }
                if open.is_empty() {
                    eprintln!(
                        "{kind} {id}: OK ({} fields, {} known differences)",
                        golden.get("streams").arr().len(),
                        all.len()
                    );
                } else {
                    for d in &open {
                        eprintln!("{kind} {id}: DIFF {} expected {} got {}", d.path, d.expected, d.actual);
                        run.unexpected
                            .push(format!("{id}: {} expected {} got {}", d.path, d.expected, d.actual));
                    }
                }
                run.compared += 1;
                run.compared_ids.insert(id.clone());
            }
        }
    }
    run
}

/// A [`KNOWN`] entry for a file that was compared must have occurred.
fn assert_no_stale_known(result: &Run) {
    let stale: Vec<_> = KNOWN
        .iter()
        .filter(|(id, path, _)| {
            result.compared_ids.contains(*id) && !result.seen_known.contains(&(id.to_string(), path.to_string()))
        })
        .collect();
    assert!(stale.is_empty(), "known differences that no longer occur: {stale:?}");
}

#[test]
fn synthetic_corpus_equals_the_golden_probe_subsets_by_the_compare_rules() {
    let media = repo().join("corpus/media/synthetic");
    let result = run("synthetic", &media, "probe-subset", &synthetic_files());
    eprintln!("synthetic: {} files compared", result.compared);
    assert!(result.unexpected.is_empty(), "{:#?}", result.unexpected);
    assert_no_stale_known(&result);
}

#[test]
fn downloaded_corpus_equals_the_golden_probe_subsets_by_the_compare_rules() {
    let media = repo().join("corpus/media/downloads");
    if !media.is_dir() {
        eprintln!(
            "downloads: SKIP {} does not exist (scripts/corpus/fetch.py downloads the samples)",
            media.display()
        );
        return;
    }
    let result = run("download", &media, "probe-subset-downloads", &download_files());
    eprintln!("downloads: {} files compared", result.compared);
    assert!(result.unexpected.is_empty(), "{:#?}", result.unexpected);
    assert_no_stale_known(&result);
}

#[test]
fn compare_rules_tolerate_only_duration_and_bit_rate() {
    assert!(within("3.008000", "3.0085", 0.001, false));
    assert!(!within("3.008000", "3.010", 0.001, false));
    assert!(within("100000", "104999", 0.05, true));
    assert!(!within("100000", "106000", 0.05, true));
    assert!(!within("null", "5", 0.05, true));
}
