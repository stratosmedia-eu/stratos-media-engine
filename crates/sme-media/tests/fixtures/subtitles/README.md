<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Tiny subtitle fixtures

Hand-written text subtitles for the Rust core's subtitle reader tests. Each file is small (under 1 KiB) and was written by
hand, not generated.

| File | Format | Cues | What it tests |
|---|---|---|---|
| `bom_crlf.srt` | SRT | 7 | UTF-8 byte order mark, CRLF line ends (**not kept in git**, see below), an overlap (cues 2 and 3), a cue inside another (4), a gap (5), an inline `<i>` and `<b>` pair, `{\an8}` text, a comma decimal separator |
| `styled.ass` | ASS | 6 | two styles, `{\i1}` `{\b1}` overrides, `\N` line break, an overlap, a `{\pos(…)}` override, a cue on layer 1 |
| `overlap.vtt` | WebVTT | 6 | the `WEBVTT` header and a `NOTE` block (not a cue), cue settings (`align`, `line`, `position`), `<b>` `<i>` and class spans, an overlap, a two-line cue |

The expected cues are in `corpus/golden/fixtures-cues/<file>.cues.json` (the format: `start_ms`, `end_ms`, `text`, and
`style` for ASS; the text keeps its tags as written). The file is JSON, so it sits in the golden folder, which the header check
exempts.

The start and end times in the expected cues were checked against the reference build: its subtitle conversion to WebVTT gives
the same cue times for all three files (for example `styled.ass` gives 00:00.800 --> 00:02.000 for the second cue).

**CRLF is not kept in git.** The repository's `.gitattributes` sets `* text=auto eol=lf`, so the CRLF line ends of
`bom_crlf.srt` are stored as LF. The byte order mark is kept. A test that needs CRLF must convert the file itself before
reading it (or this file can be marked binary in `.gitattributes`; that file is not changed here).

## ASS to WebVTT references
`styled.ass.vtt` and `rules.ass.vtt` are the output of the reference build for `styled.ass` and `rules.ass` (hand-written, 11
dialogue lines covering `\N`, `\h`, underline, strikethrough, colours, sizes, unclosed and interleaved `{\i1}`/`{\b1}`, style
flags, `{comment}`, drawing mode, karaoke): `ffmpeg -nostdin -y -v error -i <file>.ass -c:s webvtt <file>.ass.vtt`
(`tools/reference/jellyfin-ffmpeg-8.1.3-1`). The reference output is kept as it is, including its quirks: `\h` stays, and `&` and `<` are not escaped (the writer does the same). The `Dialogue` line of `styled.ass` with the `{\pos(10,20)}` override had it in the `Effect` field, which made the reference read `20)},Positioned`; a later change moved the override into the text field (`...,0,0,0,,{\pos(10,20)}Positioned`), so the file now says what `styled.ass.cues.json` expects.
