// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! the Theora identification header against the reference. Each `tests/fixtures/theora_header/<name>.hdr` is a
//! 42-byte identification packet (made by the reference's libtheora, most of them patched); `<name>.expected` holds the
//! stream fields the reference `ffprobe` printed for it. An empty file means `ffprobe` failed.

use sme_media::theora_header::{decoder_fields, parse};
use std::collections::HashMap;
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/theora_header")
}

fn gcd(a: u32, b: u32) -> u32 {
    if b == 0 { a.max(1) } else { gcd(b, a % b) }
}

#[test]
fn every_header_reads_like_the_reference() {
    let mut names: Vec<String> = std::fs::read_dir(dir())
        .expect("fixture directory")
        .filter_map(|entry| entry.ok()?.file_name().into_string().ok())
        .filter_map(|name| name.strip_suffix(".hdr").map(str::to_owned))
        .collect();
    names.sort();
    assert!(names.len() >= 25, "the fixtures are there");
    let mut served = 0;
    for name in &names {
        let header = std::fs::read(dir().join(format!("{name}.hdr"))).expect("header");
        let text = std::fs::read_to_string(dir().join(format!("{name}.expected"))).expect("expected");
        let expected: HashMap<&str, &str> = text.lines().filter_map(|l| l.split_once(' ')).collect();
        let (demuxer, decoder) = (parse(&header), decoder_fields(&header));
        if expected.is_empty() {
            assert!(
                demuxer.is_err() || decoder.is_err(),
                "{name}: ffprobe failed, so must the parsers"
            );
            continue;
        }
        served += 1;
        let demuxer = demuxer.unwrap_or_else(|e| panic!("{name}: demuxer {e:?}"));
        let decoder = decoder.unwrap_or_else(|e| panic!("{name}: decoder {e:?}"));
        let number = |key: &str| expected.get(key).and_then(|v| v.parse::<u32>().ok());
        assert_eq!(number("width"), Some(decoder.width), "{name}: width");
        assert_eq!(number("height"), Some(decoder.height), "{name}: height");
        assert_eq!(number("coded_width"), Some(decoder.coded_width), "{name}: coded_width");
        assert_eq!(
            number("coded_height"),
            Some(decoder.coded_height),
            "{name}: coded_height"
        );
        assert_eq!(
            expected.get("pix_fmt").copied(),
            Some(decoder.pixel_format.name()),
            "{name}: pix_fmt"
        );
        assert_eq!(
            expected.get("color_space").copied(),
            decoder.color_space,
            "{name}: color_space"
        );
        assert_eq!(
            expected.get("color_transfer").copied(),
            decoder.color_transfer,
            "{name}: color_transfer"
        );
        assert_eq!(
            expected.get("color_primaries").copied(),
            decoder.color_primaries,
            "{name}: color_primaries"
        );
        let sar = decoder.sample_aspect_ratio.map(|r| format!("{}:{}", r.num, r.den));
        assert_eq!(
            expected.get("sample_aspect_ratio").map(|v| (*v).to_owned()),
            sar,
            "{name}: sar"
        );
        // ffprobe's `r_frame_rate` is avformat's estimate; for a rate of 2147483647/2147483645 it prints 1/1, which the
        // later Ogg probe card has to model, so that header is left out here.
        if name != "fps_huge" {
            let divisor = gcd(demuxer.frame_rate_num, demuxer.frame_rate_den);
            let rate = format!(
                "{}/{}",
                demuxer.frame_rate_num / divisor,
                demuxer.frame_rate_den / divisor
            );
            assert_eq!(
                expected.get("r_frame_rate").map(|v| (*v).to_owned()),
                Some(rate),
                "{name}: r_frame_rate"
            );
        }
    }
    assert!(
        served >= 15,
        "enough headers that the reference reads, not only refusals"
    );
}

#[test]
fn cut_headers_never_panic() {
    let header = std::fs::read(dir().join("size_64x36_420_10fps.hdr")).expect("header");
    for cut in 0..header.len() {
        let part = header.get(..cut).unwrap_or_default();
        let _ = parse(part);
        let _ = decoder_fields(part);
    }
}
