<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Seek goldens (`*_ss*`)

The reference's (jellyfin-ffmpeg 8.1.3-1) own output files for the direct-stream command with an input `-ss` and a
`-start_number`, run in an empty folder:

    ffmpeg -hide_banner -nostdin -v error -y -ss <ss> -i <fixture> -map_metadata -1 -map_chapters -1 -threads 1 \
      -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled \
      -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 \
      -hls_fmp4_init_filename init.mp4 -hls_segment_filename 'seg%d.mp4' \
      -hls_segment_options movflags=+frag_discont+skip_sidx -start_number <n> -hls_playlist_type vod -hls_list_size 0 index.m3u8

| Folder | Fixture | `-ss` | `-start_number` | Shows |
|---|---|---|---|---|
| `h264_aac_gop_mp4_ss1.9` | `h264_aac_gop.mp4` (9 s, keyframes every 2 s, B-frames) | `1.9` | 1 | the sync sample at pts 2.0 (dts 1.8) is not used: its pts is after 1.9, so the output starts at 0 |
| `h264_aac_gop_mp4_ss4` | same | `4` | 0 | starts at the sync sample at pts 4.0; audio starts at the last frame at or before that sample's dts |
| `h264_aac_gop_mp4_ss00-00-05.000` | same | `00:00:05.000` | 2 | the clock form; starts at pts 4.0 |
| `mp4_bframes_mp4_ss0.1` | `mp4_bframes.mp4` | `0.1` | 1 | a seek inside the first group of pictures |
| `mov_qt_mov_ss0.1` | `mov_qt.mov` | `0.1` | 1 | a QuickTime input |
| `h264_ac3_seek_mp4_ss2.5` | `h264_ac3_seek.mp4` (3 s, 29.97 fps, keyframes every 60 frames, AC-3 with an edit list of 256 samples) | `2.5` | 0 | the audio's own offset: its edit starts inside the first frame, so `mov_seek_stream` moves the audio target back by the second frame's time and the audio starts one frame earlier |

The rule these show (measured on a 30 s file with a sync sample every 2 s and a sweep of `-ss` values, 0 to 31):
the video stream starts at the last sync sample whose **presentation** time is not after `-ss`; every other stream starts
at its last sample whose decode time is not after that sync sample's **decode** time less the stream's own
`min_corrected_pts` (0 for AAC's frame-aligned edit, the second frame's time for AC-3, E-AC-3 and Opus); packets before `-ss` are kept
(`-copyts`), so the output starts earlier than `-ss`.
