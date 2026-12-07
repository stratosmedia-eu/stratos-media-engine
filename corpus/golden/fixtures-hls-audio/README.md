<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Audio-only HLS copy goldens

The reference's (jellyfin-ffmpeg 8.1.3-1) own output files for Jellyfin's audio-only HLS line
(`DynamicHlsController`, an audio request: `-vn -acodec copy`, no `-map`), run in an empty folder with `-hls_time 2`
(the fixtures are 4.5 to 5 s long; Jellyfin writes 6):

    ffmpeg -nostdin [-ss <ss>] -i <fixture> -map_metadata -1 -map_chapters -1 -threads 0 -vn -acodec copy \
      [-strict -2] -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
      -hls_time 2 -hls_segment_type fmp4 -hls_fmp4_init_filename a1b2-1.mp4 -start_number <n> \
      [-hls_base_url hls/a1b2/] -hls_segment_filename 'a1b2%d.mp4' -hls_playlist_type <event|vod> \
      -hls_list_size 0 -y a1b2.m3u8

`aac44_*`: 44.1 kHz stereo AAC whose last segment is one frame shorter than 1024 samples (`_cover`: with cover art,
an attached JPEG picture; `_edit_end`: the edit list ends inside the last frame). `*_event`: the main playlist (`event`, `-start_number 0`, `-hls_base_url`); `*_vod`: the same as `vod` without the base
URL; `*_ss<t>`: a segment request (`vod`, `-ss 00:00:0<t>`, `-start_number 1`). `-strict -2` for the Opus fixture, as
Jellyfin writes it. Fixtures `crates/sme-media/tests/fixtures/audio_only_*` (README there). Made and checked by comparing `sme` with the reference ffmpeg on the fixtures;
`crates/sme-cli/tests/hls_audio.rs` compares every file byte for byte, `a1b2-1.mp4` except its `udta` (FFmpeg's
encoder string, which `sme` does not write).
