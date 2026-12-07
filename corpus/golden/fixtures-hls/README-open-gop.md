<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Open-GOP seek goldens (`h264_aac_open_gop_mp4_ss*`)

The reference's (jellyfin-ffmpeg 8.1.3-1) own output for Jellyfin's direct-stream command with an input `-ss`, on
`crates/sme-media/tests/fixtures/h264_aac_open_gop.mp4` (3 s, 10 fps, keyframes at 0 s, 1 s and 2 s, B-frames,
`-x264-params open_gop=1`). Run in an empty folder with the command of `README-seek.md`, `-start_number 1`:

    ffmpeg -hide_banner -nostdin -v error -y -ss <ss> -i <fixture> -map_metadata -1 -map_chapters -1 -threads 1 \
      -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled \
      -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 \
      -hls_fmp4_init_filename init.mp4 -hls_segment_filename 'seg%d.mp4' \
      -hls_segment_options movflags=+frag_discont+skip_sidx -start_number 1 -hls_playlist_type vod -hls_list_size 0 index.m3u8

Each folder holds `index.m3u8`, `init.mp4`, `seg1.mp4` and `packets.json` (the packets of init + segment as
`ffprobe -show_packets` reads them, as in the other goldens).

| Folder | `-ss` | Shows |
|---|---|---|
| `h264_aac_open_gop_mp4_ss0.1` | `0.1` | inside the first GOP: the keyframe at pts 0 (dts −1024) starts the output, one segment of 3.0 s |
| `h264_aac_open_gop_mp4_ss1` | `1` | on a keyframe (pts 1.0 s): the output starts there, and the leading B-frame at pts 0.9 s (decoded after the keyframe, before `-ss`) is kept, as `-copyts` keeps packets before `-ss`. Its reference frames lie in the previous GOP and are not in the output |
| `h264_aac_open_gop_mp4_ss1.5` | `1.5` | mid-GOP: the same output as `ss1`, because the last keyframe not after `-ss` is at 1.0 s |
| `h264_aac_open_gop_mp4_ss9` | `9` | past the end: starts at the last keyframe (pts 2.0 s), one segment of 1.0 s |

Measured: the packet list of `ss1` starts `(pts 10240, dts 8192, K)` then `(pts 9216, dts 9216)`, a leading B-frame
coded after the keyframe whose pts is before `-ss`. This is the open-GOP case that `docs/SERVED.md` and the
`stratos …` rows do not cover yet (see the review note of D17, S27: the seek's sync-sample search in `mp4_source.rs`).

## Sweep manifest for T54-05

`open-gop-sweep.json`: the reference's output for Jellyfin's command (the one above, `-start_number 1`) at every `-ss` from
0.00 to 3.00 s in 0.05 s steps (61 values) on `h264_aac_open_gop.mp4`, as the SHA-256 of `index.m3u8`, `init.mp4`, `seg1.mp4`
and `packets.json` per value (`packets.json` as the goldens above: init + segment, `ffprobe -show_packets`).
Made by a spike script with the reference build (about 35 s). Checked: the regenerated outputs of `ss0.1`, `ss1`,
`ss1.5` and `ss9` are byte-identical to the four folders above, so the command reproduces the goldens.
A seek result from `sme` is compared by hash with the manifest (each value's four files), with no output file committed.
