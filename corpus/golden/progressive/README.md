<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden progressive remux

Reference progressive stream (Jellyfin's non-HLS stream family, MENG-R1-R1.3 §13: video and audio copy, MP4 output with
fragment flags) of three synthetic files: `h264_aac_mp4`, `hevc_aac_mkv`, `av1_aac_mp4`.

Command (reference `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`, run in a git-ignored work folder):
`ffmpeg -nostdin -y -v warning -i <file> -map_metadata -1 -map_chapters -1 -threads 1 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled -start_at_zero -f mp4 -movflags frag_keyframe+empty_moov+delay_moov -y <id>.mp4`

Per folder `<item-id>/`:
- `probe.json`: `ffprobe -v error -print_format json -show_format -show_streams` of the output (the container and the streams as
  the player sees them). The output `format_name` is `mov,mp4,m4a,3gp,3g2,mj2` for all three.
- `packets.json`: `ffprobe -show_packets` with `packet=stream_index,pts,dts,duration,size,flags` of the output file. The
  packet count is 217 for each file (75 video frames and the audio packets).

The HEVC input is Matroska and the AV1 and H.264 inputs are MP4; the output is MP4 in all three cases. The 3-second files give
short outputs; the files are not committed (the outputs are in the work folder only).
