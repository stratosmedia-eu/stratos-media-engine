<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Tiny HEVC and AV1 MP4 fixtures (F4, DAY 2026-10-24)

Made by the reference build (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`, 8.1.3-Jellyfin) with `-threads 1`, niced, from
the lavfi sources of the other tiny fixtures (`testsrc2` 64x36 at 10 fps, 0.2 s; `sine` 440 Hz 8 kHz). Probe subsets:
`corpus/golden/fixtures-probe/<file>.probe.json`.

| File | Bytes | Command (the lavfi inputs as in `fixtures/README.md`) |
|---|---|---|
| `hevc_aac.mp4` | 5714 | `-c:v libx265 -preset ultrafast -x265-params log-level=error:pools=1 -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -movflags +faststart` |
| `av1_aac.mp4` | 3584 | `-c:v libsvtav1 -preset 12 -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -movflags +faststart` (SVT-AV1 4.2.0 maps preset 12 to 11 and warns; the warnings are the encoder's) |

Checked with the reference `ffprobe`: `hevc_aac.mp4` has `hevc` Main 64x36 and `aac` LC; `av1_aac.mp4` has `av1` Main 64x36 and `aac` LC.

Also in this folder's parent: `../mp3/mp3_stereo.mp3` (raw MP3, `-f lavfi -i sine=frequency=440:sample_rate=44100:duration=0.2 -ac 2
-c:a libmp3lame -b:a 64k -f mp3`), 2133 bytes, `mp3` 44100 Hz stereo.

FLAC and ALAC in MP4/M4A (0.2 s of `sine=frequency=440`, made with the reference `ffmpeg`
`-f lavfi -i sine=frequency=440:sample_rate=<rate>:duration=0.2 -ac <n> -sample_fmt <fmt> -c:a <codec>`; goldens in
`corpus/golden/fixtures-ffprobe/`): `t78_flac_mono_44k16.mp4` (`-c:a flac -strict -2`, s16), `t78_flac_st_48k24.mp4`
(`-sample_fmt s32 -bits_per_raw_sample 24`), `t78_flac_51_48k16.mp4` (6 channels, `5.1(side)`), `t78_alac_st_44k16.m4a`
(`-c:a alac -sample_fmt s16p`), `t78_alac_51_48k24.mp4` (`-sample_fmt s32p -bits_per_raw_sample 24`, 6 channels, `5.1`),
`t78_alac_71_48k16.m4a` (8 channels, `7.1(wide)`). The reference's FLAC muxer refuses MOV ("flac only supported in MP4")
and M4A (`ipod`: no tag for flac).
`t78_h264_flac.mp4` and `t78_h264_alac.mp4`: the same with `testsrc2=size=64x36:rate=25:duration=0.2` as `-c:v libx264 -preset ultrafast
-pix_fmt yuv420p` and `-shortest` (the HLS remux must refuse them).
