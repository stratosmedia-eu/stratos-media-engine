<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# MOV PCM channel-layout fixtures (S14)

Made by `make-s14-s15-fixtures.sh` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1). Input for all
three: `sine=frequency=440:sample_rate=8000:duration=0.2` (mono, upmixed by `-ac`).

| File | Bytes | Command (after the input) | Probe (reference ffprobe) |
|---|---|---|---|
| `pcm_s16_51side.mov` | 19886 | `-ac 6 -channel_layout 5.1(side) -c:a pcm_s16le` | `pcm_s16le`, 8000 Hz, 6 channels, `5.1(side)` |
| `pcm_s16_71.mov` | 26286 | `-ac 8 -channel_layout 7.1 -c:a pcm_s16le` | `pcm_s16le`, 8000 Hz, 8 channels, `7.1` |
| `pcm_s24_71wide.mov` | 39140 | `-ac 8 -channel_layout 7.1(wide) -c:a pcm_s24le` | `pcm_s24le`, 8000 Hz, 8 channels, `7.1(wide)`, 24 bits |

Golden: `<file>.probe.jsonc` (ffprobe `-show_format -show_streams`, compacted, with the licence header).

Existing in this folder (made earlier, commands not recorded here): `stereo.mov` (pcm_s16le, 2 channels, 48 kHz) and
`surround51.mov` (pcm_s16le, 6 channels, layout `5.1`, 48 kHz). The 6-channel `5.1` case is therefore covered by
`surround51.mov`; the new files add the side layout and 8 channels, which the existing set does not have.

**Added later** (made by scripts; 8 kHz, 0.03 s, `anullsrc=r=8000:cl=<layout>`,
`-c:a <codec> -f mov`; goldens `corpus/golden/fixtures-ffprobe/<file>.json`; test `crates/sme-cli/tests/probe_chan_mov.rs`). The muxer
writes the layout as a bitmap (`chan` with `USE_BITMAP`) except for 5.1(side) and quad, which get a layout tag.

| File | Layout | `sme` |
|---|---|---|
| `chan_40_s16le.mov`, `chan_50_s16le.mov` | `4.0`, `5.0` (bitmap) | served |
| `chan_51side_s16le.mov`, `chan_51side_s24le.mov` | `5.1(side)` (tag MPEG 5.1 A; 24-bit has a `wave` box) | served |
| `chan_60front_s16le.mov`, `chan_61_s16le.mov` | `6.0(front)`, `6.1` (bitmap) | served |
| `chan_71_s16le.mov`, `chan_71_f32le.mov` | `7.1` (bitmap; float has a `wave` box) | served |
| `chan_71wide_s16le.mov`, `chan_71widebs_s16le.mov` | `7.1(wide)`, `7.1(wide-side)` (bitmap) | served |
| `chan_hex_s16le.mov`, `chan_oct_s16le.mov` | `hexagonal`, `octagonal` (bitmap) | served |
| `chan_quad_s16le.mov` | `quad` (tag Quadraphonic) | served |
| `chan_tag_mpeg30b.mov` | the `chan` tag patched to MPEG 3.0 B (C L R: not the native order, ffprobe prints `3 channels (FC+FL+FR)`) | served |
| `chan_tag_mpeg51c.mov` | patched to MPEG 5.1 C (L C R Ls Rs LFE: custom order) | served |
| `chan_tag_smpte_dtv.mov` | patched to SMPTE DTV (native order, but a mask FFmpeg only lists: `8 channels (FL+FR+FC+LFE+SL+SR+DL+DR)`) | served |
| `chan_tag_ambisonic_b.mov` | patched to Ambisonic B format (channel ids 1024 to 1027 in tag order: `4 channels (AMBI0+AMBI3+AMBI1+AMBI2)`) | served |
| `chan_tag_tmh_std.mov` | patched to TMH 10.2 standard (16 channels, four of them `AV_CHAN_NONE`: ffprobe prints no layout name this reader can reproduce) | falls back |
