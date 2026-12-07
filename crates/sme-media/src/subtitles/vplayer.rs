// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Clément Bœsch
// Copyright (c) Stratos Contributors. Modified: ported to Rust as a VPlayer reader, 2026-10-30.
// Derived from: ffmpeg/libavformat/vplayerdec.c @ 1041abdc962f

//! VPlayer subtitles: what `read_ts` and `vplayer_read_header` make of a file. A line is one cue:
//! `hh:mm:ss.ff` or `hh:mm:ss`, then one of `:`, ` ` or `=`, then the text (which starts after that character).
//! The time is in hundredths of a second as FFmpeg's time base has it: the `ff` digits are added as they are (`.5` is 5
//! hundredths, `.05` is 5 as well, as the reference reads them). A cue ends where the next one starts.
//!
//! The text is read as plain text: leading spaces are dropped (as the reference's text decoder does).

use super::{Lines, MAX_SUBTITLE_CUES, Subtitles, Timed, finish_timed, take_number, text_of};
use crate::malformed::Malformed;

/// Digits read for one time value: 9, as the other readers allow.
const MAX_TIME_DIGITS: usize = 9;

/// Milliseconds per VPlayer tick (1/100 s).
const MS_PER_TICK: u64 = 10;

/// Reads `hh:mm:ss[.ff]` and the separator at the start of `line`. Returns the time in ticks (hundredths) and the offset
/// of the text (the byte after the separator).
fn timing(line: &[u8]) -> Option<(u64, usize)> {
    let (hours, used) = take_number(line, MAX_TIME_DIGITS)?;
    let at = colon_at(line, used)?;
    let (minutes, used) = take_number(line.get(at..)?, MAX_TIME_DIGITS)?;
    let at = colon_at(line, at + used)?;
    let (seconds, used) = take_number(line.get(at..)?, MAX_TIME_DIGITS)?;
    let base = hours
        .checked_mul(3600)?
        .checked_add(minutes.checked_mul(60)?)?
        .checked_add(seconds)?;
    let after = at + used;
    // `.ff`: the digits are added to the hundredths as they are.
    let (fraction, after) = match line.get(after) {
        Some(b'.') => {
            let (fraction, used) = take_number(line.get(after + 1..)?, MAX_TIME_DIGITS)?;
            (fraction, after + 1 + used)
        }
        _ => (0, after),
    };
    let separator = *line.get(after)?;
    if !matches!(separator, b':' | b' ' | b'=') {
        return None;
    }
    let ticks = base.checked_mul(100)?.checked_add(fraction)?;
    Some((ticks, after + 1))
}

/// The byte index after the `:` at `at` (the separator between two time fields).
fn colon_at(line: &[u8], at: usize) -> Option<usize> {
    (line.get(at) == Some(&b':')).then_some(at + 1)
}

/// Reads a VPlayer file.
///
/// Lines that do not start with a VPlayer time are skipped with no warning, as the reference skips them.
///
/// # Errors
///
/// [`Malformed`] for a line above the limit, a file above the memory limit or more cues than the limit.
pub fn parse_vplayer(data: &[u8]) -> Result<Subtitles, Malformed> {
    let mut out = Subtitles::default();
    let mut lossy = false;
    let mut events: Vec<Timed> = Vec::new();
    for line in Lines::new(data)? {
        let line = line?;
        let Some((ticks, text_at)) = timing(line.bytes) else {
            continue;
        };
        let Some(start) = ticks.checked_mul(MS_PER_TICK) else {
            out.warn(line.number, "time beyond the limit; dropped");
            continue;
        };
        if events.len() >= MAX_SUBTITLE_CUES {
            return Err(Malformed::new(line.offset, "more cues than the limit"));
        }
        let raw = line.bytes.get(text_at..).unwrap_or_default();
        let raw = raw
            .iter()
            .position(|&b| b != b' ')
            .and_then(|at| raw.get(at..))
            .unwrap_or_default();
        events.push(Timed {
            line: line.number,
            offset: line.offset,
            start,
            end: None,
            text: text_of(raw, &mut lossy),
            keeps_empty_text: false,
        });
    }
    finish_timed(events, &mut out)?;
    if lossy {
        out.warn(0, "invalid UTF-8 replaced");
    }
    Ok(out)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cues(text: &str) -> Subtitles {
        parse_vplayer(text.as_bytes()).expect("a readable VPlayer file")
    }

    #[test]
    fn vplayer_reads_the_three_separators_and_the_fraction() {
        let sub = cues("00:00:01:first\n00:00:03 second\n00:00:05=third\n00:00:07.50 fourth\n00:00:09:end\n");
        let spans: Vec<(u64, u64, &str)> = sub
            .cues
            .iter()
            .map(|c| (c.start_ms, c.end_ms, c.text.as_str()))
            .collect();
        assert_eq!(
            spans,
            vec![
                (1000, 3000, "first"),
                (3000, 5000, "second"),
                (5000, 7500, "third"),
                (7500, 9000, "fourth"),
            ]
        );
    }

    #[test]
    fn vplayer_the_fraction_digits_are_added_as_they_are() {
        // `00:00:01.5` is 100 + 5 hundredths (`v`: the reference adds the raw digits)
        let sub = cues("00:00:01.5:a\n00:00:02:b\n");
        assert_eq!(sub.cues[0].start_ms, 1050);
    }

    #[test]
    fn vplayer_a_line_without_a_separator_is_skipped() {
        let sub = cues("00:00:01.5x text\n00:00:02\nnot a line\n00:00:03:ok\n00:00:04:end\n");
        assert_eq!(sub.cues.len(), 1);
        assert_eq!(sub.cues[0].text, "ok");
    }

    #[test]
    fn vplayer_leading_spaces_of_the_text_are_dropped() {
        let sub = cues("00:00:01:   spaced\n00:00:02:\ttab\n00:00:03:x\n");
        assert_eq!(sub.cues[0].text, "spaced");
        assert_eq!(sub.cues[1].text, "\ttab");
    }

    #[test]
    fn vplayer_last_cue_has_no_end_and_is_dropped() {
        let sub = cues("00:00:01:only\n");
        assert!(sub.cues.is_empty());
        assert_eq!(sub.warnings.len(), 1);
    }

    #[test]
    fn vplayer_truncated_inputs_and_huge_times_do_not_panic() {
        let full = "00:00:01.5:first\n";
        for n in 0..full.len() {
            let _ = parse_vplayer(&full.as_bytes()[..n]);
        }
        let _ = parse_vplayer(b"999999999:99:99.99999999:x\n00:00:01:y\n");
    }

    use proptest::prelude::*;

    proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in prop::collection::vec(any::<u8>(), 0..4096)) {
            let _ = parse_vplayer(&data);
        }

        #[test]
        fn time_soup_never_panics(text in "[0-9:. =a-z\\n]{0,300}") {
            let _ = parse_vplayer(text.as_bytes());
        }
    }
}
