<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Theora identification headers
29 packets of 42 bytes (`<name>.hdr`) and what the reference `ffprobe` (`tools/reference/jellyfin-ffmpeg-8.1.3-1`, 8.1.3-Jellyfin,
CPU only) printed for the Ogg file around each (`<name>.expected`, `key value` lines; empty when `ffprobe` failed). Both are
written by a script.

Five headers come straight from `ffmpeg -f lavfi -i testsrc ... -c:v libtheora` (sizes 64x36, 48x32, 33x17, 320x240 with
`setsar=4/3`, 18x20; yuv420p, yuv422p, yuv444p; 10, 25, 30000/1001, 15 and 1 fps). The others patch one field of those and
fix the Ogg page CRC: colour space 0, 1, 2, 3, 255; pixel format codes 1 and 3; frame rate 0, negative, reducible, huge;
aspect 0 and reducible; crop offsets inside and outside the frame; a crop wider than the coded frame, more than 512 pixels
smaller, a visible width of 17; a coded width of 16; versions 3.2.0, 3.1.0, 3.0.0, 0 and 3.3.0.
