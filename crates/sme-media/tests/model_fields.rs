// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The shared model's language, disposition and codec private data against the reference ffprobe's full
//! output for the tiny fixtures (`corpus/golden/fixtures-ffprobe/`, 8.1.3-Jellyfin, the command of CLI-01 V01).
//! Attachment streams (`mkv_multi.mkv` stream 4) are not in the model yet and are skipped by index.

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
use sme_media::probe_reader;
use std::path::Path;

const FIXTURES: [&str; 8] = [
    "h264_aac.mp4",
    "h264_aac_fmp4.mp4",
    "h264_aac.mkv",
    "vp9_opus.webm",
    "mkv_multi.mkv",
    "mp4_bframes.mp4",
    "mp4_editlist.mp4",
    "mov_qt.mov",
];

fn reference(name: &str) -> Json {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-ffprobe")
        .join(format!("{name}.json"));
    parse_json(&std::fs::read_to_string(path).expect("reference committed")).expect("valid JSON")
}

#[test]
fn language_disposition_and_codec_private_equal_the_reference_for_every_fixture() {
    for name in FIXTURES {
        let result = probe_reader(std::fs::File::open(fixtures().join(name)).expect("fixture")).expect("probes");
        let reference = reference(name);
        let expected = reference.get("streams").arr();
        for stream in &result.streams {
            let e = expected
                .iter()
                .find(|e| e.get("index").num() == Some(stream.index as f64))
                .unwrap_or_else(|| panic!("{name}: no reference stream {}", stream.index));
            let at = format!("{name} stream {}", stream.index);
            assert_eq!(
                stream.language.as_deref(),
                e.get("tags").get("language").str(),
                "{at} language"
            );
            let d = e.get("disposition");
            let flag = |key: &str| d.get(key).num() == Some(1.0);
            let ours = stream.disposition;
            for (key, value) in [
                ("default", ours.default),
                ("dub", ours.dub),
                ("original", ours.original),
                ("comment", ours.comment),
                ("forced", ours.forced),
                ("hearing_impaired", ours.hearing_impaired),
                ("visual_impaired", ours.visual_impaired),
                ("attached_pic", ours.attached_pic),
            ] {
                assert_eq!(value, flag(key), "{at} disposition.{key}");
            }
            let extradata = e.get("extradata_size").num().unwrap_or(0.0);
            // An attachment's data is not kept (`codec_private` is empty); its length is the `extradata_size` of the extra.
            let kept = match stream.kind {
                sme_media::probe::StreamKind::Attachment => {
                    stream.ffprobe_extra.as_ref().map_or(0, |x| x.extradata_size)
                }
                _ => stream.codec_private.len(),
            };
            assert_eq!(kept as f64, extradata, "{at} codec private bytes");
        }
    }
}
