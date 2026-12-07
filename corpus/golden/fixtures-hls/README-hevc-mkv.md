<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# HEVC Matroska direct-stream goldens (`hevc_aac_mkv_*`)

The reference's (jellyfin-ffmpeg 8.1.3-1) own output for the two direct-stream commands on
`crates/sme-media/tests/fixtures/hevc_aac.mkv` (HEVC and AAC in Matroska, 0.2 s, 10 fps; made in its fixture README), with
and without `-tag:v hvc1`. Run in an empty folder holding a copy of the fixture as `input.mkv`. Matroska input is not
served by `sme` yet (`docs/SERVED.md`): these goldens are the reference's files for the day it is.

| Folder | Command | Init sample entry |
|---|---|---|
| `hevc_aac_mkv_jellyfin` | Jellyfin's (`README-seek.md` shape, no `-ss`), `-start_number 0`, `index.m3u8`, `seg0.mp4` | `hev1` |
| `hevc_aac_mkv_jellyfin_hvc1` | the same with `-tag:v hvc1` after `-codec:v:0 copy` | `hvc1` |
| `hevc_aac_mkv_stratos` | Stratos's (`README-stratos.md` shape), `-hls_playlist_type event`, `main.m3u8`, `0.m4s` | `hev1` |
| `hevc_aac_mkv_stratos_hvc1` | the same with `-tag:v hvc1` after `-c:v copy` | `hvc1` |

Jellyfin's: `ffmpeg -hide_banner -nostdin -v error -y -i input.mkv -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy [-tag:v hvc1] -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename seg%d.mp4 -hls_segment_options movflags=+frag_discont+skip_sidx -start_number 0 -hls_playlist_type vod -hls_list_size 0 index.m3u8`

Stratos's: `ffmpeg -hide_banner -nostdin -v error -y -nostats -i input.mkv -map 0:v:0 -map 0:a:0 -c:v copy -c:a copy [-tag:v hvc1] -map_metadata -1 -map_chapters -1 -copyts -output_ts_offset 0 -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename %d.m4s -start_number 0 main.m3u8`

Each folder holds the playlist, `init.mp4`, the one segment and `packets.json` (init + segment, as `ffprobe -show_packets`
reads them). Measured: with and without `-tag:v hvc1`, `packets.json` and the segment are byte-identical; only `init.mp4` differs, in its sample entry (`hev1` to `hvc1`).
