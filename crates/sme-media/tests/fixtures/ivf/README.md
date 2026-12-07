<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# IVF fixtures

Made by `make-ivf-fixtures.sh` with the CPU-only reference build (jellyfin-ffmpeg 8.1.3-1). Each file is 5
frames of `testsrc2` at the stated size and frame rate, encoded at 200 kbit/s and muxed with `-f ivf`:

| Codec | Encoder (reference build) | Sizes | Frame rates | Files |
|---|---|---|---|---|
| VP8 | `libvpx` | 64x64, 160x120 | 25, 30 | 4 |
| VP9 | `libvpx-vp9` | 64x64, 160x120 | 25, 30 | 4 |
| AV1 | `libsvtav1` | 64x64, 160x120 | 25, 30 | 4 |

Name: `ivf_<codec>_<width>x<height>_<fps>fps.ivf`. Goldens: `<name>.ivf.probe.jsonc` = `ffprobe -v error -show_format
-show_streams -of json`, compacted, with the licence header.

Probe values from the goldens: codec_name `vp8`, `vp9` or `av1`; profile `0`, `Profile 0` or `Main`; pix_fmt `yuv420p`;
level `-99` for VP8 and VP9 and `0` for AV1; `nb_frames` 5; duration 0.200000 at 25 fps and 0.166667 at 30 fps.

The earlier files `vp8_64.ivf`, `vp9_64.ivf` and `av1_64.ivf` (3 frames, 64x64, 25 fps) are kept as they are; they have no
golden here and no provenance note in this folder.

## Added later

Files named `ivf_s21_*` come from the generated variants (`testsrc2` 25 fps unless the name says otherwise, `-c:v libvpx` /
`libvpx-vp9` / `libsvtav1`, `-f ivf`) and a mutation script (byte-level changes of a generated file). Goldens
`corpus/golden/fixtures-ffprobe/<file>.json`; test `crates/sme-cli/tests/probe_ivf.rs`, which also checks the files above.

| File | What it is | `sme` |
|---|---|---|
| `ivf_s21_vp8_16x16`, `_66x34`, `_profile1`, `_profile3`, `_one_frame`, `_10fps`, `_2997fps` | VP8: sizes (66x34 keeps `coded_*` at 66x34), profiles 1 and 3, one frame, other frame rates | served |
| `ivf_s21_vp9_16x16`, `_320x180` | VP9 (the level in the codec string follows the size) | served |
| `ivf_s21_vp9_422`, `_444_10bit`, `_420_12bit` | profiles 1, 3 and 2 with their pixel formats | served |
| `ivf_s21_vp9_full_range`, `_bt709`, `_one_frame`, `_unreduced_tb` | `color_range pc`; `color_space bt709`; one frame; a header time base 100/2500 (ffprobe prints 1/25) | served |
| `ivf_s21_av1_10bit`, `_128x72`, `_24fps`, `_one_frame` | AV1 10-bit, size, rate | served |
| `ivf_s21_av1_full_range`, `_bt709` | `color_range pc`; a colour description (longer codec string) | served |
| `ivf_s21_vp8_1fps`, `_slow_tb` | a 1/1 and a 1/2 time base: ffprobe sets an average frame rate | falls back |
| `ivf_s21_vp9_pts_gap` | a timestamp that skips | falls back |
| `ivf_s21_av1_header_size_differs`, `_count_too_big` | the IVF header says 64x32 for a 64x64 stream; 1000 frames for 5 | falls back |
| `ivf_s21_vp8_trailing_junk`, `_cut_half`, `ivf_s21_vp8_as_vp9` | 20 bytes after the last frame; the file cut; a VP8 file with the `VP90` tag | falls back |
| `ivf_s21_vp9_first_not_key` | the first frame removed | falls back |
| `ivf_s21_vp9_440`, `_rgb` | 4:4:0 and RGB (`gbrp`) VP9 | falls back |
| `ivf_s21_av1_damaged_sequence` | a flipped byte in the sequence header (operating point idc set; the decoder refuses it) | falls back |
