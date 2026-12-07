<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden subtitle extraction

Reference subtitle extraction of the synthetic MKV files, Jellyfin's embedded-stream form (MENG-R1-R1.3.md §11 case (a)):
`ffmpeg -nostdin -y -i <file> -map 0:<IDX> -an -vn -c:s copy -flush_packets 1 <out>.<ext>` with `copy` for SRT and ASS
(the output extension `.srt` / `.ass`). The commands are listed in each folder's `command.txt`. Source file names are
replaced by `{input}`. Outputs are text, committed as they are. Reference build: `tools/reference/jellyfin-ffmpeg-8.1.3-1`.

Files: `h264_srt/out.srt` (stream 1, subrip) and `h264_ass/out.ass` (stream 1, ass).
