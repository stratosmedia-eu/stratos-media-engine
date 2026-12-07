<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Multi-segment playlists of the reference build
Three playlists the reference build (`tools/reference/jellyfin-ffmpeg-8.1.3-1`) writes for the 3 s synthetic file
`corpus/media/synthetic/h264_aac_stereo.mp4` cut into 1 s segments, with the command of `../README.md` and
`-hls_time 1`; they differ in `-hls_playlist_type` and `-start_number`:

| File | `-hls_playlist_type` | `-start_number` |
|---|---|---|
| `vod_3x1s.m3u8` | `vod` | 0 |
| `event_3x1s.m3u8` | `event` (the run had finished, so the playlist ends with `#EXT-X-ENDLIST`) | 0 |
| `vod_3x1s_start2.m3u8` | `vod` | 2 (a seek restart: `#EXT-X-MEDIA-SEQUENCE:2`, segments from `seg2.mp4`) |

The playlists are text only; the segment files are not stored.
