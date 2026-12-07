<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Stratos direct-stream golden: two audio tracks, `-map 0:a:1`

The reference build's (jellyfin-ffmpeg 8.1.3-1) own output for the direct-stream command Stratos builds, with the
second audio track (`deu`) chosen. Input: `crates/sme-media/tests/fixtures/h264_two_audio_aac.mp4` (H.264 and two AAC
tracks, `eng` and `deu`, 0.2 s; made in its README).

Run in a folder that holds a copy of the fixture as `input.mp4`:

    ffmpeg -hide_banner -nostdin -v error -y -nostats -i input.mp4 -map 0:v:0 -map 0:a:1 -c:v copy -c:a copy -map_metadata -1 -map_chapters -1 -copyts -output_ts_offset 0 -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename '%d.m4s' -start_number 0 main.m3u8

Files: `main.m3u8` (the playlist), `init.mp4`, `0.m4s` (the one segment), and `packets.json` (`segments`, `init`, and the
packets of init + segment as `ffprobe -show_packets` reads them, the same shape as the other goldens in this folder).

Notes measured with this run:
- The output's audio track has language `und`: `-map_metadata -1` drops the `deu` tag (SERVED.md: `-map_metadata -1` writes
  `und`). The golden keeps that.
- The output has one audio track: `-map 0:a:1` selects the `deu` track; no `-map 0:a:0` track is written.
