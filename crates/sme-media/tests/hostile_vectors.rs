// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! CORPUS-03: the measured vectors of the calibrations (H.264 SPS and `avcC`; HEVC SPS
//! and `hvcC`) as the small MP4 files of `corpus/golden/hostile/vectors/`, walked through the probe and the packet source.
//!
//! Every file must come out as a normal result: the probe and the remux plan's packet source (`Mp4PacketSource`) return
//! `Ok` or an error, never panic or hang, and each file is at most 64 KiB. Where the reference ffprobe's verdict is in the
//! manifest (`kept`: it reports a profile or pixel format for the video stream; `refused`: it does not), the answer of the
//! H.264 or HEVC parameter-set reader must be the same; a difference passes only when it is listed in [`KNOWN`] with its reason, and a listed
//! difference that no longer occurs fails the test, so the list cannot go stale.
//! The files and the manifest are made by `scripts/corpus/hostile_vectors.py`.

#[path = "common/json.rs"]
mod json;
#[path = "common/json_arr.rs"]
mod json_arr;
#[path = "common/json_get.rs"]
mod json_get;

use json::{Json, parse_json};
use sme_media::h264_sps::sps_of_avcc;
use sme_media::hevc_sps::sps_of_hvcc;
use sme_media::mp4::probe::probe_detailed;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::source::ReaderSource;
use std::collections::BTreeSet;
use std::fs::File;
use std::path::{Path, PathBuf};

/// The most a committed hostile file may be (CORPUS-03).
const MAX_FILE: u64 = 64 * 1024;

/// Files where the probe's verdict differs from the reference's, with the reason.
const KNOWN: [(&str, &str); 7] = [
    ("acal_009_h264_sps.mp4", NO_PIXEL_FORMAT),
    ("acal_010_h264_sps.mp4", OVERREAD_VUI),
    (
        "xcal_001_h264_sps.mp4",
        "ffprobe -v warning: `Unknown SAR index: 33`, then no pixel format; the reader accepts the SPS",
    ),
    ("xcal_005_h264_sps.mp4", OVERREAD_VUI),
    ("xcal_006_h264_sps.mp4", NO_PIXEL_FORMAT),
    ("xcal_012_h264_sps.mp4", NO_PIXEL_FORMAT),
    ("xcal_016_h264_sps.mp4", OVERREAD_VUI),
];

/// ffprobe logs nothing about the SPS but reports no pixel format (`unspecified pixel format`); the reader accepts it.
const NO_PIXEL_FORMAT: &str = "ffprobe reports no pixel format and logs no reason; the reader accepts the SPS";
/// The reader accepts an SPS whose VUI runs past its end; the reference's `Overread VUI by 8 bits` ends in no pixel format.
const OVERREAD_VUI: &str =
    "ffprobe -v warning: `Overread VUI by 8 bits`, then no pixel format; the reader accepts the SPS";

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../../corpus/golden/hostile/vectors")
}

/// The payload of the first box of type `tag` (`avcC` or `hvcC`), the parameter-set record the readers take.
fn record<'a>(data: &'a [u8], tag: &[u8; 4]) -> Option<&'a [u8]> {
    let at = data.windows(4).position(|w| w == tag)?;
    let size = u32::from_be_bytes(data.get(at.checked_sub(4)?..at)?.try_into().ok()?) as usize;
    data.get(at + 4..(at - 4).checked_add(size)?)
}

/// What the product's parameter-set readers (the ones the probe and the remux paths use for profile, size and colour)
/// make of the file's record: `kept` when they accept it, else `refused`. Also runs the probe and the packet source of
/// the remux plan, which must return a result whatever the record holds, never panic.
fn verdict(path: &Path, codec: &str) -> &'static str {
    let data = std::fs::read(path).expect("the vector file exists");
    let open = || ReaderSource::new(File::open(path).expect("the vector file exists")).expect("the file has a length");
    let _ = probe_detailed(&mut open());
    let _ = Mp4PacketSource::open(&mut open(), &[]);
    let kept = if codec == "hevc" {
        record(&data, b"hvcC").is_some_and(|r| matches!(sps_of_hvcc(r), Ok(Some(_))))
    } else {
        record(&data, b"avcC").is_some_and(|r| matches!(sps_of_avcc(r), Ok(Some(_))))
    };
    if kept { "kept" } else { "refused" }
}

#[test]
fn vectors_walk_through_probe_and_packet_source_with_the_reference_verdict() {
    let dir = dir();
    let text = std::fs::read_to_string(dir.join("manifest.json")).expect("manifest.json is committed");
    let manifest = parse_json(&text).expect("manifest.json is JSON");
    let items = manifest.get("items").arr();
    assert!(
        items.len() >= 200,
        "the set holds at least 200 vectors, got {}",
        items.len()
    );
    let mut differences = BTreeSet::new();
    for item in items {
        let file = item.get("file").str().expect("item has a file");
        let path = dir.join(file);
        let size = std::fs::metadata(&path).expect("the file exists").len();
        assert!(size <= MAX_FILE, "{file} is {size} bytes");
        let expected = item.get("reference").get("verdict").str().expect("item has a verdict");
        let got = verdict(&path, item.get("codec").str().expect("item has a codec"));
        if got != expected {
            differences.insert(file.to_owned());
            if !KNOWN.iter().any(|(name, _)| name == &file) {
                println!(
                    "DIFF {file} ({}): reference {expected}, probe {got}",
                    item.get("set").str().unwrap_or("")
                );
            }
        }
    }
    let unexplained: Vec<_> = differences
        .iter()
        .filter(|f| !KNOWN.iter().any(|(n, _)| n == &f.as_str()))
        .collect();
    let stale: Vec<_> = KNOWN.iter().filter(|(n, _)| !differences.contains(*n)).collect();
    assert!(
        unexplained.is_empty(),
        "{} files differ from the reference: {unexplained:?}",
        unexplained.len()
    );
    assert!(stale.is_empty(), "KNOWN lists files that now agree: {stale:?}");
    let _ = Json::Null;
}
