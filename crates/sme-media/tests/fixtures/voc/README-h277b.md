<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Creative Voice fixtures `h277b_*`

Made by `gen.sh <reference dir> <out dir>` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1), `-f voc`:
`pcm_u8`, `pcm_s16le`, `pcm_alaw`, `pcm_mulaw`, mono and stereo, 8 to 22 kHz (11025 Hz is written at 10989 Hz by the rate byte), a
0.01 s and a 1.5 s file. `h277b_one_block` is the first block of `h277b_u8_8k` plus the terminator (hand-made by `gen.sh`). Goldens:
`corpus/golden/fixtures-ffprobe/h277b_<name>.voc.json`.
