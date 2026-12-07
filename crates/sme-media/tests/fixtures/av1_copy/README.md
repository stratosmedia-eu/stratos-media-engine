<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# AV1 copy fixtures

Eight small AV1 files for the direct-stream (copy) path, made by `gen.py` with the reference build
`tools/reference/jellyfin-ffmpeg-8.1.3-1` (`libsvtav1`, software only; no GPU encoder). Each file is at most 25 KB (the limit is 64 KiB).

| File | Container | Size | Bit depth | Audio | Channels |
|---|---|---|---|---|---|
| `av1_8bit_96_opus_webm.webm` | WebM | 96x64 | 8 | Opus 48 kHz | 1 |
| `av1_8bit_96_opus_mkv.mkv` | Matroska | 96x64 | 8 | Opus 48 kHz | 1 |
| `av1_10bit_96_opus_webm.webm` | WebM | 96x64 | 10 | Opus 48 kHz | 1 |
| `av1_10bit_96_opus_mkv.mkv` | Matroska | 96x64 | 10 | Opus 48 kHz | 1 |
| `av1_8bit_192_aac_mp4.mp4` | MP4 | 192x108 | 8 | AAC 48 kHz | 2 |
| `av1_10bit_192_aac_mp4.mp4` | MP4 | 192x108 | 10 | AAC 48 kHz | 2 |
| `av1_8bit_192_aac_mkv.mkv` | Matroska | 192x108 | 8 | AAC 48 kHz | 2 |
| `av1_10bit_192_opus_mkv.mkv` | Matroska | 192x108 | 10 | Opus 48 kHz | 1 |

Checked with the reference `ffprobe` (`-show_entries stream=codec_name,profile,level,pix_fmt`): every video stream is
`av1`, profile `Main`, `pix_fmt` `yuv420p` (8-bit) or `yuv420p10le` (10-bit), and the level field is `0` as ffprobe prints it (the cause was not checked). The 96x64 Opus files have one channel because the source `sine` filter is
mono; the 192x108 Opus file is mono for the same reason.

Each file is 2 to 3 seconds of `testsrc` video with a 440 Hz sine, GOP equal to the frame rate, `-crf 45 -preset 10`.

The reference's direct-stream line (the HLS copy from a script `line()`, without `-ss`) runs on each file in
`out/` (git-ignored, not committed). Reproduce:

```bash
python3 -I gen.py tools/reference/jellyfin-ffmpeg-8.1.3-1
```

The script is idempotent: an existing input is kept, and the reference outputs are recreated.
