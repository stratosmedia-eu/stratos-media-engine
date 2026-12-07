<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Subtitle edge cases (K27)

Small hand-written subtitle files that cover the edge cases of the SRT and ASS readers. Each file is written by hand (the text
is ours), so no licence question arises. Golden output: the reference build's WebVTT for each file, in
`corpus/golden/fixtures-subtitles-edge/<file>.vtt`.

Command (the golden):

```bash
ffmpeg -nostdin -y -v error -i <file> -c:s webvtt -f webvtt <file>.vtt
```

| File | Edge case | Reference result (rc 0 for all eight) |
|---|---|---|
| `bom_utf8.srt` | UTF-8 byte order mark, non-ASCII text (`café`) | BOM dropped; text kept |
| `crlf.srt` | CRLF line endings, a two-line cue | lines kept; CRs gone |
| `no_final_newline.srt` | the last cue has no newline at the end of the file | cue read |
| `overlap.srt` | three cues, the second and third overlap the first | all three kept, in order |
| `tags.srt` | `<i>`, `<b>` and `<font color>` | `<i>` and `<b>` kept; `<font>` dropped, its text kept |
| `ass_override.ass` | `{\an8}` (position), `\N` (line break), `{\i1}`, `{\b1}` | `\N` becomes a line break; `{\i1}`/`{\b1}` become `<i>`/`<b>`; `{\an8}` is dropped (no position in the output) |
| `tags_more.srt` | upper-case `<I>`/`<B>`, `<u>`, `<s>`, `<font size>`, `<br>`, `{\an8}`, `&`, `&amp;`, `<3`, an unclosed `<i>`, `a < b > c` | `<i>`/`<b>`/`<u>` kept in lower case, `<s>` and `<font>` dropped, `<br>` a line break, `{\an8}` dropped, `&`, `&amp;` and `<3` unchanged, the unclosed `<i>` closed, and `< b >` read as a bold tag (closed at the end) |
| `hours_100.srt` | hours 100 (a timestamp past 99 hours) | accepted; printed as `100:00:00.000` |

**CRLF is not kept in git** (`.gitattributes`: `* text=auto eol=lf`). `crlf.srt` is stored with LF line ends; the golden
was made from the CRLF text. A test that needs CRLF converts the file first, as for `bom_crlf.srt`.

Checked: all seven files are accepted by the reference (rc 0, empty stderr with `-v error`). The goldens are the
reference's output, not SME's; the SME result for each row is decided in the card that reads them.
