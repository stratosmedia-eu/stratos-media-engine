// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: ported to Rust as an AQTitle reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/aqtitledec.c @ 1041abdc962f

//! AQTitle subtitles: what `aqt_read_header` makes of a file. A marker line `-->> N` starts an event at frame N; the
//! text lines after it (blank lines are skipped) are one cue, joined with a newline, until the next marker. The frame rate is
//! the reference's default `subfps` of 25/1, so frame N starts at N times 40 ms.
//!
//! A cue ends at the marker that follows it in the file, when that frame is not before its own (the reference sets the
//! duration of the last cue with text at each marker). Otherwise, and for the last cue, the end is the next cue's start in
//! time order (the shared queue rule of `finish_timed`), and the last one in time is dropped with a warning. Text before the
//! first marker is skipped with a warning (the reference refuses those packets too).

use super::{Lines, MAX_CUE_LINES, MAX_SUBTITLE_CUES, Subtitles, Timed, finish_timed, take_number, text_of};
use crate::malformed::Malformed;

/// Digits read for a frame number: 18, enough for the frame times to stay in `u64` milliseconds.
const MAX_FRAME_DIGITS: usize = 18;

/// Milliseconds per frame at the default `subfps` of 25/1.
const MS_PER_FRAME: u64 = 40;

/// The frame of a marker line `-->> N` (the blanks after `-->>` are skipped, as `sscanf` does), or `None`.
fn marker(line: &[u8]) -> Option<u64> {
    let rest = line.strip_prefix(b"-->>")?;
    let blanks = rest.iter().take_while(|&&b| b == b' ' || b == b'\t').count();
    let (frame, _) = take_number(rest.get(blanks..)?, MAX_FRAME_DIGITS)?;
    Some(frame)
}

/// An event being read: its frame, and its text lines.
struct Open {
    line: usize,
    offset: u64,
    frame: u64,
    text: Vec<String>,
}

/// Reads an AQTitle file.
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit, more cues than the limit, or more text lines in
/// one cue than [`MAX_CUE_LINES`].
pub fn parse_aqtitle(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    let mut events: Vec<Timed> = Vec::new();
    let mut open: Option<Open> = None;
    let mut warned_before_marker = false;
    for line in Lines::new(data)? {
        let line = line?;
        if let Some(frame) = marker(line.bytes) {
            if let Some(done) = open.take() {
                push(done, Some(frame), &mut events, &mut out)?;
            }
            open = Some(Open {
                line: line.number,
                offset: line.offset,
                frame,
                text: Vec::new(),
            });
            continue;
        }
        if line.bytes.is_empty() {
            continue;
        }
        let Some(event) = open.as_mut() else {
            if !warned_before_marker {
                warned_before_marker = true;
                out.warn(line.number, "subtitle text before the first marker; skipped");
            }
            continue;
        };
        if event.text.len() >= MAX_CUE_LINES {
            return Err(Malformed::new(line.offset, "cue with more lines than the limit"));
        }
        event.text.push(text_of(line.bytes, &mut lossy));
    }
    if let Some(done) = open.take() {
        push(done, None, &mut events, &mut out)?;
    }
    finish_timed(events, &mut out)?;
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok(out)
}

/// Adds a finished event (its lines joined with a newline) to the list of timed events. An event without text makes no cue.
/// `closing` is the frame of the marker that ended it: its end when that frame is not before the event's own frame.
fn push(event: Open, closing: Option<u64>, events: &mut Vec<Timed>, out: &mut Subtitles) -> Result<(), Malformed> {
    if event.text.is_empty() {
        return Ok(());
    }
    if events.len() >= MAX_SUBTITLE_CUES {
        return Err(Malformed::new(event.offset, "more cues than the limit"));
    }
    let (Some(start), end) = (
        event.frame.checked_mul(MS_PER_FRAME),
        closing
            .filter(|&c| c >= event.frame)
            .and_then(|c| c.checked_mul(MS_PER_FRAME)),
    ) else {
        out.warn(event.line, "frame beyond the limit; dropped");
        return Ok(());
    };
    events.push(Timed {
        line: event.line,
        offset: event.offset,
        start,
        end,
        text: event.text.join("\n"),
        keeps_empty_text: false,
    });
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(text: &str) -> Subtitles {
        parse_aqtitle(text.as_bytes()).expect("a readable AQTitle file")
    }

    #[test]
    fn aqtitle_frames_at_25_fps_and_the_next_marker_ends_a_cue() {
        let sub = cues("-->> 25\nfirst\n-->> 75\nsecond line\nthird line\n-->> 100\nlast\n");
        let spans: Vec<(u64, u64, &str)> = sub
            .cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect();
        assert_eq!(
            spans,
            vec![(1000, 3000, "first"), (3000, 4000, "second line\nthird line")]
        );
        assert_eq!(sub.warnings.len(), 1, "the last cue has no end");
    }

    #[test]
    fn aqtitle_blank_lines_are_skipped_and_out_of_order_markers_are_sorted() {
        let sub = cues("-->> 50\n\nb\n-->> 25\na\n\n-->> 100\nc\n-->> 150\nd\n");
        let spans: Vec<(u64, u64, &str)> = sub
            .cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect();
        assert_eq!(spans, vec![(1000, 4000, "a"), (2000, 4000, "b"), (4000, 6000, "c")]);
    }

    #[test]
    fn aqtitle_text_before_the_first_marker_is_skipped_with_one_warning() {
        let sub = cues("lost\nalso lost\n-->> 25\nkept\n-->> 50\nnext\n");
        assert_eq!(sub.cues[0].text, "kept");
        assert_eq!(
            sub.warnings.len(),
            2,
            "one for the text before the marker, one for the last cue"
        );
    }

    #[test]
    fn aqtitle_truncated_and_huge_inputs_do_not_panic() {
        let full = "-->> 25\nfirst\n-->> 50\nsecond\n";
        for n in 0..full.len() {
            let _ = parse_aqtitle(&full.as_bytes()[..n]);
        }
        let _ = parse_aqtitle(b"-->> 999999999999999999999\nx\n-->> 1\ny\n");
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_aqtitle(&data);
        }

        #[test]
        fn marker_soup_never_panics(text in "[0-9>\\-a-z \\n]{0,300}") {
            let _ = parse_aqtitle(text.as_bytes());
        }
    }
}
