<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Probe and containers

**Status: served** for MP4/MOV, Matroska/WebM and 38 more file formats in the probe, each for the shapes
[SERVED.md](../SERVED.md) lists. **Built, not served:** 50 header ports and the MPEG-TS, MPEG-PS and FLV readers.
**Planned** (step 3): stream analysis, MPEG-TS, MPEG-PS, AVI, FLV and the Ogg shapes left.

How `sme` reads containers and answers a probe. Sources: E-06, E-07, E-12, E-13, E-18; code in `crates/sme-media`
(`probe.rs`, `mp4/`, `matroska/`, the `*_header.rs` and `*_probe.rs` files) and `crates/sme-cli` (`probe_mode.rs`,
`probe_json.rs`); rows in [COVERAGE "Containers"](../COVERAGE.md#containers-demux--mux); cards in
step 3.

## The probe path — Served

```mermaid
flowchart LR
    cmd["sme probe -show_format -show_streams …"] --> detect["Detect the container<br/>by content, as the reference scores it"]
    detect -- "unknown or not wired" --> fb["Fallback: ffprobe"]
    detect --> read["Reader in sme-media<br/>probe result: format, streams, chapters, tags"]
    read -- "malformed or unsupported" --> fb
    read --> gate{"Missing-field gate:<br/>can every field ffprobe prints be given?"}
    gate -- "no" --> fb
    gate -- "yes" --> json["ffprobe JSON, byte for byte"]
```

- **Byte source** (`source.rs`): seekable, read-only access to one input; every read is bounds-checked. A short read is
  **malformed media**, not a panic.
- **Probe result** (`probe.rs`): container facts and the streams with kind, codec, sizes, languages, time bases,
  dispositions, tags, chapters and side data.
- **Missing-field gate** (`probe_json.rs`): `sme` answers a probe only when the result has every field the reference's
  ffprobe prints for that file. One missing field sends the whole probe to the fallback. The answer is never partly
  right.
- **Proof:** the JSON is compared byte for byte with the reference's ffprobe on goldens and on generated variants
  ([proof and testing](proof-testing.md)).
- **No decoder is used.** Values a decoder would give (`has_b_frames`, coded sizes, some pixel formats) are derived
  from the codec's headers as FFmpeg derives them. Where that is not certain, the probe falls back.

## Containers on the main paths

| Container | Read | Status |
|---|---|---|
| MP4 / MOV (`mp4/`) | boxes walked with an explicit stack; sample tables, edit lists, fragments | **Served** in the probe and as a remux source. Codecs and shapes per SERVED.md |
| Fragmented MP4 as input | `moof`/`traf`/`trun` runs | **Served** in the probe for the supported shapes; other fragmented shapes fall back |
| Matroska / WebM (`matroska/`) | EBML elements, Cues, tags, attachments, colour and HDR | **Served** in the probe and as a remux source |
| Matroska content encodings | header stripping, zlib, encryption | Refused; falls back (COVERAGE status `fallback`) |
| MPEG-TS (`ts_psi.rs`, `ts_pes.rs`, `ts_demux.rs`, `ts_descriptors.rs`) | packet loop, resync, PES reassembly | **Built, not served.** Needs stream analysis (TS-03, TS-04) |
| MPEG-PS (`ps_pes.rs`), FLV (`flv_tag.rs`, `flv_amf.rs`) | packet and tag readers | **Built, not served.** Needs stream analysis (TS-06, TAIL-08) |
| AVI | header reader only (`riff/avi_header.rs`) | **Built, not served**; the container probe is **planned** (TAIL-06) |
| Ogg | Vorbis and Opus single-stream files | **Served** in the probe; Ogg FLAC, Theora and chained files fall back (TAIL-07) |
| WAV, AIFF/AIFC, CAF, FLAC, MP3, WavPack, TTA, IVF | header and tag readers | **Served** in the probe for the shapes in SERVED.md |

## Codec setup records — Served where SERVED.md says

The probe reads codec configuration without decoding: H.264 and HEVC SPS with VUI (`h264_sps.rs`, `hevc_sps.rs`), AV1
and VP9 configuration (`av1_config.rs`, `vpcc.rs`), AAC AudioSpecificConfig, AC-3 and E-AC-3 headers, DTS, TrueHD,
Opus, Vorbis, FLAC, ALAC, MPEG-4 Part 2 and MJPEG headers, HDR mastering and content-light data, Dolby Vision
configuration. These readers are ports of FFmpeg's C with provenance, and they have fuzz targets (175 targets in
`fuzz/`).

