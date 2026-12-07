<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Frame-rate Matroska goldens

Five tiny H.264 + AAC-LC Matroska fixtures, made with the reference build (`libx264 -preset veryfast -pix_fmt yuv420p -g 12`,
mono AAC 32k, `testsrc2=size=64x36`, 1 s, `+bitexact`), at these frame rates:

| Fixture (`crates/sme-media/tests/fixtures/`) | Rate | Bytes |
|---|---|---|
| `h264_aac_fps23976.mkv` | 24000/1001 (23.976) | 7219 |
| `h264_aac_fps2997.mkv` | 30000/1001 (29.97) | 8036 |
| `h264_aac_fps24.mkv` | 24 | 7221 |
| `h264_aac_fps30.mkv` | 30 | 8038 |
| `h264_aac_fps60.mkv` | 60 | 9837 |

Goldens, the reference's output for both direct-stream commands (a spike script): `jellyfin-h264_aac_fps<rate>_mkv/` and
`stratos-h264_aac_fps<rate>_mkv/` for each rate (ten folders): playlist, `init.mp4`, the segments, `packets.json`. The
commands are those of `README-h264-audio.md` and `README-hevc-mkv.md`.

Segment counts: one segment per fixture (1 s, 6 s segments). The packet counts are in each `packets.json`.
