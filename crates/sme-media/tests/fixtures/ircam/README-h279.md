<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# IRCAM fixtures `h279_*`

Made by `gen.sh <reference dir> <out dir>` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1), `-f ircam`
(little-endian codecs, A-law, µ-law, s8; the muxer refuses big-endian codecs). The `be_*` files are hand-made copies of the
little-endian ones with every header word and sample byte-swapped (python3 -I, in `gen.sh`). Goldens:
`corpus/golden/fixtures-ffprobe/h279_<name>.sf.json` = `ffprobe -v quiet -print_format json -show_format -show_streams -show_chapters`.
