<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# HEVC MP4 direct-stream goldens, `hev1` and `hvc1`

The reference's (jellyfin-ffmpeg 8.1.3-1) output for both direct-stream commands on `crates/sme-media/tests/fixtures/mp4/hevc_aac.mp4`
(sample entry `hev1`) and `hevc_aac_hvc1.mp4` (sample entry `hvc1`, made from the first by `-c copy -tag:v hvc1`).

| Folder | Input | Command | Init sample entry |
|---|---|---|---|
| `jellyfin-hevc_hev1_mp4` | `hevc_aac.mp4` | Jellyfin's, no tag | `hev1` |
| `jellyfin-hevc_hev1_mp4_hvc1` | `hevc_aac.mp4` | Jellyfin's with `-tag:v hvc1` | `hvc1` |
| `jellyfin-hevc_hvc1_mp4` | `hevc_aac_hvc1.mp4` | Jellyfin's | `hvc1` |
| `stratos-hevc_hev1_mp4` | `hevc_aac.mp4` | Stratos's, no tag | `hev1` |
| `stratos-hevc_hev1_mp4_hvc1` | `hevc_aac.mp4` | Stratos's with `-tag:v hvc1` | `hvc1` |
| `stratos-hevc_hvc1_mp4` | `hevc_aac_hvc1.mp4` | Stratos's | `hvc1` |

Commands are those of `README-h264-audio.md` (Jellyfin's: `-codec:v:0 copy`; Stratos's: `-c:v copy`), with `-tag:v hvc1`
after the video copy option when the folder says so. Each run is one 0.2 s segment. Measured: `packets.json` is the same with
and without the tag; only the init's sample entry changes. a spike script wrote them.
