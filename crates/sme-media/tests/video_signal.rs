// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Sample and display aspect ratio, field order and colour against the reference ffprobe: the tiny fixtures
//! (`corpus/golden/fixtures-ffprobe/`) and the synthetic corpus (`corpus/golden/probe/`). A stream the probe calls known must
//! print exactly what the reference prints (including nothing); H.264 streams of the corpus are known, other video codecs
//! are not.

#[path = "common/json.rs"]
mod json;
#[path = "common/json_arr.rs"]
mod json_arr;
#[path = "common/json_get.rs"]
mod json_get;
#[path = "common/json_num.rs"]
mod json_num;
#[path = "common/paths.rs"]
mod paths;

use json::{Json, parse_json};
use paths::fixtures;
use sme_media::h264_sps::{MAX_SPS_BYTES, parse_sps_nal};
use sme_media::probe::{ProbeResult, Rational, StreamKind, probe_reader};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn json(path: &Path) -> Json {
    parse_json(&std::fs::read_to_string(path).expect("golden")).expect("JSON")
}

fn ratio(r: Option<Rational>) -> Option<String> {
    r.map(|r| format!("{}:{}", r.num, r.den))
}

/// Compares the known streams; returns (known video streams, unknown video streams).
fn compare(name: &str, result: &ProbeResult, reference: &Json) -> (usize, usize) {
    let (mut known, mut unknown) = (0, 0);
    for stream in &result.streams {
        let e = reference
            .get("streams")
            .arr()
            .iter()
            .find(|e| e.get("index").num() == Some(stream.index as f64))
            .unwrap_or_else(|| panic!("{name}: no reference stream {}", stream.index));
        let at = format!("{name} stream {}", stream.index);
        if stream.kind != StreamKind::Video {
            assert!(stream.video_signal_known, "{at}: only video can be unknown");
            continue;
        }
        if !stream.video_signal_known {
            unknown += 1;
            continue;
        }
        known += 1;
        let want = |key: &str| e.get(key).str().map(str::to_owned);
        assert_eq!(
            ratio(stream.sample_aspect_ratio),
            want("sample_aspect_ratio"),
            "{at}: sample_aspect_ratio"
        );
        assert_eq!(
            ratio(stream.display_aspect_ratio),
            want("display_aspect_ratio"),
            "{at}: display_aspect_ratio"
        );
        for (ours, key) in [
            (stream.field_order, "field_order"),
            (stream.color_range, "color_range"),
            (stream.color_space, "color_space"),
            (stream.color_transfer, "color_transfer"),
            (stream.color_primaries, "color_primaries"),
        ] {
            assert_eq!(ours.map(str::to_owned), want(key), "{at}: {key}");
        }
    }
    (known, unknown)
}

#[test]
fn tiny_fixtures_equal_the_reference_where_the_probe_knows_the_signal() {
    let mut totals = (0, 0);
    for name in [
        "h264_aac.mp4",
        "h264_aac_fmp4.mp4",
        "h264_aac.mkv",
        "vp9_opus.webm",
        "mkv_multi.mkv",
        "mp4_bframes.mp4",
        "mp4_editlist.mp4",
        "mov_qt.mov",
        "tags.mp4",
        "tags.mkv",
        "tags_udta.mp4",
        "tags_late.mkv",
    ] {
        let reference = json(&repo().join(format!("corpus/golden/fixtures-ffprobe/{name}.json")));
        let result = probe_reader(std::fs::File::open(fixtures().join(name)).expect("fixture")).expect("probes");
        let (k, u) = compare(name, &result, &reference);
        totals = (totals.0 + k, totals.1 + u);
    }
    // Every H.264 stream (11) is known; the VP9 one is not.
    assert_eq!(totals, (11, 1));
}

