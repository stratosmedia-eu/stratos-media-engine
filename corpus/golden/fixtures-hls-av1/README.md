<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Reference HLS output for AV1 copy

One folder per case: `index.m3u8`, `init.mp4` and the segments the reference (jellyfin-ffmpeg 8.1.3-1) writes for Jellyfin's
direct-stream line (`-map 0:v:0 -map 0:a:0 -c copy`, fMP4, 6 s segments) from `crates/sme-media/tests/fixtures/av1_copy/`.
`_ss1` folders ran with `-ss 1` before `-i`. Made by a script (fifth argument); `init.mp4` carries the encoder tag
in `udta` that `sme` does not write.
