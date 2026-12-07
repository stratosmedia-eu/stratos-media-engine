<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# SME architecture overview: the target design

**Status: design spec, written 2026-11-13 at `sme` 0.1.50 and brought in line with the decisions E-13 to E-30 on
2026-11-14.** A small part of the target is served today; most of it is
planned. Every page says which is which. **Planned means unavailable:** a planned path does not exist in `sme`, a
command that needs it goes to the fallback, and its shape may still change before its card is built. The only statement
of what works is [`docs/SERVED.md`](../SERVED.md).

This is the entry page of the design spec. It shows how the parts of the Stratos Media Engine (SME) fit together when
the engine is complete. The rules live in the decisions (DECISIONS.md, cited as
E-xx), the row-by-row state in the coverage matrix ([COVERAGE.md](../COVERAGE.md)) and the work in the plan
(the board and the epic files). The spec links to them and does not repeat them. **Where
the spec and a decision differ, the decision wins.** Words are used as in the
glossary. The 33 questions this spec raised were answered on 2026-11-13;
the answers are the decisions E-13 to E-30.

## How to read the status marks

| Mark | Meaning |
|---|---|
| **`served`** | `sme` answers it with its own code on the RIDs in **Done on** (`linux-x64` today), backed by measured comparison tests in [`docs/SERVED.md`](../SERVED.md); a partly served row says `served` and names in **Notes** what falls back. Scored 1 in [`PROGRESS.md`](../PROGRESS.md). |
| **`built`** | Code on `main` with tests, not reachable from any `sme` command: `sme` does not route to it yet. Do not rely on it. Scored 0. |
| **`called`** | A native library does it through a `-sys` crate (E-11). Scored 0. |
| **`planned`** | Designed in a decision, a spec or a card; not built. Unavailable; commands fall back. Scored 0. |
| **`later`** | After the fallback is gone for servers, or only on real need (E-14, E-30). Mentioned, not designed. Scored 0. |
| **`no`** | Decided not to support; left out of the total in [`PROGRESS.md`](../PROGRESS.md). |

In prose, a part can carry two marks, for example "Served for MP4 and Matroska; MPEG-TS planned". In
[`COVERAGE.md`](../COVERAGE.md), each row carries one word from the table above (E-19), and **Done on** lists only RIDs
(`linux-x64` for `served` today, `—` otherwise; dates stay in **Notes**).

## What SME is

SME is the media engine of the Stratos ecosystem, in its own repository so that other media servers can use it too
(Stratos D-31, E-01 to E-30).

- **A drop-in switch for jellyfin-ffmpeg** (E-12). A media server points its FFmpeg path at the `sme` program and
  nothing else changes: the same command lines, the same output files, the same exit codes and probe output.
- **Memory-safe handling of hostile media files** ([security](security.md)). Every parser is Rust without `unsafe`.
  Most FFmpeg CVEs are parser bugs; this is the main reason SME exists next to FFmpeg.
- **Proven, never guessed** (E-03). `sme` serves a command only when its output is measured equal to the reference
  build's. Everything else goes unchanged to a real FFmpeg, the **fallback**, decided before any output exists.
- **The fallback is transitional** (E-05). It disappears component by component as the coverage rows complete.
- **Privacy first** (Stratos D-25). No telemetry and no network on its own. `sme` opens only the inputs and outputs the
  command line names.
- **LGPL-2.1-or-later**, with a separate GPL build for GPL parts such as x264 (E-01, E-11).

SME is not a media server, not a player and not "all of FFmpeg". Its scope is what media servers and players really use,
measured by the coverage matrix (E-05).

## The four planes

| Plane | Language | What it does | Today |
|---|---|---|---|
| **Control plane** | Rust (`sme-media`, `sme-cli`) | Probing, demuxing, muxing, HLS, subtitles, the ported codecs, the command line | Served for the paths in SERVED.md |
| **Connector** | C# (`StratosMedia.Engine`) over the C ABI (`sme-ffi`) | A .NET API over the native library; parses no media (E-07) | Built for probing; package not published |
| **GPU and filter plane** | Rust (`sme-gpu`) | Zero-copy hardware frames, tone mapping, subtitle compositing | Planned; the crate is empty |
| **Data plane** | Native libraries, called | Codec libraries with their assembly, hardware drivers (E-09, E-11) | libavcodec's H.264 decoder and libx264 are called in the GPL build |

