<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# HEVC Matroska variants: 10-bit and 23.976 fps

Two HEVC + AAC-LC Matroska fixtures made with the reference build (`libx265 -preset ultrafast`, `-x265-params
log-level=error:pools=1`, `+bitexact`, 64x36, 0.2 s, mono AAC 32k):

- `crates/sme-media/tests/fixtures/hevc10_aac.mkv` (4941 bytes): `-pix_fmt yuv420p10le` (10-bit), `testsrc2` at 10 fps.
- `crates/sme-media/tests/fixtures/hevc_aac_2997.mkv` (6142 bytes): `testsrc2=rate=24000/1001` (23.976 fps), 8-bit.

Goldens (the reference's output for both direct-stream commands, one 0.2 s segment each, a spike script):
`jellyfin-hevc10_aac_mkv/`, `stratos-hevc10_aac_mkv/`, `jellyfin-hevc_aac_2997_mkv/`, `stratos-hevc_aac_2997_mkv/`. Each folder:
the playlist, `init.mp4`, the segment, `packets.json`. The commands are those of `README-hevc-mkv.md`.
