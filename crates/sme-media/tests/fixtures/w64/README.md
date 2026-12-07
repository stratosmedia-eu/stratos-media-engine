<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Sony Wave64 fixtures

Made by `gen.sh <reference dir> <out dir>` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1), `-f w64`:
a 440 Hz sine of 0.01 s to 0.2 s with the codec in the file name (`s16` = `pcm_s16le`, `s24`, `s32`, `u8` = `pcm_u8`), the
channel layouts `mono`, `stereo`, `3.0`, `5.1`, `quad` and odd lengths (`s16_odd`, `s16_3ch`, `s32_mono`) that leave a partial
last block. The muxer writes an extensible `fmt ` chunk for these, as the reference does. Goldens:
`corpus/golden/fixtures-ffprobe/<name>.w64.json` = `ffprobe -v quiet -print_format json -show_format -show_streams -show_chapters`.
