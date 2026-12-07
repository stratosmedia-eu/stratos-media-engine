<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Subtitles

**Status: served** for plain-text subtitles on three command families: external file to SubRip, extraction of
embedded text tracks, and re-encoding of one embedded track to WebVTT, SubRip or ASS. **Built, not served:** several
format readers. **Planned:** styled text, character-set conversion, bitmap subtitles, burn-in.

How `sme` reads, converts and (later) draws subtitles. Sources: E-05, E-09, E-12, E-23; code in
`crates/sme-media/src/subtitles/` and `crates/sme-cli/src/subtitle_mode.rs`; rows in
[COVERAGE "Subtitles"](../COVERAGE.md#subtitles); the served shapes in [SERVED.md](../SERVED.md); cards in
step 7.

## The three served families

```mermaid
flowchart LR
    ext["External text file<br/>srt, vtt, smi, lrc, pjs, sub, txt"] --> rd["Format reader"] --> srt["SubRip writer"] --> out1["one .srt file"]
    emb["Embedded text track<br/>Matroska or MP4"] --> cp["Extraction: packets as stored"] --> out2[".srt or .ass per track"]
    emb --> re["Re-encoding"] --> out3["WebVTT, SubRip or ASS"]
```

| Family | Whose line | Served for |
|---|---|---|
| External text file to SubRip | Jellyfin (`-c:s srt <out>.srt`) | SubRip, WebVTT, SAMI, MicroDVD, LRC, SubViewer 1 and 2, PJS, MPL2 input |
| Extraction of embedded text tracks | Jellyfin (`-map 0:N -c:s copy` or `srt`, several outputs in one command) | SubRip and ASS tracks in Matroska; plain `mov_text` in MP4/MOV |
| Re-encoding one embedded track | Stratos (`-map 0:N -c:s webvtt`, `subrip` or `ass`; 1 to 64 outputs in one run) | SubRip, ASS and WebVTT tracks in Matroska; `mov_text` in MP4/MOV; local or loopback HTTP input |

**The plain-text rule — Served.** A subtitle line is served only when the output is the reference's byte for byte.
Today that holds for plain text: no markup, no entities, no ASS override blocks, no spaces at line ends. Any cue
outside the rule sends the whole command to the fallback before a file is written. All tracks of one command are
prepared before the first file is written, so a command is served whole or not at all.

The measured counts per format (files identical, files left to the fallback, none different) are in SERVED.md.

## Format readers

| Reader | Status |
|---|---|
| SubRip, WebVTT, ASS, SAMI, MicroDVD, LRC, SubViewer 1 and 2, PJS, MPL2 | **Served** through the families above, plain text only (SSA tracks fall back) |
| VPlayer, AQTitle | **Built, not served**: the last cue has no end, and the reference writes a wrapped 32-bit duration for it (SUB-03) |
| STL (Spruce), MPSub, JACOsub, RealText, SCC | **Built, not served**: parsers compared with the reference, not wired (SUB-03) |
| PGS track in the probe; Matroska attachment streams in the probe | **Served** (probe only) |

## Planned

| Part | Path | Card or row |
|---|---|---|
| Styled text: markup, entities, ASS styles and override blocks in conversions | extend the readers and writers until equal to the reference | SUB-01 |
| Character-set conversion (`-sub_charenc` other than UTF-8) | ported or a Rust crate after a licence check | SUB-02 |
| Bitmap subtitles: PGS, DVB, VobSub (extract, burn in) | ported readers and decoders | SUB-04, SUB-07 |
| Attachments (`-dump_attachment`, fonts for ASS) | ported | SUB-05 |
| Burn-in of text subtitles (software) | libass called through `sme-ass-sys` first (E-23); its port `sme-ass` is the first of E-09's later ports | SUB-06 |
| Font shaping and lookup for `sme-ass` | existing Rust crates after a licence check: rustybuzz, unicode-bidi, fontdb and others (E-12) | PORT-01 (later) |
| Burn-in on hardware frames, `sub2video` | jellyfin-ffmpeg's patches, ported | GPU-03; [GPU and filter plane](gpu-filters.md) |

**Burn-in starts with native libass (E-23),** as video started with x264: equal output from the first day, in a build
that carries libass and its native dependencies (HarfBuzz, FriBidi, FreeType, fontconfig). The port `sme-ass` then
replaces it. A subtitle file is hostile input: until the port, libass's C reads those bytes
([security](security.md)).

## Not SME's job

TTML and JSON subtitle outputs are written by Jellyfin's own code, not by FFmpeg (COVERAGE status `no`).

## Later

Styled subtitle rendering and bitmap rasterising inside a player (COVERAGE "Player needs", E-14).
