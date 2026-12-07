<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden audio-only HLS remux

Reference audio HLS remux (Jellyfin's audio-only family, MENG-R1-R1.3 §6 "audio-only", `-vn`, copy) of the four synthetic
audio files: `aac_51_m4a`, `opus_stereo_mka`, `flac_stereo_flac`, `ac3_51_mka` (`corpus/media/synthetic/`).

Command (run in a git-ignored work folder, reference `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`):
`ffmpeg -nostdin -y -v warning -i <file> -map_metadata -1 -map_chapters -1 -threads 1 -vn -map 0:a:0 -acodec copy -copyts -avoid_negative_ts disabled -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename seg%d.mp4 -start_number 0 -hls_playlist_type vod -hls_list_size 0 index.m3u8`

- `<item-id>/index.m3u8` and `<item-id>/packets.json` (packet fields `stream_index,pts,dts,duration,size,flags`; init and
  segments concatenated in playlist order, as in `corpus/golden/hls/`).
- The `packets.json` `packets` counts: AAC 142, Opus 151, FLAC 32, AC-3 94. Each file gives one segment (3 s).
- `-vn` and `-map 0:a:0` differ from the video family in one flag only; the audio-only job in Jellyfin is shaped
  differently (R1.3 §6, the audio-only section), so this is the remux form, not a byte copy of Jellyfin's command.
