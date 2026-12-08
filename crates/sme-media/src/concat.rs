// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Nicolas George
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported the bounded concat script grammar, 2026-12-08.
// Derived from: ffmpeg/libavformat/concatdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/demux.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/avstring.c @ 1041abdc962f
// Derived from: ffmpeg/libavutil/parseutils.c @ 1041abdc962f

//! Bounded `file` and `duration` directives from the virtual concatenation demuxer. Parsing does no I/O.

use crate::analysis::{
    limits::Budget,
    timings::{self, StreamTimes},
};
use crate::malformed::{Error, Malformed, Result};
use crate::probe::{Container, ProbeResult, StreamKind};
use crate::source::ByteSource;

/// Bytes read from one explicitly named concat script.
pub const MAX_SCRIPT_BYTES: u64 = 256 * 1024;
/// Largest line the local subset reads, including the complete quoted file name.
const MAX_LINE_BYTES: usize = 4096;
/// Enough entries for a disc title without arbitrary nesting or unbounded file opens.
const MAX_FILES: usize = 128;
const SPACE: &[char] = &[' ', '\t', '\r', '\n'];
const UNSUPPORTED: Error = Error::Unsupported("concat script outside the local file and duration subset");

/// One script entry, in its original order.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Decoded file token, before it is resolved against the script's location.
    pub name: String,
    /// Optional stated duration in microseconds.
    pub duration_us: Option<i64>,
}

/// Probe the first TS entry and derive the outer format's bit rate when the script has no duration.
///
/// # Errors
///
/// The file must have a supported transport probe and two initial demuxed packets.
pub fn probe_transport(source: &mut dyn ByteSource) -> Result<(ProbeResult, Option<u64>)> {
    if !matches!(crate::probe::detect(source)?, Container::MpegTs { .. }) {
        return Err(UNSUPPORTED);
    }
    let (probe, first_packets) = crate::ts_probe::probe_with_packet_prefix(source, Budget::default())?;
    if first_packets.contains(&None) {
        return Err(UNSUPPORTED);
    }
    // For the two-track concat subset both sets of codec parameters and video rates are already known. The outer
    // analysis stops as soon as both tracks have a first DTS. Only a second video packet before the first audio
    // packet makes the aggregate bit rate unknown (`estimate_timings_from_bit_rate`, demux.c).
    let mut streams: Vec<_> = probe
        .streams
        .iter()
        .map(|stream| StreamTimes {
            time_base: (1, 90_000),
            start: None,
            duration: None,
            bit_rate: stream.bit_rate.and_then(|rate| i64::try_from(rate).ok()).unwrap_or(0),
            text: false,
            video_with_packets: stream.kind == StreamKind::Video && first_packets == [Some(stream.index); 2],
        })
        .collect();
    // Header parsing already consumed the whole list, so no script bytes remain for a duration estimate.
    let (_, timing) = timings::estimate(&mut streams, None, 0);
    let aggregate = u64::try_from(timing.bit_rate).ok().filter(|&rate| rate != 0);
    Ok((probe, aggregate))
}

/// Read the subset of concat scripts containing only `file` and `duration` directives.
///
/// # Errors
///
/// An unsupported directive, unsafe name, malformed value or named limit stops the script before any files are opened.
pub fn parse(bytes: &[u8], safe: bool) -> Result<Vec<Entry>> {
    if bytes.len() as u64 > MAX_SCRIPT_BYTES || bytes.contains(&0) {
        return Err(UNSUPPORTED);
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|error| Malformed::new(error.valid_up_to() as u64, "non-UTF-8 concat script"))?;
    let mut entries: Vec<Entry> = Vec::new();
    for line in text.split('\n') {
        if line.len() > MAX_LINE_BYTES {
            return Err(UNSUPPORTED);
        }
        let line = line.trim_start_matches(SPACE);
        let (keyword, args) = line.split_once(SPACE).unwrap_or((line, ""));
        match keyword {
            "" => (),
            comment if comment.starts_with('#') => (),
            "ffconcat" => {
                let mut words = args.split(SPACE).filter(|word| !word.is_empty());
                if words.next() != Some("version") || words.next() != Some("1.0") {
                    return Err(UNSUPPORTED);
                }
            }
            "file" => {
                let name = file_token(args.trim_start_matches(SPACE));
                if name.is_empty() || entries.len() >= MAX_FILES {
                    return Err(UNSUPPORTED);
                }
                if safe && !safe_filename(&name) {
                    return Err(Error::Unsupported("a concat filename rejected by -safe 1"));
                }
                entries.push(Entry {
                    name,
                    duration_us: None,
                });
            }
            "duration" => {
                let value = args.trim_start_matches(SPACE).split(SPACE).next().ok_or(UNSUPPORTED)?;
                entries.last_mut().ok_or(UNSUPPORTED)?.duration_us = Some(duration_us(value).ok_or(UNSUPPORTED)?);
            }
            _ => return Err(UNSUPPORTED),
        }
    }
    if entries.is_empty() {
        return Err(UNSUPPORTED);
    }
    Ok(entries)
}

fn file_token(text: &str) -> String {
    let mut chars = text.chars();
    let mut out = String::new();
    while let Some(ch) = chars.next() {
        match ch {
            '\\' => out.push(chars.next().unwrap_or(ch)),
            '\'' => out.extend(chars.by_ref().take_while(|&ch| ch != '\'')),
            ch if SPACE.contains(&ch) => break,
            _ => out.push(ch),
        }
    }
    out
}

fn safe_filename(name: &str) -> bool {
    let mut component_start = true;
    for byte in name.bytes() {
        if byte.is_ascii_alphanumeric() || matches!(byte, b'_' | b'-') {
            component_start = false;
        } else if component_start {
            return false;
        } else if byte == b'/' {
            component_start = true;
        } else if byte != b'.' {
            return false;
        }
    }
    true
}

fn duration_us(text: &str) -> Option<i64> {
    let (whole, fraction) = text.split_once('.').unwrap_or((text, ""));
    if whole.is_empty()
        || text.ends_with('.')
        || !whole.bytes().chain(fraction.bytes()).all(|byte| byte.is_ascii_digit())
    {
        return None;
    }
    let micros = fraction
        .bytes()
        .take(6)
        .zip([100_000, 10_000, 1_000, 100, 10, 1])
        .map(|(byte, place)| i64::from(byte - b'0') * place)
        .sum::<i64>();
    whole.parse::<i64>().ok()?.checked_mul(1_000_000)?.checked_add(micros)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn safe_name_is_checked_after_the_concat_token_is_decoded() {
        let script = b"ffconcat version 1.0\nfile 'disc dir/'part\\'1.m2ts\nduration 0.1234567\n";
        assert!(parse(script, true).is_err());
        assert_eq!(
            parse(script, false).expect("safe 0"),
            [Entry {
                name: "disc dir/part'1.m2ts".to_owned(),
                duration_us: Some(123_456),
            }]
        );
        for path in [
            ".hidden.ts",
            "disk/../part.ts",
            "/disk/part.ts",
            "disk//part.ts",
            "file:part.ts",
        ] {
            assert!(parse(format!("file '{path}'").as_bytes(), true).is_err(), "{path}");
        }
        assert!(parse(b"# comment\nfile disk/Part-1_2.ts\nduration 0.5\n", true).is_ok());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_script_bytes_are_bounded(data in proptest::collection::vec(proptest::prelude::any::<u8>(), 0..8192)) {
            let _ = parse(&data, true);
            let _ = parse(&data, false);
        }
    }
}
