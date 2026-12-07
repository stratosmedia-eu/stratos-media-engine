<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Tiny RIFF fixtures (K18, TAIL-06)

WAV and AVI files for the RIFF reader (`TAIL-06`). Made by the reference build
(`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`, 8.1.3-Jellyfin) with `-fflags +bitexact -flags:a +bitexact -flags:v +bitexact`
and `-nostdin -y -v error`. Every file is under 20 KiB. The probe subsets are in
`corpus/golden/fixtures-probe/<file>.probe.json` (made with the reference `ffprobe`, same field mapping as the other subsets).

| File | Bytes | Command (lavfi sources; `-f lavfi -i` input shown inline) | Format tag / check |
|---|---|---|---|
| `wav_pcm_s16le.wav` | 3278 | `-f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -c:a pcm_s16le` | `fmt ` tag `0x0001` (PCM), 1 channel, 16-bit |
| `wav_pcm_f32le.wav` | 6492 | `-f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -c:a pcm_f32le` | tag `0x0003` (IEEE float), 32-bit |
| `wav_51_extensible.wav` | 19302 | `-f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -af "pan=5.1\|c0=c0\|c1=c0\|c2=c0\|c3=c0\|c4=c0\|c5=c0" -c:a pcm_s16le -ar 8000 -channel_layout 5.1` | tag `0xFFFE` (WAVE_FORMAT_EXTENSIBLE), 6 channels, layout 5.1 |
| `avi_mpeg4_mp3.avi` | 12784 | `-f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -c:v mpeg4 -q:v 5 -c:a libmp3lame -b:a 32k -ac 1 -f avi` | `mpeg4` video 64x36, `mp3` audio 8000 Hz mono |

The `wav_51_*` input is made of one sine copied to six channels by `pan` (the channels are equal; only the layout is the point).
Probe subsets: `corpus/golden/fixtures-probe/wav_pcm_s16le.wav.probe.json` and the three others.

`wav_pcm_s24le.wav` (28,902 bytes): 24-bit PCM, mono, 48 kHz, `-c:a pcm_s24le`; the input is `sine` 440 Hz for 0.2 s. ffprobe: `pcm_s24le`, 24 bits, 48000 Hz, 0.2 s. Golden: `corpus/golden/fixtures-ffprobe/wav_pcm_s24le.wav.json`.

`avi_mpeg4_aspect169.avi` (12,400 bytes; golden `corpus/golden/fixtures-ffprobe/avi_mpeg4_aspect169.avi.json`): `testsrc` 160x120 at 12 fps, 1 s, `-c:v mpeg4 -q:v 10 -aspect 16:9 -an -f avi`, made with the reference build on the CPU (`make.sh`). No B-frames. ffprobe: `mpeg4` 160x120, 12 frames, `display_aspect_ratio` 16:9, `sample_aspect_ratio` 4:3. The other AVI files here cover `-bf 2` (`avi_mpeg4_bframes.avi`), no `-bf` (`avi_mpeg4_pcm.avi`), MJPEG, MP3 audio and audio-only PCM (`avi_audio_pcm.avi`), so no further AVI was needed.

## INFO tags for WAV and AVI (S15)

Made by `make-s14-s15-fixtures.sh`, reference build jellyfin-ffmpeg 8.1.3-1. Both are `sine` at 8 kHz, 0.2 s,
mono `pcm_s16le`; the AVI has no video (`-vn`). Each has the same `-metadata` set:
`title="Stratos INFO test" artist="Stratos" comment="H151 fixture" date="2026" copyright="Stratos Contributors" genre="Test"`.

| File | Bytes | What ffprobe returns in `format.tags` (goldens: `<file>.probe.jsonc`) |
|---|---|---|
| `wav_info_tags.wav` | 3400 | `title`, `artist`, `comment`, `date`, `copyright`, `genre`, plus the muxer's `encoder` (`Lavf62.12.103`) |
| `avi_info_tags.avi` | 9032 | the same six keys, plus the muxer's `software` (`Lavf62.12.103`) |

