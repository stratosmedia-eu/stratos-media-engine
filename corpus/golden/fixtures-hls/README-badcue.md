<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Matroska with a wrong `CueClusterPosition`

`crates/sme-media/tests/fixtures/h264_aac_gop_badcue.mkv` (43524 bytes) is a copy of `h264_aac_gop.mkv` (the earlier file, with
Cues) in which the first `CueClusterPosition` is 614 instead of 617: a cue points three bytes into the cluster, not at its
start. The value keeps its size, so nothing else moves. Made by a spike script.

Golden: `jellyfin-h264_aac_gop_mkv_badcue_ss4/` (index.m3u8, init.mp4, seg1.mp4, seg2.mp4, packets.json). Jellyfin's command
at `-ss 4` (the same as `jellyfin-h264_aac_gop_mkv_ss4`, see `README-mkv-seek.md`), run by the reference with
a spike script.

Measured: the reference's playlist, init, segments and `packets.json` are byte-identical to `jellyfin-h264_aac_gop_mkv_ss4`.
So for this seek the reference does not use the wrong cue offset in its output. Whether it uses cues at all for other seeks
is for the follow-up card to measure.

WebM with H.264 and AAC (case a): the reference muxer refuses to write it (`-f webm` with libx264 and AAC): "Only VP8 or
VP9 or AV1 video and Vorbis or Opus audio and WebVTT subtitles are supported for WebM". No fixture is made.
