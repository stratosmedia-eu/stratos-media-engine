<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# TTA fixtures

Made by `make-tta-fixtures.sh` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1). Each file is
0.1 s of a 440 Hz sine, encoded with `-c:a tta`, sample format `u8` (8 bit), `s16` (16 bit) or `s32` (24 bit, the
encoder's `bits_per_raw_sample` is 24).

| Name pattern | Channels (layout) | Bits | Rates | Tags |
|---|---|---|---|---|
| `tta_mono_<bits>_<rate>.tta` | 1 (`mono`) | 8, 16, 24 | 44k, 48k, 96k | APE title and artist |
| `tta_st_<bits>_<rate>.tta` | 2 (`stereo`) | 8, 16, 24 | 44k, 48k, 96k | APE title and artist |
| `tta_51_<bits>_<rate>.tta` | 6 (`5.1`) | 8, 16, 24 | 44k, 48k, 96k | APE title and artist |
| `tta_notags_mono_16_48k.tta`, `tta_notags_st_16_48k.tta`, `tta_notags_51_16_48k.tta` | 1, 2, 6 | 16 | 48k | none |

That is 27 tagged files and 3 untagged. The untagged ones are written with `-map_metadata -1 -fflags +bitexact`, which
leaves no APE tag and no `encoder` tag (checked with `ffprobe -show_format`).

Goldens: `<name>.tta.probe.jsonc` = `ffprobe -v error -show_format -show_streams -of json`, compacted, with the licence
header. `mono_44100.tta` and `stereo_48000.tta` (earlier files) are kept as they are.

Notes from the reference output: mono prints `channel_layout=unknown` and two channels print `stereo`, as ffprobe does
for TTA (the `channel_layout` of a mono TTA is not a named layout).

## Added later

Files named `tta_s20_*` come from the generated variants (`sine` 440 Hz, `-c:a tta -sample_fmt <fmt> -f tta`) and
a mutation script (byte-level changes of a generated file, header CRCs recomputed). Goldens `corpus/golden/fixtures-ffprobe/<file>.json` (an
empty object for the files the reference refuses); test `crates/sme-cli/tests/probe_tta.rs`. Served unless noted.

| File | What it is |
|---|---|
| `tta_s20_u8_mono_8k`, `_s16_mono_8k`, `_s24_mono_8k` | 8 kHz mono from 8, 16 and 24-bit input |
| `tta_s20_21_44k`, `_quad_44k`, `_50_44k`, `_71_44k` | 3, 4, 5 and 8 channels (the decoder's layouts `2.1`, `quad`, none, `7.1(wide-side)`) |
| `tta_s20_rate_8000`, `_rate_12345`, `tta_s20_short_44k`, `_one_frame_44k` | rates; a 10 ms file; exactly one short frame |
| `tta_s20_ape_tags`, `_ape_dups`, `_ape_header`, `_bitexact` | APE tags (muxer; two keys differing in case; a tag with a header); no tag at all |
| `tta_s20_bps_12`, `_channels_7`, `_channels_9`, `_total_short`, `_trailing_junk` | 12 bits stated; 7 and 9 channels; a total smaller than the data; 40 bytes after the frames |
| `tta_s20_ape_cover` | an APE binary item: falls back |
| `tta_s20_bps_32` | 32 bits stated (the decoder refuses): falls back |
| `tta_s20_crc_header` | a wrong header CRC (ffprobe refuses the file): falls back |
| `tta_s20_cut_last_frame` | the last frame cut: falls back |
| `tta_s20_id3v1_only` | an ID3v1 tag after the frames: falls back |
| `tta_s20_version2` | version 2 (encrypted): falls back |
