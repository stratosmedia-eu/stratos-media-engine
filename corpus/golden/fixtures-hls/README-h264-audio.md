<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Direct-stream goldens for H.264 + AC-3, E-AC-3 and Opus, in MP4 and Matroska

The reference's (jellyfin-ffmpeg 8.1.3-1) own output for the two direct-stream commands on six small fixtures in
`crates/sme-media/tests/fixtures/` (H.264 video, one audio track, 48 kHz, two channels, 0.2 s): `h264_ac3.mp4`,
`h264_eac3.mp4`, `h264_opus.mp4`, `h264_ac3.mkv`, `h264_eac3.mkv`, `h264_opus.mkv`. Made by the reference (the commands are in
their fixture README section). a spike script wrote the goldens; the files are the reference's output, not `sme`'s.

Folders: `jellyfin-<name>` and `stratos-<name>`, each with the playlist (`index.m3u8` for Jellyfin's, `main.m3u8` for
Stratos's), `init.mp4`, the segments, and `packets.json` (init + segments as `ffprobe -show_packets` reads them).

Jellyfin's command (run in a folder with the fixture as `input.<ext>`):

    ffmpeg -hide_banner -nostdin -v error -y -i input.<ext> -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename seg%d.mp4 -hls_segment_options movflags=+frag_discont+skip_sidx -start_number 0 -hls_playlist_type vod -hls_list_size 0 index.m3u8

Stratos's command:

    ffmpeg -hide_banner -nostdin -v error -y -nostats -i input.<ext> -map 0:v:0 -map 0:a:0 -c:v copy -c:a copy -map_metadata -1 -map_chapters -1 -copyts -output_ts_offset 0 -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename %d.m4s -start_number 0 main.m3u8

Each input is one segment (0.2 s). These are the goldens for the audio codecs T44 adds; `sme` serves none of them yet.
