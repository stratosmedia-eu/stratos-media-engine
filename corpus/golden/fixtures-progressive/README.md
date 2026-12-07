<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Progressive fragmented MP4 goldens

The reference's (jellyfin-ffmpeg 8.1.3-1, `tools/reference/`) output of Jellyfin's progressive direct play
(`GetProgressiveVideoFullCommandLine`, video and audio copied, read only) for fixtures of `crates/sme-media/tests/fixtures/`,
**with the reference's `udta` box removed** from the `moov` (its encoder name, which `sme` does not write) and every
absolute offset after it moved back by its size (the `tfhd` base data offsets, the `tfra` moof offsets). That is the file
`sme` writes, byte for byte.

    ffmpeg -nostdin [-ss <ss>] -i <fixture> -map 0:0 -map 0:1 -map -0:s -codec:v:0 copy \
      [-copyts -avoid_negative_ts disabled -start_at_zero] -map_metadata -1 -map_chapters -1 -threads 0 \
      -codec:a:0 copy -f mp4 -movflags frag_keyframe+empty_moov+delay_moov -y <name>.mp4

`h264_opus_mkv_typed_maps` uses `-map 0:v:0 -map 0:a:0` instead of the absolute indexes. The files are written, and `sme`
is checked on them, by comparing it with the reference ffmpeg on the fixtures in
`crates/sme-media/tests/fixtures`; `crates/sme-cli/tests/progressive.rs` checks them.

| File | Fixture | `-ss` | `-copyts …` |
|---|---|---|---|
| `h264_aac_gop_mp4.mp4` | `h264_aac_gop.mp4` | | |
| `h264_aac_gop_mp4_ss4.mp4` | `h264_aac_gop.mp4` | `4` | |
| `h264_aac_gop_mp4_ss2.5_copyts.mp4` | `h264_aac_gop.mp4` | `2.5` | yes |
| `h264_aac_gop_mkv.mp4` | `h264_aac_gop.mkv` | | |
| `h264_aac_gop_mkv_ss00-00-05.000.mp4` | `h264_aac_gop.mkv` | `00:00:05.000` | |
| `h264_aac_gop_mkv_ss3.5_copyts.mp4` | `h264_aac_gop.mkv` | `3.5` | yes |
| `h264_aac_bf_44k_mkv_ss0.5.mp4` | `h264_aac_bf_44k.mkv` (44.1 kHz: the offset is added in Matroska ticks before the rescale) | `0.5` | |
| `h264_ac3_mp4.mp4` | `h264_ac3.mp4` | | |
| `h264_ac3_51_mp4_ss0.5.mp4` | `h264_ac3_51.mp4` | `0.5` | |
| `h264_eac3_mkv.mp4` | `h264_eac3.mkv` | | |
| `h264_eac3_51_mp4_ss0.5.mp4` | `h264_eac3_51.mp4` | `0.5` | |
| `h264_opus_mp4.mp4` | `h264_opus.mp4` | | |
| `h264_opus_mkv_typed_maps.mp4` | `h264_opus.mkv` | | |
| `hevc_aac_mkv.mp4` | `hevc_aac.mkv` | | |
| `hevc_hev1_mp4.mp4` | `hevc_hev1.mp4` | | |
| `h264_ac3_seek_mp4_ss2.5.mp4` | `h264_ac3_seek.mp4` (the audio's own seek offset) | `2.5` | |
| `h264_ac3_seek_mp4_ss2.5_copyts.mp4` | `h264_ac3_seek.mp4` | `2.5` | yes |
