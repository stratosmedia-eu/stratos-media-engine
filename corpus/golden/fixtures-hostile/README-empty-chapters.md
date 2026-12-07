<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Many empty Chapters before the first cluster

`crates/sme-media/tests/fixtures/mkv_empty_chapters.mkv` (3305 bytes) is `h264_only_n4.mkv` with 80 empty `Chapters`
elements (ID `1043A770`, size 0) between `Tracks` and the first `Cluster`. Made by `scripts/corpus/make_chapters_hostile.py`
(SeekHead and Cues rewritten to the new layout; the decoded frames equal the source's).

80 is above `MAX_TAGS_ELEMENTS` (64, `crates/sme-media/src/matroska/probe.rs`): a reader that keeps every such header must be
capped.

Reference (jellyfin-ffmpeg 8.1.3-1), `ffprobe -v warning -show_chapters`: `"chapters": []`, one H.264 stream, 4 packets, the
same as for `h264_only_n4.mkv`. The reference prints `Duplicate element` once per extra `Chapters` on stderr; the golden
`corpus/golden/fixtures-ffprobe/mkv_empty_chapters.mkv.json` holds the stdout only.
