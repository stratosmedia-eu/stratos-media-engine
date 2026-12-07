<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# AST fixtures `h282_*`

Made by `gen.sh <reference dir> <out dir>` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1), `-f ast`,
`-c:a pcm_s16be_planar`, mono, stereo, quad, 5.1, 8 to 48 kHz. Goldens: `corpus/golden/fixtures-ffprobe/h282_<name>.ast.json`.
