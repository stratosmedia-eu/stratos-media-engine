<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Remux and HLS

**Status: served** for copy lines from MP4/MOV and Matroska/WebM to HLS with fMP4 segments and to one progressive
fragmented MP4, with input seeks. **Planned:** MPEG-TS segments, live HLS output, TS and HLS input, Matroska output.

How `sme` moves encoded streams into another container without re-encoding (a **remux**), which is what a server asks
for on **direct stream**. Sources: E-06, the "remux first" priority (2026-10-30); code in
`crates/sme-media/src/remux/`, `fmp4/`, `hls_playlist.rs` and `crates/sme-cli` (`remux_mode.rs`,
`progressive_mode.rs`, `handover.rs`); rules in
PROBE-05-hls-rules.md; the served shapes in
[SERVED.md](../SERVED.md).

## The pipeline — Served

```mermaid
flowchart LR
    src["Packet source<br/>mp4_source or mkv_source"] --> seek["Input seek (-ss):<br/>the reference's key frame choice"]
    seek --> build["Track setup: sample entries,<br/>time scales, edit lists, btrt"]
    build --> segm["Segmenter: cut at the first video key frame<br/>at or after each -hls_time target"]
    segm --> frag["fMP4 writer: init segment,<br/>moof + mdat per segment"]
    frag --> pl["Playlist writer:<br/>VOD or event playlist"]
    frag --> prog["Progressive: one fragmented MP4"]
```

- **Streamed.** The run reads the source as it writes. The first segment of a Matroska film appears in about 0.2 s
  on Stratos's test server (it took 8 to 20 s before the run was streamed).
- **Equal to the reference.** The playlist and every segment equal the reference's by packets, and for most shapes
  byte for byte. The init segment differs only in the encoder tag, which `sme` does not write.
- **No decoder and no native library** on a copy line: the whole path is safe Rust in both builds.

## Direct-stream HLS — Served

| Part | What is served |
|---|---|
| Shapes | Jellyfin's command, the **Stratos command** and the hybrid of the two (**muxer shape**) |
| Input | MP4/MOV and Matroska/WebM; local path, `file:` URL or loopback HTTP |
| Video copy | H.264, HEVC (`hvc1` and `hev1`), AV1, VP9 (VP9 from WebM/Matroska) |
| Audio copy | AAC, AC-3, E-AC-3, Opus, MP3, FLAC; any audio track; audio-only HLS (`-vn`) |
| Stream maps | `-map 0:v:0 -map 0:a:<n>` and the **absolute map** form; `-sn`, `-dn` |
| Playlist | VOD or **event playlist**, `-hls_time`, `-start_number`, `%d` segment names, `.mp4` or `.m4s` |
| Timestamps | `-copyts`, `-avoid_negative_ts disabled`, `-output_ts_offset` (**output timestamp shift**) |

Each cell has limits (which codec in which container, which options together). SERVED.md lists them with the fixtures
and counts they were measured on. Anything outside goes to the fallback before a file is written.

## Seeks — Served

- **Input seek** (`-ss` before `-i`): the video starts at the key frame the reference would choose, the audio at the
  matching sample. Served on MP4/MOV and on Matroska/WebM, in every shape.
- **Matroska:** the seek reads the Cues. A file without Cues is streamed from the start up to the target, without
  reading the whole file first.
- **Open GOP** sources keep the B-frames before the seek point, as the reference does with `-copyts`.
- **Seek restart:** a server seeks further by starting a new job with `-ss` and `-start_number`. `sme` serves that
  command like any other; it holds no state between runs.
- **Output seek** (`-ss` after `-i`) is not served.

## Progressive MP4 — Served

Jellyfin's progressive direct play: one fragmented MP4 (`-f mp4 -movflags frag_keyframe+empty_moov+delay_moov`) with
the same inputs, codecs and seeks as the HLS remux. Byte-identical to the reference except its `udta` box. Matroska
output and other `movflags` fall back.

## Mid-run hand-over — Served

A streamed run can meet a broken cluster after segments exist. Then `sme` restarts the **fallback** at the first
segment not yet written (`-ss` at that key frame, `-start_number` of that segment), keeps its own init segment, and
merges the two playlists. The player sees one stream. When the hand-over is not proven for a command (shifted
timestamps, no key frame known, no fallback configured) the run ends with exit 1. Design:
S31-midrun-handover.md.

When the fallback is gone, this path needs a successor: resync inside `sme` as the reference does (**Later**, with
E-05's end state).

## Known difference — Planned (VID-06)

An MP4 with negative composition offsets and no edit list is served on Jellyfin's copy line, but the decode times
differ from the reference's under `-copyts`. The card VID-06 in step 1 matches
it or sends the shape to the fallback. It is the one known case where a served output is not equal.

## Planned

| Part | Card or epic | Note |
|---|---|---|
| HLS with MPEG-TS segments; a TS muxer | TS-05 (step 3) | No muxer code yet. Reference goldens exist (`corpus/golden/hls/h264_aac_ts/`) |
| MPEG-TS as a remux source; MPEG-PS and FLV after their probes | TS-04 (step 3); design A7 | Readers built, not served; need stream analysis ([probe and containers](probe-containers.md)) |
| HLS playlists as input | COVERAGE "HLS" | Falls back today |
| Live HLS output: sliding window, `delete_segments`, `append_list`, low latency | LIVE-04 (step 5) | [Network and live](network-live.md) |
| `progress=continue` blocks during a run | CLI-12 (step 8) | Only the final block is written today |
| Dolby Vision remux with its metadata-stripping bitstream filters | no card yet (MENG-R1 R1.3 §6) | The probe reads the DV configuration in MP4; the remux is not in SERVED.md |
| Matroska content encodings (header stripping) | COVERAGE | Refused today |
| Stdin control (`q`, `p`, `u`): stop and throttle a running job | CLI-12 (step 8) | Jellyfin and Stratos stop jobs this way |

## Later

- **Remux inside a player** (MKV to fMP4 on the device): COVERAGE "Player needs" (E-14).
- **Seek inside a running job** and an in-memory segment buffer: part of server mode (E-14; card SRV-01).
