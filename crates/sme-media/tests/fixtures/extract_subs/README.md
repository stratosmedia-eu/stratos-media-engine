<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Files with text subtitle tracks and the reference's extraction
Small Matroska and MP4 files made by a script with the reference (jellyfin-ffmpeg 8.1.3-1) from hand-written SRT and
ASS text and a 64x48 black video (a few KiB each; nothing here is third-party media). For each subtitle stream N of
`<name>.mkv` / `<name>.mp4` the reference was run as Jellyfin runs it, `ffmpeg -y -i <file> -map 0:N -an -vn -c:s copy|srt
-flush_packets 1 <out>`: `<name>.N.srt` or `<name>.N.ass` is the file it wrote (`copy` for SubRip and ASS tracks in
Matroska, `srt` for `mov_text` in MP4). The generator also runs one command with every track and checks that it writes the same bytes.
`tests/extract_subs.rs` compares the engine's files with these byte for byte; a `mov_text` track with styled text (`mov_markup`)
or a non-default text style (`mov_ass_source`) is left to the reference.
