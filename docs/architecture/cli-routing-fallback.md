<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Command line, routing and fallback

**Status: served** for six command families on `linux-x64`. Capability queries, hardware families, images and the
other families of [COVERAGE "Command families"](../COVERAGE.md#command-families-compatible-command-line-e-03) are
planned; today they go to the fallback.

How the `sme` program reads an FFmpeg-style command, decides whether it serves it, and hands everything else to a real
FFmpeg. Sources: E-03, E-05, E-06, E-12, E-14, E-15, E-17; code in `crates/sme-cli` (`args.rs`, `route.rs`, `fallback.rs`, `handover.rs`,
`report.rs`, its [README](../../crates/sme-cli/README.md)); cards in steps
1 and 8.

## The program — Served

- One binary, `sme`. A server sets its FFmpeg path to it (the **front door**). Stratos runs its jobs this way.
- **Probe mode:** started as `sme-probe`, or as `sme probe …`, the arguments are ffprobe's (E-03). Nothing we ship is
  named `ffprobe` or `ffmpeg`.
- The archive holds `sme` only. A second copy named `sme-probe`, which E-03 says is shipped too, comes with card
  REL-01 (E-17): **planned**.

## Parse and route — Served

```mermaid
flowchart LR
    args["Arguments"] --> parse["Parser: typed command line<br/>global options, inputs, outputs"]
    parse -- "does not parse" --> fb["Fallback"]
    parse --> route["Route: try each family's allow-list"]
    route -- "an option or value outside every list" --> fb
    route -- "handled (family)" --> plan["Plan: open the input,<br/>check codecs, maps and muxer shape"]
    plan -- "not proven" --> fb
    plan --> run["Run"]
```

1. **Parser** (`args.rs`, `stream_spec.rs`). The arguments become a typed **command line**. Nothing is executed and
   nothing reaches a shell. An argument that is not valid UTF-8 still reaches the fallback unchanged.
2. **Route** (`route.rs`). A **family** accepts a command only when every option and every value is on its
   **allow-list**. The first reason found (`FallbackReason`) is recorded. A route is a decision, not a result:
   a **handled** command can still fall back at the plan step.
3. **Plan** (`remux_mode.rs`, `progressive_mode.rs`, `subtitle_mode.rs`, `x264_line.rs`). The input is opened and
   checked: container, codecs, stream maps, the **muxer shape**. A shape that is not proven equal to the reference
   ends here with `NotRun`, before any file is written, and the fallback takes the command.
4. **Run.** `sme-media` does the work. When it ends well, the run is **served**.

### Families the route knows — Served

| Family | What the server asked for | Page |
|---|---|---|
| Probe | ffprobe JSON of one input | [Probe and containers](probe-containers.md) |
| Direct-stream HLS | Remux to HLS with fMP4 segments; Jellyfin's shape, Stratos's shape and the hybrid | [Remux and HLS](remux-hls.md) |
| The same line with audio re-encoded (AC-3 or AAC) or video through libx264 (GPL build) | Transcodes ride on the HLS family's route | [Codecs and transcoding](codecs.md) |
| Progressive MP4 | Jellyfin's progressive direct play as one fragmented MP4 | [Remux and HLS](remux-hls.md) |
| Subtitle to SubRip | An external text subtitle file converted to `.srt` | [Subtitles](subtitles.md) |
| Subtitle extraction | Embedded text tracks copied to their own files | [Subtitles](subtitles.md) |
| Subtitle re-encoding | Stratos's line: one embedded text track to WebVTT, SubRip or ASS | [Subtitles](subtitles.md) |

Exactly which options, values and inputs each family accepts is in [SERVED.md](../SERVED.md). That file changes with
every build; this page does not repeat it.

### Where input and output may be — Served

A local path or a `file:` URL, for inputs and outputs. An `http://` input only from a loopback IP literal
(**loopback input**), read with `Range` requests. Any other URL is planned ([network and live](network-live.md)).

## What a served run prints and returns — Served

- **Nothing on stderr.** FFmpeg's stats line is not reproduced.
- **`-progress`:** one **progress block** at the end of the run (`progress=end`). No `progress=continue` blocks yet.
- **Exit code 0** when done. A run that fails after it started writing ends with exit 1 and a one-line reason,
  unless the mid-run hand-over applies ([remux and HLS](remux-hls.md)).
- **`-n` in place of `-y`** is served on every family that takes `-y`.

## The fallback — Served (transitional, E-05)

- A command `sme` does not serve goes **unchanged** to the FFmpeg named by `SME_FFMPEG_PATH`; a probe goes to the
  ffprobe named by `SME_FFPROBE_PATH`. On Unix that program replaces the `sme` process, so its output, exit code and
  signals are its own.
- The paths come from the administrator's environment only. `sme` does not search `PATH` and refuses to run itself as
  the fallback ([security](security.md)).
- Without a configured fallback, `-version` answers with SME's own version and every other unserved command fails
  closed with exit 125 (`EXIT_FALLBACK_UNAVAILABLE`), which is not an FFmpeg code.
- **End state:** no fallback. It is removed for a server when that server's COVERAGE rows are complete on every
  supported platform (E-05, E-12). Non-free libraries such as fdk-aac are the stated exception: a server that needs
  them keeps the fallback for those cases (E-12).

## `SME_REPORT` — Served

With `SME_REPORT=<file>`, each run appends one JSON line: `mode` (`served` or `fallback`), the family, the reason code,
a hash of the arguments. No paths, values or URLs. Stratos reads it to count what still needs FFmpeg. The reason codes
are listed at the end of [SERVED.md](../SERVED.md). A run that failed with exit 1 is written as `served` today; card
CLI-06 gives it `mode: failed` (E-17): **planned**.

## Capability queries and the `-version` banner — Planned (CLI-02, E-15)

- Jellyfin decides its whole pipeline from start-up queries: `-version`, `-decoders`, `-encoders`, `-filters`,
  `-hwaccels`, and option probes. Today `sme` forwards all of them to the fallback, so the answers are the real
  FFmpeg's.
- E-03 allows one compatibility line once `sme` answers `-version` itself: `ffmpeg version 8.1.3-sme (…)`, the only
  exception to the naming rule, to be revisited at v1.5.
- An answer must list only what `sme` serves. Listing a filter such as `tonemapx` switches a whole Jellyfin pipeline
  on.
- **The rule (E-15):** while a fallback is configured the queries stay forwarded. Without one, `sme` answers them
  itself, and the lists are generated from the route tables of that build (default or GPL), so a name appears only
  when a served line uses it.
- Goldens of the reference's answers exist (`corpus/golden/capabilities/`), with tests against them (CLI-02 is
  in progress).

