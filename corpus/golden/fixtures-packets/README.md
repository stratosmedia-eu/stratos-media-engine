<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Packet lists of the tiny RIFF, Ogg and FLV fixtures (K21)

One JSON per fixture, `<file>.packets.json`: the `packets` array of the reference `ffprobe -show_packets` with the
arguments of `scripts/corpus/golden.py` (`PACKET_ARGS`: stream index, pts, dts, duration, size, flags). Made with
`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe` from the fixtures in `crates/sme-media/tests/fixtures/{riff,ogg,flv}/`.
The JSON files sit in `corpus/golden/` (the header check exempts it).

Files: the four `riff/` files, the four `ogg/` files and the three `flv/` files. Keyframe lists of the same files are in
`corpus/golden/fixtures-keyframes/` (K21 section of its README). Audio-only files have no video stream: their keyframe
list is empty, as the keyframe arguments select video only.
