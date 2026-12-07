<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Matroska ContentEncodings fixtures

Two files made from `crates/sme-media/tests/fixtures/h264_ac3.mkv` by `scripts/corpus/make_content_encoding_fixtures.py`:

- `h264_ac3_strip.mkv` (6235 bytes): the AC-3 track with header stripping (`ContentCompAlgo` 3). The longest common prefix of
  its frames, `0b77` (the AC-3 sync word), is removed from every frame and kept in `ContentCompSettings`.
- `h264_zlib.mkv` (6138 bytes): the H.264 track with zlib compression (`ContentCompAlgo` 0) of every frame.

Only those tracks change. SeekHead and Cues positions are rewritten to the new layout; every size is an 8-byte vint.
The script decodes both outputs back to frames and compares them with the source's frames (always on).

Goldens:

- `corpus/golden/fixtures-ffprobe/h264_ac3_strip.mkv.json` and `h264_zlib.mkv.json`: the reference's ffprobe output
  (jellyfin-ffmpeg 8.1.3-1, the probe arguments of `golden.py`).
- `jellyfin-h264_ac3_strip_mkv/`: Jellyfin's direct-stream command (the one of `README-h264-audio.md`) run by the reference
  on the stripped file. Its `packets.json` equals `jellyfin-h264_ac3_mkv/packets.json` (the original file): 9 packets, the
  same in every field. The stripped packets are the original's.

The zlib file has no HLS golden here: the reference's output for a zlib track is not needed by a task yet.
