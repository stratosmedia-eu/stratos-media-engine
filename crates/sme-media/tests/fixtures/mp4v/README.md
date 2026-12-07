<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# MPEG-4 Part 2 and MJPEG in MP4/MOV
Made with the CPU-only reference build (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`) by a script
(`testsrc2`, 64x36 at 10 fps unless the name says otherwise, 0.4 s, no audio unless `_aac`). Goldens are the reference
`ffprobe -v quiet -print_format json -show_format -show_streams -show_chapters` run in this folder, in
`corpus/golden/fixtures-ffprobe/<file>.json`. The test is `crates/sme-cli/tests/probe_mp4v.rs`.

| File | Codec options | `sme` |
|---|---|---|
| `m4_basic.mp4` | `-c:v mpeg4 -bf 0` | served |
| `m4_bf2.mov` | `-c:v mpeg4 -bf 2` (Advanced Simple, `has_b_frames` 1; 1 s) | served |
| `m4_qpel.mp4` | `-c:v mpeg4 -flags +qpel` (`quarter_sample` true) | served |
| `m4_aspect43.mp4` | `-c:v mpeg4 -aspect 4:3` (the ratio is in the VOL, no `pasp`) | served |
| `m4_aac.mp4` | `-c:v mpeg4 -c:a aac` | served |
| `m4_odd.mp4` | `-c:v mpeg4`, 66x38 | served |
| `m4_sar.mov` | `-c:v mpeg4 -vf setsar=4/3` (a `pasp` box) | served |
| `mj_422.mp4` | `-c:v mjpeg -pix_fmt yuvj422p` | served |
| `mj_444.mov` | `-c:v mjpeg -pix_fmt yuvj444p` | served |
| `mj_aspect.mp4` | `-c:v mjpeg -aspect 4:3` | served |
| `mj_odd.mp4` | `-c:v mjpeg`, 66x38 | served |
| `mj_vtag_mjpa.mov` | `-c:v mjpeg -vtag mjpa` | served |
| `mpeg2_mp4.mp4` | `-c:v mpeg2video` (an `mp4v` entry whose object type is not MPEG-4 Visual) | falls back |
| `mj_yuv420p_unofficial.mp4` | `-c:v mjpeg -pix_fmt yuv420p -strict unofficial` (`CS=ITU601` comment: limited range) | falls back |
