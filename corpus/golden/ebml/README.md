<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden EBML dumps

One text file per synthetic Matroska or WebM-family file (`.mkv`, `.mka`): the output of `scripts/corpus/ebmldump.py`
(`corpus/media/synthetic/`), with the names of `corpus/golden/specs/ebml-elements.json`. Each line is
`<path> id=<HEX> name=<Name or ?> offset=<n> size=<n or unknown> header=<n>`.

Names: IDs not in the names file print `?` (for example the EBML header children such as `EBMLVersion`, and `CRC-32`); the
file only lists the elements of PROBE-03-elements.md. Files: `h264_aac_mkv`, `hevc_aac_mkv`, `av1_opus_mkv`, `opus_stereo_mka`,
`flac_51_mka`, `ac3_51_mka`, `h264_srt_mkv`, `h264_ass_mkv`, `hevc_hdr10_tags_mkv`. Regenerate with
`python3 -I scripts/corpus/ebmldump.py corpus/media/synthetic/<file>`; tests: `python3 -I scripts/corpus/test_ebmldump.py`.
