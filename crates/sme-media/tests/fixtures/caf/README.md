<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# CAF fixtures

Made by `make-caf-fixtures.sh` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1, `tools/reference/`).
Synthetic 440 Hz sine at 48 kHz, every file with `-metadata title="Test title" -metadata artist="Test artist"`
(the muxer writes them in an `info` chunk; ffprobe prints them as `format.tags`).

| File | Encoder options (after `-f lavfi -i sine=...`) | Size | Golden |
|---|---|---|---|
| `caf_pcm_s16be_st_44k.caf` | `-t 0.2 -c:a pcm_s16be -ac 2 -ar 44100` | 35446 B | `.probe.jsonc` |
| `caf_pcm_s24be_st_48k.caf` | `-t 0.2 -c:a pcm_s24be -ac 2 -ar 48000` | 57766 B | `.probe.jsonc` |
| `caf_pcm_f32be_st_48k.caf` | `-t 0.1 -c:a pcm_f32be -ac 2 -ar 48000` | 38566 B | `.probe.jsonc` |
| `caf_alac_mono_44k.caf` | `-t 0.2 -c:a alac -ac 1 -ar 44100` | 4087 B | `.probe.jsonc` |
| `caf_alac_st_48k.caf` | `-t 0.2 -c:a alac -ac 2 -ar 48000` | 3981 B | `.probe.jsonc` |
| `caf_alac_51_48k.caf` | `-t 0.1 -c:a alac -ac 6 -channel_layout 5.1 -ar 48000` | 2461 B | `.probe.jsonc` |

Goldens: `ffprobe -v error -show_format -show_streams -of json <file>`, compacted, with the licence header (JSONC), as
in the other fixture folders. They are the reference build's output; the files were checked to be under 64 KiB.

Not made: **Opus in CAF.** The reference build refuses it: `muxing codec currently unsupported` (for `-c:a libopus`
and for `-c:a opus`, which needs `-strict -2`). So no Opus CAF fixture exists.

The earlier files `aac_44100.caf`, `alac_48000.caf` and `pcm_44100.caf` (not made by this script, no golden here)
are kept as they are.

## Added later

Made from the generated variants (`sine` 440 Hz, `-c:a <codec> -f caf`) and a mutation script (byte-level changes of a
generated file). Goldens `corpus/golden/fixtures-ffprobe/<file>.json`; test `crates/sme-cli/tests/probe_caf.rs`, which also checks the older
files of this folder (the `.probe.jsonc` goldens are the older subset format).

| File | What it is | `sme` |
|---|---|---|
| `caf_pcm_s8_mono_8k.caf`, `caf_pcm_s16le_mono_8k.caf`, `caf_pcm_s24le_mono_8k.caf`, `caf_pcm_s32be_mono_8k.caf`, `caf_pcm_f64le_mono_8k.caf` | linear PCM, 8 kHz mono, both byte orders and depths | served |
| `caf_alaw_mono_8k.caf`, `caf_ulaw_mono_8k.caf` | A-law, mu-law | served |
| `caf_pcm_30_44k.caf`, `caf_pcm_71_48k_custom.caf`, `caf_pcm_s24_51_48k.caf` | 3.0; 7.1 (ffprobe prints `8 channels (FL+FR+FC+LFE+SL+SR+BL+BR)`); 24-bit 5.1 | served |
| `caf_pcm_tags.caf`, `caf_pcm_tags_utf8.caf`, `caf_pcm_bitexact.caf`, `caf_pcm_info_dups.caf` | `info` chunk tags; UTF-8; no `info` chunk; two keys that differ in case (the second replaces the first) | served |
| `caf_alac_mono_8k.caf`, `caf_alac_s32_st_48k.caf`, `caf_alac_short_44k.caf`, `caf_alac_tags.caf` | ALAC, 16 and 24-bit (from 32-bit input), a 10 ms file, with tags | served |
| `caf_alac_71_48k.caf`, `caf_alac_quad_48k.caf` | ALAC with 7 and 5 channels (the encoder rounds 7.1 and quad; the decoder names the layout) | served |
| `caf_alac_pakt_priming.caf`, `caf_alac_kuki_new_style.caf`, `caf_alac_trailing_free.caf` | priming frames patched; the 24-byte cookie; a `free` chunk after the packet table | served |
| `caf_pcm_chan_bitmap.caf` | the `chan` chunk as a bitmap | served |
| `caf_pcm_info_empty_key.caf` | an `info` entry with an empty key (skipped) | served |
| `aac_44100.caf`, `caf_mp3_st.caf` | AAC, MP3 | falls back |
| `caf_pcm_trailing_junk.caf` | 20 bytes after the PCM data (ffprobe counts them as samples) | falls back |
| `caf_alac_bpp_100.caf` | ALAC with a constant packet size patched in | falls back |
| `caf_pcm_data_unaligned.caf`, `caf_alac_cut_half.caf` | a data chunk that is not whole packets; the file cut in half | falls back |
