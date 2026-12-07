<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Sun AU fixtures

Made by `gen.sh <reference dir> <out dir>` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1), `-f au`:
a 440 Hz sine of 0.1 s to 0.3 s, with the encoding named in each file's name (`s16` = `pcm_s16be`, `s24`, `s32`, `f32`, `f64`,
`s8`, `mulaw`, `alaw`), `_51` and `_quad` the 6 and 4 channel layouts, `tagged` an annotation with title, artist, album, track and
genre. Goldens: `corpus/golden/fixtures-ffprobe/<name>.au.json` = `ffprobe -v quiet -print_format json -show_format -show_streams`.
