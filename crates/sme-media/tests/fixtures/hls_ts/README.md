<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# HLS with MPEG-TS segments: reference outputs (TS-05)

Jellyfin's TS copy line (`DynamicHlsController`, read only) run by the reference build
(`tools/reference/jellyfin-ffmpeg-8.1.3-2/ffmpeg`) on the tiny fixtures in the folder above, made by
running the reference ffmpeg and `sme` on them (the `ref` folders copied here). Each folder holds the
segments and `index.m3u8`; `sme` must write the same bytes (`crates/sme-cli/tests/remux_mode.rs`).

Command (in the work folder; `<bsf>` is `-bsf:v h264_mp4toannexb`, or `-tag:v:0 hvc1 -bsf:v hevc_mp4toannexb` for HEVC,
nothing for `mp4_bframes_mp4`, which shows the muxer's own filter):

```text
ffmpeg -nostdin -v error [-ss <s>] -i <fixture> -map_metadata -1 -map_chapters -1 -threads 0 -map 0:v:0 -map 0:a:0
  -map -0:s -codec:v:0 copy <bsf> -start_at_zero -codec:a:0 copy -copyts -avoid_negative_ts disabled
  -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 1 -hls_segment_type mpegts -start_number <n>
  -hls_segment_filename seg%d.ts -hls_playlist_type vod -hls_list_size 0 -y index.m3u8
```

| Folder | Fixture | `-ss` | `-start_number` |
|--------|---------|-------|-----------------|
| `h264_ac3_mp4` | `h264_ac3.mp4` | | 0 |
| `h264_eac3_mkv` | `h264_eac3.mkv` | | 0 |
| `hevc_aac_mkv` | `hevc_aac.mkv` | | 0 |
| `hevc_hev1_mp4` | `hevc_hev1.mp4` | | 0 |
| `mov_qt_mov` | `mov_qt.mov` | | 0 |
| `mp4_bframes_mp4` | `mp4_bframes.mp4` (no `-bsf:v`) | | 0 |
| `ss_h264_ac3_seek_mp4` | `h264_ac3_seek.mp4` | 2 | 3 |
