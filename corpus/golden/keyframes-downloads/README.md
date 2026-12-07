<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden keyframe probe of the downloaded samples

Keyframe probe (MENG-R1-R1.3.md §5.2, the ffprobe pass that Jellyfin runs only as an opt-in task) on the ten downloaded
samples of `corpus/media/downloads/`, with the reference build (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe`).

Command per file: `ffprobe -fflags +genpts -v error -skip_frame nokey -show_entries format=duration -show_entries stream=duration -show_entries packet=pts_time,flags -select_streams v -of csv <file>`

Each `<item-id>.json` holds: `format_duration`, `stream_duration`, `video_packets` (count of packet lines) and
`keyframe_pts_time` (the `pts_time` of the packets whose flags start with `K_`).

Results: the MKV test file, the VC-1 M2TS and the DVB and VobSub inputs have video packets; the AC-3, DTS-HD, AC-4 (MP4), Vorbis
(OGG), PGS and ASS samples have no video stream, so their lists are empty.