**Built, not served:** an Annex B splitter (`avc_annexb.rs`), ADTS headers (`adts_header.rs`), Theora headers, ID3v2
pictures, MP4 HDR boxes (`mp4/hdr_boxes.rs`). COVERAGE names each in its row's notes.

## Header ports for rare formats

A **header port** is a Rust port of one FFmpeg demuxer's header reading: detection score, codec, rate, channels,
duration. It lives in `<format>_header.rs`. **Wiring** adds `<format>_probe.rs`, puts the format into detection and
proves the probe JSON byte for byte against the reference on generated variants before it is served.

| Group | Rows in COVERAGE | Status |
|---|---|---|
| Wired formats (AU, Wave64, SoX, IRCAM, ADX, MSF, DSF, xWMA, QCP, TwinVQ, Musepack, APE, TAK and others) | 38 | **Served** in the probe, each with the shapes that fall back listed in SERVED.md |
| Header ports without wiring (MUSX, VPK, BRSTM, GENH, FSB, HCA and others; COVERAGE "Round 0") | 50 | **Built, not served** |

Two of the 50 can never be served as they are: the reference's own ffprobe fails on HCOM and MGSTS files, so there is
nothing to be equal to.

**The rule (E-18):** no new rare-format header ports are written. One of the other 48 is wired only when Stratos's
reports show its format falling back, or as filler work for the cheapest model (card WIRE-01). The main paths come
first.

## Stream analysis — Planned (step 3; design A7)

MP4 and Matroska state most facts in their headers. MPEG-TS, MPEG-PS, FLV and raw audio (ADTS, AC-3, DTS) do not:
FFmpeg reads packets and **estimates** frame rate, bit rate and duration (`avformat_find_stream_info`). A probe or a
remux of those formats equals the reference only when `sme` reproduces the same estimates from the same packets.

- The design exists: A7-stream-analysis-design.md (limits,
  stop rules, the frame-rate guess, the three duration methods), measured against the reference.
- No code yet. Until it is built, TS, PS, FLV and raw audio stay on the fallback, and the readers above stay unwired.
- It is step 3 of the board (E-18): the analysis core with raw AC-3 first (TS-01), raw ADTS and DTS (TS-02), the
  MPEG-TS probe (TS-03), MPEG-TS as a remux source (TS-04), an MPEG-TS muxer and HLS with TS segments (TS-05),
  MPEG-PS (TS-06), then AVI and FLV (TAIL-06, TAIL-08).
- MPEG-TS is on the path of live TV, so this step gates [network and live](network-live.md).

## The long tail — ported, never linked (E-13)

- E-05 planned the long tail (old AVI codecs, rare audio, odd containers) through libavformat and libavcodec linked
  as a library in round 1. **E-13 changed that for containers:** every container reader and writer is our own Rust,
  and libavformat is never linked. libavcodec is called only for decoders, until each is ported
  ([codecs](codecs.md)).
- This is what was built: every reader so far is ours, and the one FFmpeg build `sme` links is configured without
  libavformat (E-11 D3, [NATIVE.md](../NATIVE.md)).
- A rare container stays on the fallback until its reader is served. The cards for a libavformat link (TAIL-02 to
  TAIL-05) are dropped.

## Limits and malformed input — Served

Every reader follows [security](security.md): named limits (`limits.rs`), checked arithmetic, an explicit stack with
a depth limit instead of recursion, and a **read result** that is a value or malformed media with an offset and a short
reason. A malformed file in the probe goes to the fallback, so the server still gets ffprobe's answer or ffprobe's
error.