The muxer adds its own tag (`encoder` in WAV, `software` in AVI); the reader must not treat it as a user tag.


## WAV fixtures (S15)

Made from the generated variants (`sine` 440 Hz, `-c:a <codec> -f wav`) and a mutation script (byte-level changes of
a generated file); goldens `corpus/golden/fixtures-ffprobe/<file>.json` (reference ffprobe, `-show_format -show_streams -show_chapters`); test
`crates/sme-cli/tests/probe_wav.rs`. The first five WAV files above are also tested there.

| File | What it is | `sme` |
|---|---|---|
| `wav_u8_mono_8k.wav`, `wav_s32_mono_8k.wav`, `wav_f64_mono_8k.wav` | 8 kHz mono `pcm_u8`, `pcm_s32le`, `pcm_f64le`, 0.2 s | served |
| `wav_u8_odd_length.wav` | `pcm_u8`, 0.1234 s: an odd data size with a pad byte | served |
| `wav_bitexact_st_48k.wav` | `-fflags +bitexact`: no INFO list at all | served |
| `wav_info_utf8.wav` | `-metadata title="Café 日本語" artist="Björk"` | served |
| `wav_info_after_data.wav`, `wav_info_twice.wav` | `LIST INFO` after the data; two lists (the second replaces the first) | served |
| `wav_info_same_key.wav`, `wav_info_unknown_code.wav` | `IPRT` and `ITRK` (one key twice); `IKEY` (a code with no generic key) | served |
| `wav_fact_wrong.wav`, `wav_junk_before_data.wav` | a `fact` chunk with a wrong count; a `JUNK` chunk before the data | served |
| `wav_data_unaligned.wav` | the data size is not a multiple of the frame | served |
| `wav_51_s24_8k.wav`, `wav_61_s16_8k.wav` | extensible 5.1 (24-bit) and 6.1 (16-bit), 8 kHz, 0.05 s | served |
| `wav_61_mask0.wav` | `wav_61_s16_8k.wav` with the channel mask patched to 0 (no layout is printed) | served |
| `wav_alaw.wav`, `wav_bext.wav` | `pcm_alaw`; `-write_bext 1` | falls back |
| `wav_cut_data.wav`, `wav_info_empty.wav` | the data cut in half; an `ICMT` with an empty value | falls back |

## AVI fixtures for the codec pairs not yet covered

Made by `make-avi-fixtures.sh` with the reference build, the same `-fflags +bitexact -flags:a +bitexact -flags:v
+bitexact` flags as above. The files are larger than the 20 KiB of the older set (up to 49 KB, the limit is 64 KiB) because
of the 5-frame MJPEG and the 48 kHz PCM. Probe goldens: `<name>.avi.probe.jsonc` (JSONC with the licence header).

| File | Video | Audio | Tags | Note |
|---|---|---|---|---|
| `avi_mjpeg_ac3.avi` | MJPEG 64x36 | AC-3 48 kHz, 2 ch | none | |
| `avi_mjpeg_mp3.avi` | MJPEG 64x36 | MP3 44.1 kHz, 2 ch (`libmp3lame`) | none | |
| `avi_mpeg4_ac3_info.avi` | MPEG-4 part 2 64x36 | AC-3 48 kHz, 2 ch | INFO: title, artist, comment | |
| `avi_mpeg4_pcm48k.avi` | MPEG-4 part 2 64x36 | PCM s16le 48 kHz, 2 ch | none | 0.2 s (the 0.5 s file was over 64 KiB) |
| `avi_ac3_audio_only_info.avi` | none (`-vn`) | AC-3 48 kHz, 2 ch | INFO: title, artist, comment | audio-only; the existing audio-only `avi_info_tags.avi` is PCM |

Video is `testsrc2` 10 fps, 0.5 s (5 frames). Audio is `sine` 440 Hz. The 2-channel AC-3 streams are written with `-ac 2`.
The ffprobe output of each is in its golden. The INFO tags of the AVI muxer appear as `format.tags`.
