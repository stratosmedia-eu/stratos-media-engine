<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# MicroDVD fixtures

Hand-written `.sub` files (40, a few hundred bytes each; two with 1.5 to 3 KB lines) and, for each, `<name>.expected`:
what the reference (`tools/reference/jellyfin-ffmpeg-8.1.3-1`, 8.1.3-Jellyfin, CPU only) makes of it. Both are written by a script.

`probe N`: whether `ffprobe` without `-f` picked the MicroDVD demuxer; `rate N/D`: `1 / time_base` of the stream
(`ffprobe -f microdvd -show_streams`); `packet pts duration`: `ffprobe -show_packets` (frames; a missing duration is 0);
`text HEX`: the Dialogue text of `ffmpeg -f microdvd -i x.sub -c:s ass -f ass` (the ASS writer drops events whose text is not
UTF-8, so `non_utf8` has one text fewer than events). Covered: header lines (frame rate in several spellings, `{DEFAULT}{}`),
tags (colours, fonts, sizes, styles, persistent, `/`, positions, unknown and broken ones), line ends (LF, CRLF, CR, CR CR LF,
NUL), BOM on every line, over-long lines and tags, number overflow, negative frames, repeated and unsorted events.
