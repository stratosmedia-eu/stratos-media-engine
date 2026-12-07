// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The TAK header against the pinned reference ffprobe 8.1.3-1 on hand-built files (the reference has no TAK encoder, B1).
//! `tests/fixtures/tak/` holds each file with the reference's answer: `<name>.ffprobe.jsonc` when it opened the file
//! (streams, format and packets), `<name>.ffprobe.error` when it refused.

use std::fs;
use std::path::PathBuf;

use sme_media::tak_header::{PROBE_EXTENSION, TakStreamInfo, check_crc, decode_frame_header, parse, probe_score};

/// Files the reference opens and this parser refuses, with why (module docs, "Where this differs").
const STRICTER: [(&str, &str); 1] = [(
    "tak_skip_past_end_big",
    "a 16 MiB block skipped from a 60-byte file: the reference's seek past its buffer succeeds, ours is an error",
)];

/// The names of the channel mask bits, as ffprobe prints a layout it has no name for.
const CHANNEL_NAMES: [&str; 18] = [
    "FL", "FR", "FC", "LFE", "BL", "BR", "FLC", "FRC", "BC", "SL", "SR", "TC", "TFL", "TFC", "TFR", "TBL", "TBC", "TBR",
];

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/tak")
}

fn names() -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir())
        .unwrap()
        .filter_map(|entry| {
            let name = entry.unwrap().file_name().into_string().unwrap();
            name.strip_suffix(".tak").map(str::to_owned)
        })
        .collect();
    names.sort();
    names
}

/// The text between two markers of the golden.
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

fn expected_layout_name(info: &TakStreamInfo) -> String {
    let names: Vec<&str> = (0..18)
        .filter(|bit| info.channel_mask & (1 << bit) != 0)
        .map(|bit| CHANNEL_NAMES[bit])
        .collect();
    names.join("+")
}

/// What the reference's TAK parser makes of the frames after the header: a packet per frame header whose CRC is right,
/// with the duration of the last stream info seen, the frame's own last-frame count when it has one, and the key flag
/// for a frame that carries stream info (`tak_parse`).
fn walk_frames(bytes: &[u8], start: usize, first_info: TakStreamInfo) -> Vec<(usize, u32, bool)> {
    let mut info = first_info;
    let mut frames = Vec::new();
    let mut at = start;
    while at + 1 < bytes.len() {
        if bytes[at] == 0xFF && bytes[at + 1] == 0xA0 {
            if let Ok(header) = decode_frame_header(&bytes[at..]) {
                if check_crc(&bytes[at..at + header.len]) {
                    if let Some(new_info) = header.info {
                        info = new_info;
                    }
                    let duration = if header.last_frame_samples != 0 {
                        header.last_frame_samples
                    } else {
                        info.frame_samples
                    };
                    frames.push((at, duration, header.info.is_some()));
                    at += header.len;
                    continue;
                }
            }
        }
        at += 1;
    }
    frames
}

