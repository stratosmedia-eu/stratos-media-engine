// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Regression measurements for MP4 edit-list timing.

use super::probe::probe_detailed;
use crate::probe::TimeValue;
use crate::source::SliceSource;

struct Case {
    name: &'static str,
    bytes: &'static [u8],
    format_duration: &'static str,
    starts: [&'static str; 2],
    stream_durations: [&'static str; 2],
}

const CASES: [Case; 6] = [
    Case {
        name: "-ss 0.1 -t 1",
        bytes: include_bytes!("../../tests/fixtures/elst_rules/ss01_t1.mp4"),
        format_duration: "1.428000",
        starts: ["0.200000", "0.072000"],
        stream_durations: ["1.300000", "1.280000"],
    },
    Case {
        name: "-ss 0.5 -t 2",
        bytes: include_bytes!("../../tests/fixtures/elst_rules/ss05_t2.mp4"),
        format_duration: "2.828000",
        starts: ["0.200000", "0.072000"],
        stream_durations: ["2.700000", "2.688000"],
    },
    Case {
        name: "-ss 1.0 -t 3",
        bytes: include_bytes!("../../tests/fixtures/elst_rules/ss10_t3.mp4"),
        format_duration: "4.328000",
        starts: ["0.200000", "0.072000"],
        stream_durations: ["4.200000", "4.224000"],
    },
    Case {
        name: "-ss 1.5 -t 4",
        bytes: include_bytes!("../../tests/fixtures/elst_rules/ss15_t4.mp4"),
        format_duration: "5.828000",
        starts: ["0.200000", "0.072000"],
        stream_durations: ["5.700000", "5.632000"],
    },
    Case {
        name: "-ss 2.5 -t 1",
        bytes: include_bytes!("../../tests/fixtures/elst_rules/ss25_t1.mp4"),
        format_duration: "1.908008",
        starts: ["0.208008", "0.000000"],
        stream_durations: ["1.700000", "1.792000"],
    },
    Case {
        name: "-ss 4.0 -t 3",
        bytes: include_bytes!("../../tests/fixtures/elst_rules/ss40_t3.mp4"),
        format_duration: "3.487988",
        starts: ["0.287988", "0.000000"],
        stream_durations: ["3.200000", "3.328000"],
    },
];

fn seconds(value: Option<TimeValue>) -> Option<String> {
    value.and_then(TimeValue::ffprobe_seconds)
}

#[test]
fn edit_list_start_and_duration_match_ffprobe_for_six_b_frame_copies() {
    for case in CASES {
        let probe = probe_detailed(&mut SliceSource::new(case.bytes)).expect(case.name);
        assert_eq!(
            seconds(probe.probe.format.duration),
            Some(case.format_duration.to_owned()),
            "format duration: {}",
            case.name
        );
        assert_eq!(probe.tracks.len(), 2, "track count: {}", case.name);
        assert_eq!(probe.probe.streams.len(), 2, "stream count: {}", case.name);
        for (i, ((track, stream), (start, duration))) in probe
            .tracks
            .iter()
            .zip(&probe.probe.streams)
            .zip(case.starts.iter().zip(case.stream_durations.iter()))
            .enumerate()
        {
            assert_eq!(
                seconds(track.start),
                Some((*start).to_owned()),
                "start: {} stream {i}",
                case.name
            );
            assert_eq!(
                seconds(stream.duration),
                Some((*duration).to_owned()),
                "stream duration: {} stream {i}",
                case.name
            );
            assert!(!track.edits.is_empty(), "edit list missing: {} stream {i}", case.name);
        }
    }
}
