<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Tiny hostile fixtures

Broken copies of the tiny fixtures of `crates/sme-media/tests/fixtures/`, each under 4 KiB. The mutations are made by a
short script (not committed) that edits the bytes directly; the expected outcome is what the reference build's `ffprobe`
(`-v warning -print_format json -show_format -show_streams -i <file>`) reports.

| File | Source | Mutation | Expected (reference) |
|---|---|---|---|
| `h264_aac_trunc16.mp4` | `h264_aac.mp4` | cut at 16 bytes | malformed (exit 1) |
| `h264_aac_moov_len_huge.mp4` | `h264_aac.mp4` | `moov` size set to 0x7FFFFFFF | playable, no warning (the reference does not check it) |
| `h264_aac_fmp4_no_ftyp.mp4` | `h264_aac_fmp4.mp4` | `ftyp` box removed | playable, no warning |
| `h264_aac_moov_twice.mp4` | `h264_aac.mp4` | `moov` copied after itself | playable with a warning (duplicate moov skipped) |
| `h264_aac_ebml_len_zero.mkv` | `h264_aac.mkv` | EBML header size set to 0 | playable with a warning |
| `h264_aac_trunc_half.mkv` | `h264_aac.mkv` | cut at 50 % | playable with a warning |
| `h264_aac_trunc_half.ts` | `h264_aac.ts` | cut at 50 % | playable with a warning |
| `vp9_opus_flips20.webm` | `vp9_opus.webm` | 20 seeded single-bit flips (seed 1640) | playable, no warning |

The manifest with the reference exit code and first stderr line is `corpus/golden/fixtures-hostile/manifest.json` (a JSON file,
so it sits in the golden folder, which the header check exempts).

The two "no warning" cases where the reference accepts a damaged file (`moov` length, missing `ftyp`) are the cases where a
safe reader should refuse, as the malformed-case specifications say (PROBE-02-malformed.md, M07 and M05); the expected outcome
here is what FFmpeg does, not what the Rust core must do.