fn check_opened(name: &str, bytes: &[u8], golden: &str) {
    let header = parse(bytes).unwrap_or_else(|e| panic!("{name}: the reference opened it, we said {e}"));
    let info = header.stream_info.unwrap_or_else(|| panic!("{name}: no stream info"));
    assert!(header.has_tag, "{name}");
    assert_eq!(probe_score(bytes), PROBE_EXTENSION, "{name}");
    let streams = between(golden, "\"streams\": [", "\"format\": {");
    let format = between(golden, "\"format\": {", "\u{0}");
    let packets = between(golden, "\"packets\": [", "\"streams\": [");

    assert_eq!(first(streams, "codec_name").as_deref(), Some("tak"), "{name}");
    assert_eq!(
        first(streams, "sample_rate"),
        Some(info.sample_rate.to_string()),
        "{name} sample rate"
    );
    assert_eq!(
        first(streams, "channels"),
        Some(info.output_channels().to_string()),
        "{name} channels"
    );
    assert_eq!(
        first(streams, "bits_per_raw_sample"),
        Some(info.bits_per_sample.to_string()),
        "{name} bits"
    );
    let sample_format = match info.bits_per_sample {
        8 => "u8p",
        16 => "s16p",
        _ => "s32p",
    };
    assert_eq!(
        first(streams, "sample_fmt").as_deref(),
        Some(sample_format),
        "{name} sample format"
    );
    assert_eq!(
        first(streams, "start_time").as_deref(),
        Some("0.000000"),
        "{name} start time"
    );
    assert_eq!(
        first(streams, "time_base"),
        Some(format!("1/{}", info.sample_rate)),
        "{name} time base"
    );
    assert_eq!(
        first(streams, "extradata_size"),
        Some(header.extradata.len().to_string()),
        "{name} extradata"
    );
    // The duration: the sample count when the encoder gave one, else none.
    let duration = (info.samples > 0).then(|| info.samples.to_string());
    assert_eq!(first(streams, "duration_ts"), duration, "{name} duration");
    // The channel layout: the mask's names when there is a mask, else none.
    let layout = first(streams, "channel_layout");
    if info.channel_mask == 0 {
        assert_eq!(layout, None, "{name} layout");
    } else {
        let layout = layout.unwrap_or_else(|| panic!("{name}: no layout"));
        // ffprobe names the layouts it knows (5.1 is front, LFE and back; 5.1(side) has side channels) and describes
        // the others as "N channels (names)".
        let expected = match info.channel_mask {
            0x3F => "5.1".to_owned(),
            0x60F => "5.1(side)".to_owned(),
            _ => format!("{} channels ({})", info.output_channels(), expected_layout_name(&info)),
        };
        assert_eq!(layout, expected, "{name} layout");
    }
    assert_eq!(first(format, "probe_score").as_deref(), Some("50"), "{name}");
    assert_eq!(first(format, "format_name").as_deref(), Some("tak"), "{name}");

    // The APE tag becomes the format's tags.
    let tag_lines = values(between(format, "\"tags\": {", "}"), "Title");
    match header.ape_tag.as_ref() {
        Some(tag) => {
            let title = tag.items.iter().find(|item| item.key == "Title");
            assert_eq!(tag_lines.len(), usize::from(title.is_some()), "{name} tags");
        }
        None => assert!(
            !format.contains("\"tags\""),
            "{name}: the reference found tags, we did not"
        ),
    }

    // The packets: where they start, and with a LAST_FRAME block where they end.
    let positions = values(packets, "pos");
    let sizes: Vec<u64> = values(packets, "size").iter().map(|s| s.parse().unwrap()).collect();
    if let Some(first_pos) = positions.first() {
        assert_eq!(first_pos, &header.data_start.to_string(), "{name} first packet");
    }
    if header.last_frame.is_some() {
        let end = header.data_end.min(u64::try_from(bytes.len()).unwrap());
        assert_eq!(
            sizes.iter().sum::<u64>(),
            end - header.data_start,
            "{name} packet bytes up to data_end"
        );
    }
    if name.starts_with("tak_frames_") {
        let frames = walk_frames(bytes, usize::try_from(header.data_start).unwrap(), info);
        let durations = values(packets, "duration");
        let flags = values(packets, "flags");
        assert_eq!(frames.len(), positions.len(), "{name}: packets");
        for (i, (at, duration, key)) in frames.iter().enumerate() {
            assert_eq!(positions[i], at.to_string(), "{name} packet {i} position");
            assert_eq!(durations[i], duration.to_string(), "{name} packet {i} duration");
            assert_eq!(flags[i].starts_with('K'), *key, "{name} packet {i} key flag");
        }
    }
}

fn check_refused(name: &str, bytes: &[u8], golden: &str) {
    let result = parse(bytes);
    if golden.contains("Could not open codec") {
        // The header reads; the reference's decoder (or its missing parameters) is what refuses the stream.
        let header = result.unwrap_or_else(|e| panic!("{name}: the reference read the header, we said {e}"));
        let unusable = header.stream_info.is_none_or(|info| !info.decoder_supported());
        assert!(
            unusable,
            "{name}: the reference could not open a codec but the parameters look usable"
        );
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
    assert!(names.len() >= 60, "{} fixtures", names.len());
    let (mut opened, mut refused) = (0, 0);
    for name in &names {
        let bytes = fs::read(dir().join(format!("{name}.tak"))).unwrap();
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
    assert_eq!((opened, refused), (names.len() - 21, 21));
}

#[test]
fn no_prefix_of_any_fixture_panics_or_parses_without_its_tag() {
    for name in names() {
        let bytes = fs::read(dir().join(format!("{name}.tak"))).unwrap();
        for len in 0..=bytes.len() {
            let _ = parse(&bytes[..len]);
            let _ = decode_frame_header(&bytes[..len]);
        }
    }
}

#[test]
fn the_wrong_crc_fixtures_list_their_blocks() {
    let bytes = fs::read(dir().join("tak_streaminfo_bad_crc.tak")).unwrap();
    assert_eq!(parse(&bytes).unwrap().bad_crc_blocks, vec![1]);
    let bytes = fs::read(dir().join("tak_md5_bad_crc.tak")).unwrap();
    assert_eq!(parse(&bytes).unwrap().bad_crc_blocks, vec![6]);
    let bytes = fs::read(dir().join("tak_stereo_44100_16.tak")).unwrap();
    assert!(parse(&bytes).unwrap().bad_crc_blocks.is_empty());
}
