<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Multi-segment HLS golden (K35, DAY 2026-10-24)

The source is generated, not committed (about 107 KB, over the 64 KiB rule for committed media). Make it with the reference
build (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`, 8.1.3-Jellyfin), in any empty folder:

```bash
ffmpeg -nostdin -y -v error -fflags +bitexact -flags:a +bitexact -flags:v +bitexact -f lavfi -i testsrc2=size=64x36:rate=10:duration=20 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=20 -c:v libx264 -preset veryfast -pix_fmt yuv420p -g 20 -keyint_min 20 -sc_threshold 0 -b:v 30k -c:a aac -ac 1 -b:a 32k -movflags +faststart synth20s.mp4
```

Keyframe every 2 s (`-g 20` at 10 fps). Then the direct-stream remux of golden.py's `HLS_COMMON`, `HLS_MAPPING`, `HLS_FMP4`
and `HLS_TAIL` (`-start_number 0`), in the same folder: `index.m3u8` (this folder) and `packets.json` (the packet list).

Result: 4 segments, lengths 6, 6, 6 and 2 s (`-hls_time 6`): the cut is at the first keyframe at or after each cumulative
target (6, 12, 18 s), as `segmenter.rs` does. The packet list has 358 packets.

The companion `synth20s_g50_h264_aac_mp4/` uses `-g 50 -keyint_min 50` (a keyframe every 5 s). Its `EXTINF` lengths are
10, 5 and 5 s: the first cut is at the keyframe at 10 s (the first at or after the 6 s target), the second at 15 s (the
first at or after 12 s); the third target (18 s) is reached only at the end of the 20 s file.
