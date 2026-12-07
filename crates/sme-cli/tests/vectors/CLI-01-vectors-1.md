<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# CLI-01 · Argument test vectors 1: probe and capability

20 concrete command lines for the `sme` argument parser (CLI-01), with the route the first slice must take (E-06):
`handled` (SME parses and answers in its own code) or `fallback` (the arguments go unchanged to the configured FFmpeg,
E-03). Placeholders: `<in>` is an input file, `<host>` a host name; the names are examples.

Sources: [MENG-R1-R1.3.md §5.1 and §5.2](../../docs/spikes/MENG-R1-R1.3.md) (the probe and keyframe skeletons), the
capability queries of R1.3 §4 and [MENG-R1.md](../../docs/spikes/MENG-R1.md) "Recommendation" item 2 (queries go to the
fallback during the transition), and E-06 in [DECISIONS.md](../DECISIONS.md) (families handled: probing of MKV/WebM and
MP4/MOV, and direct-stream remux to HLS/fMP4).

**Route rule used here:** a probe of an MKV, WebM, MP4, MOV or M4A file with the Jellyfin probe skeleton is `handled`;
any other input type, any network input, any option outside the R1.3 probe skeleton, the keyframe probe (an opt-in task
in Jellyfin, not in the slice) and every capability query is `fallback`.

**Program name:** the probe lines say `ffprobe`, as Jellyfin runs it (R1.3 §5.1). How SME exposes the probe under a
program name is open (CLI-01 decision); the route column does not depend on it.

| # | Command line | Family | Expected route | Reason / source |
|---|---|---|---|---|
| V01 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_chapters -show_format -i <in.mkv>` | probe, library scan | handled | R1.3 §5.1 skeleton, MKV |
| V02 | `ffprobe -analyzeduration 3000000 -v warning -threads 0 -print_format json -show_streams -show_chapters -show_format -i <in.mp4>` | probe, live open (3 s) | handled | R1.3 §5.1 live open, MP4 |
| V03 | `ffprobe -analyzeduration 3000000 -probesize 5000000 -v warning -threads 0 -print_format json -show_streams -show_format -i <in.webm>` | probe, WebM with probe size | handled | R1.3 §5.1 skeleton `[-probesize N]`, WebM is Matroska |
| V04 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -i <in.m4a>` | probe, audio MP4 | handled | R1.3 §5.1, MP4/M4A family |
| V05 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_chapters -show_format -i <in.mov>` | probe, QuickTime | handled | R1.3 §5.1, MOV is the MP4 family |
| V06 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -i <in.mka>` | probe, Matroska audio | handled | Matroska family (E-06) |
| V07 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -i <in.ogg>` | probe, Ogg | handled | Served (Ogg Vorbis and Opus; other Ogg codecs and chained files fall back inside the probe, with a reason) |
| V08 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -i <in.ts>` | probe, MPEG-TS | handled | TS-03a routes to the probe. Stable audio-only programs can be answered in Rust |
| V09 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -i <in.vob>` | probe, DVD VOB (one run per `.vob`) | handled | R1.3 §5.1; TS-06 answers supported program streams and delegates unsupported shapes |
| V10 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -i <in.m2ts>` | probe, Blu-ray | handled | R1.3 §5.1 selects the first .m2ts. TS-03a answers supported audio-only programs and defers video to ffprobe |
| V11 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -show_frames -only_first_vframe -i <in.mkv>` | probe, HDR10+ frame side data | fallback | `-only_first_vframe` is jellyfin-ffmpeg only (R1.3 §5.1, P0066); frame probing is not in the slice |
| V12 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -rtsp_transport tcp -i rtsp://<host>/stream` | probe, network input | fallback | D-25: SME opens only the inputs it is given, and RTSP is a network protocol (R1.3 §5.1 extra args) |
| V13 | `ffprobe -fflags +genpts -v error -skip_frame nokey -show_entries format=duration -show_entries stream=duration -show_entries packet=pts_time,flags -select_streams v -of csv <in.mkv>` | keyframe probe (F3) | handled | R1.3 §5.2: the ffprobe keyframe run is an opt-in scheduled task, never at playback; **handled since CLI-07** from the packet index of MP4 and Matroska, and files the index cannot answer exactly go to ffprobe |
| V14 | `ffprobe -v warning -threads 0 -print_format json -show_streams -show_format -i "concat:<a.mp4>\|<b.mp4>"` | probe, concat protocol | fallback | Concat generation is a different input type (R1.3 §5.1, `ME:1327`) |
| V15 | `ffprobe -v warning -print_format json -show_streams -select_streams a -i <in.mkv>` | probe, `-select_streams` | fallback | R1.3 §5.1: Jellyfin does not use `-select_streams`; not in the probe subset |
| V16 | `ffmpeg -version` | capability | fallback | Capability queries go to the fallback (MENG-R1 recommendation 2) |
| V17 | `ffmpeg -hide_banner -encoders` | capability | fallback | Same; output parsed later (golden file) |
| V18 | `ffmpeg -hide_banner -hwaccels` | capability | fallback | Same |
| V19 | `ffmpeg -hide_banner -h filter=scale_vaapi` | capability (filter help) | fallback | R1.3 §4 filter option probe (`EV:157-168`); same rule |
| V20 | `ffprobe -loglevel quiet -f lavfi -i nullsrc=s=1x1:d=1 -only_first_vframe` | capability (ffprobe feature check) | fallback | R1.3 §4 feature check (`EV:571-574`); a build check, not a probe of a file |

## Counts

- `handled`: 11 (V01–V10, V13)
- `fallback`: 9 (V11–V12, V14–V20)

## Uncertain

- V03 and V06 use `-probesize 5000000`, a value Jellyfin's code may not use; the flag is in the skeleton, the value is an example.
- V05 (`.mov`) is treated as the MP4 family; whether SME's first slice accepts `.mov` by extension or by content is for CLI-01 to decide.
- V14 is `fallback` by the route rule above; a later decision could move concat into the slice.
- The route of each vector is the expected one under E-06; no SME code exists yet, so none of these was run.
