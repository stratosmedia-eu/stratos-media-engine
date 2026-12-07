<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden HLS remux outputs (MPEG-TS segments)

Reference HLS remux (R1.3 §6 skeleton, jellyfin-ffmpeg 8.1.3 `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`)
with MPEG-TS segments, `-hls_time 6`, copied video and audio.

- Inputs: `h264_aac_mkv`, `hevc_aac_mp4`, `h264_aac_ts` from `corpus/media/synthetic/` (one per container family).
- Command (run in a git-ignored work folder): `ffmpeg -nostdin -y -v warning -i <file> -map_metadata -1 -map_chapters -1
  -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled
  -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type mpegts
  -hls_segment_filename seg%d.ts -start_number 0 -hls_playlist_type vod -hls_list_size 0 index.m3u8`.
  No `-hls_segment_options` (R1.3 §6: it is for fMP4 only). No H.264 annex-B bsf is passed: the muxer inserts it
  (not checked here).
- `<item-id>/index.m3u8` (no `EXT-X-MAP` for TS) and `<item-id>/packets.json` (init empty; segments and packets as in the
  fMP4 sets, with the TS segments concatenated).
- The 3-second synthetic files give one segment each.
