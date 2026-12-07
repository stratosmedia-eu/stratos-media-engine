<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Stratos direct-stream goldens (`stratos-*`)

The reference's (jellyfin-ffmpeg 8.1.3-1) own output files for the direct-stream HLS command Stratos builds
(`Stratos.MediaEngine/Hls/HlsCommandFactory.cs`): no `-avoid_negative_ts`, no `-hls_segment_options`, an event playlist,
`.m4s` segments, `-output_ts_offset`. Run in the folder itself (the file input is a fixture of
`crates/sme-media/tests/fixtures/`; Stratos's loopback `http://` input gives the same bytes):

    ffmpeg -hide_banner -nostdin -v error -y [-ss <ss>] -i <fixture> -map 0:v:0 -map 0:a:0 -c:v copy -c:a copy \
      -map_metadata -1 -map_chapters -1 -copyts -output_ts_offset <ofs> -max_muxing_queue_size 2048 -f hls \
      -hls_time <t> -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 \
      -hls_fmp4_init_filename init.mp4 -hls_segment_filename '%d.m4s' -start_number <n> main.m3u8

| Folder | Fixture | `-ss` | `-hls_time` | `-start_number` | `-output_ts_offset` | Shows |
|---|---|---|---|---|---|---|
| `stratos-h264_aac_mp4` | `h264_aac.mp4` | | 6 | 0 | 0 | the basic case |
| `stratos-mp4_bframes_mp4_ofs12.5` | `mp4_bframes.mp4` | | 6 | 0 | 12.5 | a positive offset: the empty edit and the `sidx` times carry it |
| `stratos-mp4_editlist_mp4` | `mp4_editlist.mp4` | | 6 | 0 | 0 | an input edit list |
| `stratos-h264_aac_gop_mp4_ofs-1_hls4` | `h264_aac_gop.mp4` | | 4 | 0 | -1 | three segments; a negative offset on a stream that starts at `dts < 0` |
| `stratos-h264_aac_gop_mp4_ss4_n2` | `h264_aac_gop.mp4` | 4 | 6 | 2 | 0 | seek and `-start_number` |

What differs from Jellyfin's command (`README-seek.md`), all measured here: the muxer's default `-avoid_negative_ts`
(`make_non_negative`) moves the earliest first timestamp of the mapped streams to zero for every stream; without
`movflags=+frag_discont+skip_sidx` each track starts at its first `dts` (so `tfdt` counts from 0), the init segment's
`elst` is an empty edit of the first presentation time plus an edit from the composition delay, every fragment
continues where the previous one of its track ended, and every segment starts with one `sidx` per track.

`live-*`: Stratos's running line (mail 2026-10-24 14:25), made with the reference (jellyfin-ffmpeg 8.1.3-1) in the folder itself:

    ffmpeg -hide_banner -nostdin -v error -y -i <fixture> -map 0:0 -map 0:<i> -map_metadata -1 -map_chapters -1 -sn -c:v copy -c:a copy -copyts [-output_ts_offset <s>] -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename segment-%d.m4s -start_number 0 ffmpeg.m3u8

`live-h264_aac_mp4_ofs12.5` (`h264_aac.mp4`, `-map 0:1`, offset 12.5), `live-h264_two_audio_aac_mp4_a2` (`-map 0:2`, the second audio track), `live-h264_aac_bf_44k_mkv` (`h264_aac_bf_44k.mkv`, 3 s of 44.1 kHz AAC and B-frames), `live-mkv_multi_mkv_a2` (`mkv_multi.mkv`, `-map 0:2`, the second audio track).

`hevc-*`: HEVC in MP4 with `-tag:v hvc1`, the reference's files for Jellyfin's command (`jellyfin`: the README command with `-tag:v hvc1` after `-codec:v:0 copy`) and Stratos's (`stratos`: its command with `-tag:v hvc1` after `-c:v copy`, `-progress pipe:1 -nostats`, `%d.m4s`, `main.m3u8`). Inputs: `hevc_aac_probe.mp4` (`hvc1` entry) and `hevc_hev1.mp4` (an `hev1` entry, made like the probe fixture with `-tag:v hev1` and no `colorprim`/`range` params; the tag turns it into `hvc1` and sets the parameter-set array completeness bits).


`audio-*`: AC-3, E-AC-3 and Opus audio copy from MP4 (`h264_ac3.mp4`, `h264_eac3.mp4`, `h264_opus.mp4`) with Jellyfin's command (`jellyfin`) and Stratos's (`stratos`, no tag). The reference gives every AC-3/E-AC-3 packet the length of its sync frame (the demuxer's parser), adds the `dby1` brand to `ftyp`, and takes the `btrt` bit rate from `dac3`/`dec3`.