```mermaid
flowchart TB
    subgraph callers["Callers"]
        srv["Media servers: Stratos, Jellyfin"]
        net["Other .NET programs"]
        other["Other languages"]
    end
    srv -->|"FFmpeg-style command line"| cli["sme program (sme-cli)"]
    net --> con["Connector: StratosMedia.Engine (C#)"]
    con -->|"LibraryImport"| ffi["C ABI: libsme_native (sme-ffi)"]
    other --> ffi
    cli --> media["Control plane: sme-media<br/>probe, demux, mux, HLS, subtitles, ported codecs"]
    ffi --> media
    cli -->|"commands it does not serve"| fb["Fallback: a real FFmpeg (transitional)"]
    media --> gpu["GPU and filter plane: sme-gpu (planned)"]
    media --> sys["sme-*-sys crates: the only unsafe calls"]
    gpu --> sys
    sys --> data["Data plane: codec libraries and hardware drivers"]
```

Dependencies point inward: the program and the connector depend on the core, never the other way. The GPL build
depends on the default build, never the reverse (E-01).

## How a command flows

Every run of `sme` takes this path. The detail is on the [command line page](cli-routing-fallback.md).

```mermaid
flowchart TD
    A["A server runs sme with FFmpeg-style arguments"] --> B{"Started as sme-probe<br/>or as sme probe?"}
    B -- "yes" --> P1["Probe mode: ffprobe's arguments"]
    P1 --> P2["sme-media probes the input"]
    P2 --> P3{"Missing-field gate empty?"}
    P3 -- "yes" --> PS["Served: ffprobe JSON on stdout"]
    P3 -- "no" --> PF["Fallback: the ffprobe at SME_FFPROBE_PATH"]
    B -- "no" --> C["Parse into a typed command line"]
    C --> D{"Route: does one family's<br/>allow-list accept every option and value?"}
    D -- "no" --> F["Fallback: the FFmpeg at SME_FFMPEG_PATH,<br/>arguments unchanged"]
    D -- "yes: handled" --> E["Plan: open the input, check codecs and shapes"]
    E -- "not proven, nothing written" --> F
    E -- "ok" --> R["Run in sme-media: demux, copy or transcode, mux"]
    R -- "done" --> S["Served: exit 0"]
    R -- "HLS remux fails after segments exist" --> H["Mid-run hand-over: the fallback restarts<br/>at the first segment not written"]
    R -- "fails otherwise" --> X["Exit 1 with a one-line reason"]
```

With `SME_REPORT` set, every run appends one line that says `served` or `fallback`, the family and the reason, without
paths. The share of `served` lines is the measure of how far the fallback has gone.

## Map of the pages

| Area | Page | Today |
|---|---|---|
| The `sme` program, routing, families, the fallback, capability queries | [Command line, routing and fallback](cli-routing-fallback.md) | Six families served; capability queries forwarded |
| Probe mode, container readers, header ports, stream analysis | [Probe and containers](probe-containers.md) | MP4/MOV, Matroska/WebM and 38 more file formats served; 50 header ports built, not served; MPEG-TS, AVI, FLV planned |
| Copy lines to HLS and progressive MP4, seeks, muxers | [Remux and HLS](remux-hls.md) | fMP4 HLS and progressive fMP4 served; TS output and live HLS planned |
| Ported codecs, called libraries, the GPL build, transcode lines | [Codecs and transcoding](codecs.md) | AC-3, AAC and libx264 lines served; hardware and other codecs planned |
| Text and bitmap subtitles: convert, extract, burn in | [Subtitles](subtitles.md) | Plain-text conversion and extraction served; bitmap and burn-in planned |
| Hardware frames, tone mapping, GPU filters | [GPU and filter plane](gpu-filters.md) | Planned |
| The C ABI and the NuGet connector | [C ABI and connector](c-abi-connector.md) | Probe API built; package unpublished |
| URLs on the command line, live TV, cameras | [Network and live input](network-live.md) | Loopback HTTP served; the rest planned |
| The reference build, goldens, comparison, fuzzing, the gate | [Proof and testing](proof-testing.md) | Gate in use on every push; FATE planned |
| Hostile files, limits, `unsafe`, the fallback's safety | [Security](security.md) | Rules in force |
| Archives, the GPL archive, versions, RIDs, Stratos as first user | [Release and packaging](release-packaging.md) | `linux-x64` archives built and mailed; other RIDs and NuGet planned |
| Upstream fixes, forks, handing ports to the community | [Contributing back](contributing-back.md) | Three C patches prepared, none sent |

