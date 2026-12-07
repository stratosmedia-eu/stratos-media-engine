<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Goldens for T41f (video `btrt` with an edit list) and T48 (audio index 1 in Jellyfin's command)

Made by the reference build (jellyfin-ffmpeg 8.1.3-1, `tools/reference/`) with a spike script. The files are the
reference's output, not `sme`'s.

## T41f: `h264_aac_bf_44k_copy.mp4`

- Fixture: `crates/sme-media/tests/fixtures/h264_aac_bf_44k_copy.mp4` (26325 bytes), made from
  `h264_aac_bf_44k.mkv` with `ffmpeg -i h264_aac_bf_44k.mkv -c copy h264_aac_bf_44k_copy.mp4` (B-frames, the MP4
  muxer's edit list).
- ffprobe golden (V01 command, `corpus/golden/fixtures-ffprobe/h264_aac_bf_44k_copy.mp4.json`): video `bit_rate` 36008,
  audio `bit_rate` 23710, `duration_ts` 48000 (video) and 133138 (audio), format `start_time` 0.000000.
- Jellyfin's direct-stream output: `jellyfin-h264_aac_bf_44k_copy_mp4/` (one segment, 206 packets in `packets.json`).
  The `init.mp4` video `btrt` is the one T41f must match (the reference writes 36008 where `sme` wrote 35534).

Jellyfin's command (in a folder with the fixture as `input.mp4`): the same as in `README-h264-audio.md`, with
`-map 0:v:0 -map 0:a:0`.

## T48: `jellyfin-two_audio_mp4_a1/` and `jellyfin-mkv_multi_mkv_a1/`

- Fixture 1: `h264_two_audio_aac.mp4`. Its audio tracks are index 1 (`eng`, 440 Hz) and index 2 (`deu`, 880 Hz); the
  `-map 0:a:1` selects the second audio track, `deu`.
- Command 1: Jellyfin's direct-stream command as above with `-map 0:v:0 -map 0:a:1` (`-codec:a:0 copy`).
- Output 1: one segment, 5 packets in `packets.json`. The `init.mp4` audio is written with language `und` and one
  channel; the reference writes the same for the existing `stratos-two_audio_mp4_a1/` golden, so the difference is the
  reference's, not a golden error.
- Fixture 2: `mkv_multi.mkv`. Its audio tracks are index 1 (`eng`) and index 2 (`fra`); the
  `-map 0:a:1` selects the second audio track, `fra`.
- Command 2: Jellyfin's direct-stream command as above with `-map 0:v:0 -map 0:a:1` (`-codec:a:0 copy`).
- Output 2: one segment, 5 packets in `packets.json` in `jellyfin-mkv_multi_mkv_a1/`.

## Inputs and Stratos's golden

Fixture `crates/sme-media/tests/fixtures/h264_aac_bf_44k_copy.mp4` (26325 bytes, `-c copy` from `h264_aac_bf_44k.mkv`):
it has two `elst` boxes (one per track, so the edit lists are present) and the video `btrt`. The Jellyfin golden is
`jellyfin-h264_aac_bf_44k_copy_mp4/` (above). New here: Stratos's command (`-output_ts_offset 0`, event playlist, `.m4s`,
`main.m3u8`) on the same file, `stratos-h264_aac_bf_44k_copy_mp4/` (main.m3u8, init.mp4, `0.m4s`, packets.json), made by
a spike script with the reference build.

The video `btrt` the reference writes (read from the reference's `init.mp4` by the script): `bufferSizeDB 0`,
`maxBitrate 36008`, `avgBitrate 36008`. Its inputs: the 75 video packets of init + segment total 13503 bytes, with a
stream duration of 3.0 s (48000 ticks of the 1/16000 time base, the sum of the packet durations). The
ffprobe-style bit rate is `13503 * 8 / 3.0 = 36008.0`, the same number as the `btrt` average, and the
`mov.c` rate that `sme` must reproduce is `stream_size * 8 * time_scale / duration` on that track.
