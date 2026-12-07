<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden box dumps

One text file per synthetic MP4, MOV-family and fragmented MP4 file: the output of `scripts/corpus/boxdump.py` on the file
(`corpus/media/synthetic/`). Each line is `<path> offset=<n> size=<n> header=<n>`; the path is the fourcc chain.

Files: `h264_aac_mp4`, `h264_aac_fmp4`, `hevc_aac_mp4`, `av1_aac_mp4`, `aac_51_m4a`. Regenerate with
`python3 -I scripts/corpus/boxdump.py corpus/media/synthetic/<file>` (the first line is a `#` file header that the
dumps here leave out). Tests of the tool: `python3 -I scripts/corpus/test_boxdump.py`.
