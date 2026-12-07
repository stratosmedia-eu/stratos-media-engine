// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Test helpers: the golden probe subset under `corpus/golden/fixtures-probe/` and its comparison with a
//! [`ProbeResult`].

use crate::json::{Json, parse_json};
use sme_media::probe::ProbeResult;
use std::path::Path;

/// The golden probe subset of a fixture, or `None` when `corpus/golden` is not present.
pub fn golden_probe(file: &str) -> Option<Json> {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-probe")
        .join(format!("{file}.probe.json"));
    parse_json(&std::fs::read_to_string(path).ok()?)
}

fn ms(seconds: &str) -> u64 {
    let (whole, fraction) = seconds.split_once('.').unwrap_or((seconds, ""));
    let fraction = format!("{fraction:0<6}");
    whole.parse::<u64>().expect("seconds") * 1000 + (fraction[..6].parse::<u64>().expect("fraction") + 500) / 1000
}

fn optional_u64(value: &Json) -> Option<u64> {
    match value {
        Json::Null => None,
        Json::Str(s) => Some(s.parse().expect("number text")),
        Json::Num(n) => Some(*n as u64),
        other => panic!("not a number: {other:?}"),
    }
}

/// Asserts that a probe result equals a golden probe subset. `stream_durations` false leaves the per-stream duration out
/// (Matroska: FFmpeg's value depends on its packet probing, see `matroska::probe`).
pub fn assert_matches_golden(probe: &ProbeResult, golden: &Json, id: &str, stream_durations: bool) {
    let format = golden.get("format");
    assert_eq!(
        Some(probe.format.format_name()),
        format.get("format_name").str(),
        "{id} format"
    );
    assert_eq!(
        probe.format.duration_ms(),
        format.get("duration").str().map(ms),
        "{id} duration"
    );
    assert_eq!(
        probe.format.duration.and_then(|d| d.ffprobe_seconds()).as_deref(),
        format.get("duration").str(),
        "{id} duration text"
    );
    assert_eq!(
        probe.format.bit_rate,
        optional_u64(format.get("bit_rate")),
        "{id} bit rate"
    );
    let expected = golden.get("streams").arr();
    assert_eq!(probe.streams.len(), expected.len(), "{id} stream count");
    for (s, e) in probe.streams.iter().zip(expected) {
        let at = format!("{id} stream {}", s.index);
        assert_eq!(Some(s.index as f64), e.get("index").num(), "{at} index");
        assert_eq!(Some(s.kind.name()), e.get("codec_type").str(), "{at} type");
        assert_eq!(Some(s.codec_name()), e.get("codec_name").str(), "{at} codec");
        assert_eq!(s.width.map(u64::from), optional_u64(e.get("width")), "{at} width");
        assert_eq!(s.height.map(u64::from), optional_u64(e.get("height")), "{at} height");
        assert_eq!(
            s.sample_rate.map(u64::from),
            optional_u64(e.get("sample_rate")),
            "{at} sample rate"
        );
        assert_eq!(
            s.channels.map(u64::from),
            optional_u64(e.get("channels")),
            "{at} channels"
        );
        assert_eq!(s.channel_layout, e.get("channel_layout").str(), "{at} layout");
        assert_eq!(
            Some(s.time_base.to_string().as_str()),
            e.get("time_base").str(),
            "{at} time base"
        );
        if stream_durations {
            assert_eq!(s.duration_ms(), e.get("duration").str().map(ms), "{at} duration");
            assert_eq!(
                s.duration.and_then(|d| d.ffprobe_seconds()).as_deref(),
                e.get("duration").str(),
                "{at} duration text"
            );
        }
        assert_eq!(s.language.as_deref(), e.get("language").str(), "{at} language");
        let disposition = e.get("disposition");
        assert_eq!(
            s.disposition.default,
            disposition.get("default").num() == Some(1.0),
            "{at} default"
        );
        assert_eq!(
            s.disposition.forced,
            disposition.get("forced").num() == Some(1.0),
            "{at} forced"
        );
    }
}
