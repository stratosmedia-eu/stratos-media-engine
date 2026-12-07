<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden packet lists of the tiny Matroska fixtures

What the reference demuxer reads from `crates/sme-media/tests/fixtures/{h264_aac.mkv,mkv_multi.mkv,vp9_opus.webm}`:
`ffprobe -v error -show_entries packet=stream_index,pts,dts,duration,size,pos,flags -of json <file>`
(`tools/reference/jellyfin-ffmpeg-8.1.3-1`, packets in the file's time base 1/1000, in file order; `dts` is absent for
video because Matroska stores no decode times; `pos` is the byte offset of the frame). The packet source of
`crates/sme-media/src/remux/mkv_source.rs` is tested against these. (The `corpus/golden/fixtures-hls/*mkv*` lists are the
packets of the fMP4 *output*, in the output time scale, and are not demuxer output.)
