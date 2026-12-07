<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden trickplay frame hashes

Trickplay sampling of two synthetic files (MENG-R1-R1.3.md §16.2: one frame per interval with `fps=1/INTERVAL` and a scaled
width), hashed with `framemd5` as the card asks. Inputs: `h264_aac_stereo.mp4` and `hevc_aac_stereo.mkv`.

Command (reference `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`), INTERVAL 1 s, width 320:
`ffmpeg -nostdin -v error -i <in> -map 0:v:0 -an -vf "fps=1/1,scale=320:-2" -f framemd5 <out>.txt`

- The two `.txt` files: one line per sampled frame (three frames for each 3-second input).
- Jellyfin writes MJPEG images (`-c:v mjpeg`, `-f image2`, `-fps_mode passthrough`) and the file hashes of those images
  are not the same as these `framemd5` values. This file tests the sampling and the scaling, not the JPEG encoder.
- The interval and the width are examples; Jellyfin's values come from its trickplay options.
