<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# MPEG-TS muxer fixtures (TS-05)

Reference MPEG-TS files written by jellyfin-ffmpeg 8.1.3-2 (`-bitexact`, default muxer options) from `lavfi`
sources. The `ts_mux` unit tests
demux each file with `ts_demux`, write its PES packets again with `TsWriter` and compare every byte.

| File | Streams | Muxer options |
|------|---------|---------------|
| `h264_ac3.ts` | H.264 64×48 25 fps with AUDs, AC-3 96 kb/s (`eng`) | CLI default `max_delay` 0.7 s |
| `hevc_aac_eac3.ts` | HEVC 64×48 24 fps with AUDs, AAC 64 kb/s, E-AC-3 96 kb/s (`und`) | `-max_delay 5000000` |
| `aac.ts` | AAC 64 kb/s 48 kHz | CLI default |
