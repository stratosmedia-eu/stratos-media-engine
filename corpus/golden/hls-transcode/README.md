<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden software HLS transcode

Reference software HLS transcode (Jellyfin's family, MENG-R1-R1.3 §7: libx264 video, AAC audio, forced keyframes, 3-second
segments) of two synthetic files: `h264_aac_mp4` (H.264 input) and `hevc_aac_mkv` (HEVC input).

Command (reference `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`, run in a git-ignored work folder; `<in>` is the input):
`ffmpeg -nostdin -y -v warning -i <in> -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 libx264 -preset veryfast -b:v 2000k -force_key_frames:0 "expr:gte(t,n_forced*3)" -sc_threshold:v:0 0 -codec:a:0 aac -ac 2 -ab 128000 -copyts -avoid_negative_ts disabled -f hls -max_delay 5000000 -hls_time 3 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename seg%d.mp4 -start_number 0 -hls_playlist_type vod -hls_list_size 0 index.m3u8`

- `<id>/index.m3u8`: the playlist as the reference wrote it.
- `<id>/packets.json`: `ffprobe -show_packets` (fields `stream_index,pts,dts,duration,size,flags`) of the init and segments
  concatenated in playlist order.
- The preset, bitrate and audio settings are an example of the family, not Jellyfin's per-client values; the output is
  the reference build's for these arguments.
