<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Reference HLS output for MP3 and FLAC audio copy

One folder per case: `index.m3u8`, `init.mp4` and the segments the reference (jellyfin-ffmpeg 8.1.3-1) writes for Jellyfin's
direct-stream line (`-map 0:v:0 -map 0:a:0 -c copy`, fMP4, 6 s segments) from `crates/sme-media/tests/fixtures/audio_copy/`.
`_ss<N>` folders ran with `-ss N` before `-i`. Made by a script; `init.mp4` carries the encoder tag in `udta` that `sme` does not write.