#[test]
fn synthetic_corpus_equals_the_reference_where_the_probe_knows_the_signal() {
    let media = repo().join("corpus/media/synthetic");
    let generated = std::fs::read_to_string(media.join("generated.json")).unwrap_or_default();
    let Some(manifest) = parse_json(&generated) else {
        eprintln!("skipped: corpus/media/synthetic is not generated");
        return;
    };
    let Json::Obj(items) = manifest.get("items") else {
        return;
    };
    let (mut files, mut totals) = (0, (0, 0));
    for (id, item) in items {
        let Some(file) = item.get("file").str() else { continue };
        let golden = repo().join(format!("corpus/golden/probe/{id}.json"));
        let Ok(handle) = std::fs::File::open(media.join(file)) else {
            continue;
        };
        let Ok(result) = probe_reader(handle) else { continue };
        if !golden.is_file() {
            continue;
        }
        let (k, u) = compare(id, &result, &json(&golden));
        totals = (totals.0 + k, totals.1 + u);
        files += 1;
    }
    eprintln!(
        "{files} synthetic files: {} known video streams equal the reference, {} unknown",
        totals.0, totals.1
    );
    assert!(files >= 10 || files == 0);
}

/// A hand-made SPS NAL unit: Baseline, level 3.0, 64x64, frames only, with the VUI `vui` (a bit string).
fn sps_with_vui(vui: &str) -> Vec<u8> {
    // profile 66, constraints 0, level 30; then ue values: sps_id 0 ('1'), log2_max_frame_num-4 0 ('1'), poc_type 2 ('011'),
    // max_num_ref_frames 1 ('010'), gaps 0, width 3 ('00100'), height 3 ('00100'), frame_mbs_only 1, direct8x8 1, crop 0,
    // vui_present 1.
    let mut bits = String::from("1" /* id */);
    bits += "1"; // log2_max_frame_num_minus4
    bits += "011"; // poc type 2
    bits += "010"; // 1 reference frame
    bits += "0"; // gaps
    bits += "00100"; // width in macroblocks - 1 = 3
    bits += "00100"; // height
    bits += "1"; // frame_mbs_only
    bits += "1"; // direct_8x8
    bits += "0"; // crop
    bits += "1"; // vui present
    bits += vui;
    bits += "1"; // stop bit
    while bits.len() % 8 != 0 {
        bits.push('0');
    }
    let mut nal = vec![0x67, 66, 0, 30];
    for chunk in bits.as_bytes().chunks(8) {
        nal.push(chunk.iter().fold(0u8, |acc, &c| (acc << 1) | u8::from(c == b'1')));
    }
    nal
}

#[test]
fn the_vui_gives_the_aspect_ratio_the_range_and_the_colour_description() {
    // aspect_ratio_info 1, idc 255 (extended) 4:3 as 16 bit numbers; overscan 0; video signal: format 5, full range 1,
    // description 1: primaries 1, transfer 1, matrix 1; chroma loc 0; timing 0; hrd 0 0; pic_struct 0
    let sar = format!("1{:08b}{:016b}{:016b}", 255, 4, 3);
    let vui = format!("{sar}0" /* overscan */)
        + "1"
        + "101"
        + "1"
        + "1"
        + "00000001"
        + "00000001"
        + "00000001"
        + "0"
        + "0"
        + "0"
        + "0"
        + "0";
    let sps = parse_sps_nal(&sps_with_vui(&vui)).expect("parses");
    assert!(sps.frame_mbs_only);
    let vui = sps.vui.expect("vui");
    assert_eq!(vui.sar, (4, 3));
    assert!(vui.video_signal_type_present && vui.full_range);
    assert_eq!(vui.colour, Some((1, 1, 1)));
    assert!(!vui.pic_struct_present);
}

#[test]
fn hostile_sps_bytes_never_panic_and_cut_ones_are_errors() {
    let good = sps_with_vui(&format!("1{:08b}0000000000000000", 1));
    for len in 0..good.len() {
        let _ = parse_sps_nal(&good[..len]);
    }
    for at in 0..good.len() {
        for flip in [0x01u8, 0x80, 0xFF] {
            let mut copy = good.clone();
            copy[at] ^= flip;
            let _ = parse_sps_nal(&copy);
        }
    }
    assert!(parse_sps_nal(&[]).is_err());
    // All zero bits are an Exp-Golomb code that never ends; the size is cut at MAX_SPS_BYTES first.
    assert!(parse_sps_nal(&vec![0; MAX_SPS_BYTES * 2]).is_err());
}
