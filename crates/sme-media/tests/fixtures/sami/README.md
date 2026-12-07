<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# SAMI fixtures
Hand-written `.smi` files (26, up to a few KB) and, for each, `<name>.expected`: what the reference
(`tools/reference/jellyfin-ffmpeg-8.1.3-1`, 8.1.3-Jellyfin, CPU only) makes of it. Both are written by a script.

`probe N`: whether `ffprobe` picked the SAMI demuxer from the content (a copy without the `.smi` extension);
`packet pts duration`: `ffprobe -f sami -show_packets` (milliseconds); `text HEX`: the Dialogue text of
`ffmpeg -f sami -i x.smi -c:s ass -f ass` (an event the decoder fails on, such as an empty `&nbsp;` paragraph, has none);
`error`: ffprobe refuses the file. Covered: classes, `<P>` runs, `<BR>` spellings, the `ID=Source` speaker paragraph, bold
italic underline strike, font colour (names, `#rgb`, hex), size and face, nested and 20-deep fonts, entities, broken and
`<<` tags, braces and `{\an}`, missing and negative `Start`, unsorted and repeated events, missing end, `</BODY>`
mid-file, BOM, NUL, 2 KB text beyond the decoder buffer, a `Start` beyond `INT64_MAX / 2`.
