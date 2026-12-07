<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Westwood AUD fixtures `h283_*`

Made by `gen.sh <reference dir> <out dir>` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1), `-f wsaud`,
`-c:a adpcm_ima_ws` (the muxer's codec), mono and stereo at 8 to 48 kHz and a 1.5 s file. Goldens:
`corpus/golden/fixtures-ffprobe/h283_<name>.aud.json`.