## Families not started — Planned

Each is a row in COVERAGE "Command families" with its research section and argument vectors, and a card in
step 8 unless another step is named:

- keyframe probe (CLI-07); single image (CLI-08); trickplay frames (CLI-09);
- attachments (SUB-05, step 7); audio normalisation scan (CLI-10);
- hardware transcodes (VA-API, QSV, NVENC, VideoToolbox, AMF, RKMPP, V4L2 M2M), tone-mapping variants, subtitle
  burn-in ([GPU and filter plane](gpu-filters.md); steps 6 and 7);
- live TV recording (CLI-13), concat input for disc folders (CLI-11);
- stdin control (`q`, `p`, `u`) and job life-time (CLI-12): Jellyfin stops and throttles a job this way.

## Other servers — Planned and Later

- **Jellyfin** is the first target of the command shapes (E-03). The shapes are learned from its source, read only,
  never copied. No real Jellyfin server has been run against `sme` yet. Card CLI-14 runs one after the capability
  queries are answered, and there is no public claim of Jellyfin support before it (E-14).
- **A probe-path setting for Jellyfin** (CLI-05): Jellyfin derives the probe path from the FFmpeg path. E-03 lists the
  steps; the pull request to Jellyfin needs approval and waits.
- **Server mode** (one long-running process, pacing, seek without restart): **Later** (E-14). It starts after the
  first GPU path with a design card (SRV-01) and a protocol draft for Stratos, before any code. The compatible
  command line stays the primary interface.
