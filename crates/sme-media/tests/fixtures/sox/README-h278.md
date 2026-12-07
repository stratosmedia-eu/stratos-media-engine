<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# SoX native fixtures `h278_*`

Made by `gen.sh <reference dir> <out dir>` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1), `-f sox`,
`pcm_s32le` and `pcm_s32be` (the muxer's only codecs), a 440 Hz sine of 0.01 s to 0.2 s, the `comment` metadata on
`h278_s32le_comment`. Goldens: `corpus/golden/fixtures-ffprobe/h278_<name>.sox.json` = `ffprobe -v quiet -print_format json
-show_format -show_streams -show_chapters`.
