<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Opus packets without `BlockDuration`

`crates/sme-media/tests/fixtures/h264_opus_nobd.mkv` (4428 bytes) is `h264_opus.mkv` with the Opus track's
`BlockDuration` elements removed by `scripts/corpus/opus_no_block_duration.py`: a block group that holds a Block, a
BlockDuration and nothing else becomes a SimpleBlock; a block group with other children (the `DiscardPadding` of the last
packet) stays a BlockGroup without its BlockDuration. Cues and SeekHead are dropped (their offsets would move); the
video track and every Opus payload are unchanged. Its V01 ffprobe golden: `corpus/golden/fixtures-ffprobe/h264_opus_nobd.mkv.json`.

Reference's HLS output (jellyfin-ffmpeg 8.1.3-1, a spike script): `jellyfin-h264_opus_nobd_mkv/` (Jellyfin's
command) and `stratos-h264_opus_nobd_mkv/` (Stratos's command), each with the playlist, `init.mp4`, the segments and
`packets.json`.

Audio packet durations (samples at 48 kHz, from `ffprobe -show_packets` of init + segment, in packet order):

| Input | Durations (samples) | Last packet |
|---|---|---|
| `h264_opus.mkv` (with `BlockDuration`, Jellyfin golden `jellyfin-h264_opus_mkv`) | 1008, 960 × 9, 336 | 336 (the BlockDuration) |
| `h264_opus_nobd.mkv`, Jellyfin's command | 1008, 960 × 10 | 960 (the default packet duration) |
| `h264_opus_nobd.mkv`, Stratos's command | 1008, 960 × 10 | 960 |

So the reference writes 960 samples (20 ms, the default Opus packet duration) for a packet without a BlockDuration, and
takes the BlockDuration when there is one. The first packet's 1008 is the pre-skip packet of the file, the same in all rows.

Not run: the hybrid and live shapes of T64 (`SERVED.md` names them), because no command text for them is in the repo;
the card's four shapes are therefore two here.