## Rules that hold everywhere

1. **Exact or fallback** (E-03). `sme` never guesses an argument's meaning and never drops one. A family accepts
   options and values from an **allow-list**; anything else sends the whole command to the fallback.
2. **Decide before writing.** Whether `sme` serves a command is decided before any output file exists. The one
   exception is the mid-run hand-over of a streamed HLS remux, which is designed and tested
   ([remux and HLS](remux-hls.md)).
3. **Measured against the reference build** (E-12). A path becomes served when its output equals the reference
   jellyfin-ffmpeg 8.1.3-2 on goldens and on the reviewer's own variants, with the tolerance stated
   ([proof and testing](proof-testing.md)).
4. **Every media file is hostile** ([security](security.md)). A malformed file is a normal result with an offset and
   a short reason. It never crashes, hangs or leaks.
5. **`unsafe` only in leaf crates** (E-02, E-11). Parsers, muxers, ported codecs and the program forbid it.
6. **Only C is ported; assembly stays native** (E-09). Ports are proven against the reference run with `-cpuflags 0`.
7. **Ported code carries provenance** (E-01). Each port keeps the upstream copyright, names its source file and
   commit, and has a row in [`UPSTREAM.md`](../../UPSTREAM.md) (278 files today).
8. **No network on its own** (Stratos D-25, E-12). A URL is opened only when the command line names it.
9. **Nothing is named `ffmpeg`** (E-03). The one exception is the `-version` banner line, decided in E-03.
10. **Fast enough or fallback** (E-16). A served transcode path meets the speed bar and states its measured speed.
11. **The decisions are the source of truth.** A decision changes only by an explicit new decision.

## Order of work

The work is nine steps in order (E-30). The board says which is current; each step
file holds its cards with full text.

| # | Step | Pages it builds |
|---|---|---|
| 1 | Close-out: the one unequal output, FATE, one status vocabulary, `sme-ffi`, the run report, scheduled fuzzing | [proof](proof-testing.md), [command line](cli-routing-fallback.md), [C ABI](c-abi-connector.md) |
| 2 | Audio sources: AAC, TrueHD and DTS-HD decoders | [codecs](codecs.md) |
| 3 | Stream analysis and MPEG-TS | [probe and containers](probe-containers.md), [remux and HLS](remux-hls.md) |
| 4 | Software video, wider: the speed bar, more sources, 10-bit, deinterlace, tone mapping | [codecs](codecs.md) |
| 5 | Live input | [network and live](network-live.md) |
| 6 | The first GPU path: VA-API | [GPU and filter plane](gpu-filters.md) |
| 7 | Subtitles complete | [subtitles](subtitles.md) |
| 8 | The remaining Jellyfin families, then a real Jellyfin run | [command line](cli-routing-fallback.md) |
| 9 | Packaging and going public | [release and packaging](release-packaging.md) |

Inside a step the order follows Stratos's measured fallback counts, and every shape is served in Jellyfin's form too
(E-14). The milestones the steps reach are in the roadmap.

## Later, not part of this spec beyond a mention

- **Player use** (E-05): decoding for display, seek and clock sync, client-side tone mapping, 32-bit TV targets. The
  14 "Player needs" rows of COVERAGE stay; no cards until the fallback is gone for the server commands (E-14).
- **Server mode**: one long-running `sme` process with pacing, seek without restart and typed telemetry. An idea from
  Stratos's transcoding measurement (TRN-M1). It starts after the first GPU
  path with a design card and a protocol draft, before any code (E-14; card SRV-01).
- **Second-round formats** in our own code and the remaining libraries of jellyfin-ffmpeg's build (E-05 round 2, E-12).
- **Rust crates on crates.io** and the release-only mirror for the FFmpeg community (E-04, E-10).
