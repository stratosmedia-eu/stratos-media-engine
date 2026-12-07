<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden subtitle cues as JSON

Cues of the two synthetic subtitle sources, read from the golden files of `corpus/golden/subtitles/` (the SRT and ASS
streams) and `corpus/golden/subtitles-vtt/` (the WebVTT conversion). Each `<id>.json` has `sources` with one entry
per format: `srt`, `ass` and `webvtt`; each cue has `start_ms`, `end_ms` and `text` (the text as written, tags included),
and ASS cues also have `style`.

- `h264_srt`: srt 2 cues, webvtt 2 cues. `h264_ass`: ass 2 cues, webvtt 2 cues (the ASS italic tag `{\i1}` is `<i>` in WebVTT).
- The parser is a small reader written for these files (the script is not committed); the counts match the number of
  cues in each source file.
