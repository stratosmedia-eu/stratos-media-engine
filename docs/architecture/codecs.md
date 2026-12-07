<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Codecs and transcoding

**Status: served** for three transcode lines on Jellyfin's and Stratos's HLS command: audio to AC-3, audio to AAC, and
H.264 video through libx264 (GPL build only). **Built, not served:** the E-AC-3 encoder, the CPU scaler on its own.
**Planned:** every other decoder, encoder and software filter; hardware paths are on the
[GPU page](gpu-filters.md).

Which codec code `sme` ports, which it calls, and how a **transcode** is built from them. Sources: E-02, E-08, E-09,
E-11, E-12, E-16, E-20, E-21, E-22; code in `crates/sme-audio/src/{ac3,aac_enc,dca,rematrix.rs,volume.rs}`,
`crates/sme-media/src/video/`, `remux/ac3_transcode.rs`, `remux/video_transcode.rs`, `crates/sme-avcodec*`, `crates/gpl/`; specs
VID-01 and
VID-02; [NATIVE.md](../NATIVE.md); cards in steps
2 and 4; rows in COVERAGE "Video codecs", "Audio codecs", "Filters" and
"Libraries jellyfin-ffmpeg builds with".

## Ported or called: the rule

```mermaid
flowchart TB
    q{"Where does the codec's code live upstream?"}
    q -- "Inside FFmpeg (libavcodec, libswresample,<br/>libswscale, libavfilter): C code" --> port["Ported to safe Rust with provenance (E-08)<br/>C only, proven with -cpuflags 0 (E-09)"]
    q -- "Assembly, SIMD, intrinsics" --> never["Never translated (E-09).<br/>Stays native and is called"]
    q -- "An external library jellyfin-ffmpeg builds with<br/>(x264, x265, SVT-AV1, libvpx, hardware drivers)" --> call["Called through a leaf sme-*-sys crate (E-11)"]
    call --> later["Later: its C is ported step by step;<br/>only assembly stays called (E-11 end state)"]
```

- **Ported** code has the same proof as the parsers: output compared with the reference, fuzzing for decoders, and a
  row in [`UPSTREAM.md`](../../UPSTREAM.md).
- **Proof against `-cpuflags 0`.** A port reproduces FFmpeg's C path. The reference's normal run uses SIMD, which can
  round differently. So each port is byte-identical to the reference run with `-cpuflags 0`, and the gap to the SIMD
  run is measured and stated in SERVED.md (for the AC-3 line: decoded SNR 74 dB or more, the same packet structure).
- **Bugs are replicated, then reported.** Where FFmpeg's C has a bug that changes the output, the port reproduces it
  to stay equal and records it for upstream ([contributing back](contributing-back.md)).
- **Speed** comes from safe Rust the compiler can vectorise, with a benchmark first (E-09). A served transcode path
  must reach the **speed bar** (E-16: real time with a margin of 2× at 1080p on Stratos's test server)
  and states its measured speed in SERVED.md; below the bar it falls back. Pixel work that safe Rust cannot bring to
  the bar calls FFmpeg's own assembly through a small `-sys` crate.

## Ported codecs

| Codec | Code | Proof against the reference | Status |
|---|---|---|---|
| AC-3 decoder, float and fixed point | `crates/sme-audio/src/ac3/decoder.rs` | fixed point bit-exact; float within a stated tolerance | **Served** as a transcode source |
| E-AC-3 decoder, float | `crates/sme-audio/src/ac3/decoder/eac3.rs` | within 3 ulp on 27 streams | **Served** as a source, up to 5.1 |
| AC-3 encoder, float and fixed point | `crates/sme-audio/src/ac3/encoder.rs` | the served line is byte-exact with `-cpuflags 0` | **Served** on `-codec:a:0 ac3` (float) |
| E-AC-3 encoder | `crates/sme-audio/src/ac3/encoder.rs` (`Codec::Eac3`) | 93 of 101 reference cases byte-identical | **Built, not served** |
| AAC-LC encoder | `crates/sme-audio/src/aac_enc/` | byte-exact with `-cpuflags 0` on 20 variants | **Served** on `-codec:a:0 aac` |
| DTS core decoder | `crates/sme-audio/src/dca/` | bit for bit with `-cpuflags 0` | **Served** as a source in Matroska |
| 5.1 to stereo mix (libswresample's rematrix), `volume` filter | `crates/sme-audio/src/{rematrix.rs,volume.rs}` | byte-exact with `-cpuflags 0` | **Served** on the audio lines |
| CPU scaler (libswscale's default bicubic, yuv420p) | `video/scale.rs` | byte-identical with `-cpuflags 0` on 52 of 59 variants | **Served** inside the libx264 line; the raw y4m resize falls back |

The scaler is the open speed case. Measured on 2026-11-05 it runs 2 to 4 times slower than the reference's own C path
and 2 to 7 times slower than its SIMD path. The raw y4m resize was sent back to the fallback for that reason,
while the same scaler serves `scale=` on the libx264 line. E-16 settles it: card VID-07 measures the line against the
bar, and VID-08 brings the scaler to it.

## Called libraries — Served in the GPL build only

| Library | Crates | Version | Use |
|---|---|---|---|
| libavcodec + libavutil (LGPL, static, only the H.264 decoder) | `sme-avcodec-sys` (leaf, `unsafe`), `sme-avcodec` (safe) | FFmpeg n8.1.3 | Decodes the source of the libx264 line |
| libx264 (GPL) | `crates/gpl/sme-x264-sys` (leaf), `crates/gpl/sme-x264` (safe) | `0480cb05`, jellyfin-ffmpeg's pin | Encodes H.264 |

- **Same versions as the reference**, so the encoder's bytes can match. x264 is built with jellyfin-ffmpeg's `-O2`
  flags because its rate control rounds differently at `-O3` (NATIVE.md).
- **Linking** (E-11): static; hand-written declarations; every struct field `sme` touches is checked at compile time
  against the real header; a `dynamic-libav` feature keeps relinking possible.
- **Fetched, never vendored:** `scripts/native-libs.sh` downloads each tarball and checks its SHA-256 at build time.
  Nothing is downloaded when `sme` runs. The checkouts under `upstream/` are never built.
- **Hostile input:** the H.264 bitstream is parsed by libavcodec's C. That is the same exposure as the reference build
  until the decoder is ported (E-09 step 4). Our Rust demuxer has checked the container before.
- **Crate kinds (E-20):** `sme-<lib>-sys` is the leaf with the `unsafe` calls; `sme-<lib>` is the safe API over it, a
  wrapper first and later the port of the library's C under the same name; `sme-h264` and `sme-hevc` are the decoders
  ported out of libavcodec.
- **`sme-audio` (E-20, card AUD-01):** the ported audio codecs (`ac3`, `aac_enc`, `dca`), their shared MDCT (`tx`) and
  PRNG (`lfg`, `md5`), the 5.1-to-stereo `mix6to2` rematrix (`rematrix`) and the `volume` filter (`volume`) live in
  `crates/sme-audio` (`sme-media` depends on `sme-audio`, never the reverse).

## The two builds

| Build | Feature | Contains | Licence | Who uses it |
|---|---|---|---|---|
| Default | none | All Rust code. No native library yet; libavcodec's decoders with card VID-14 | LGPL-2.1-or-later | The NuGet package; `sme-<v>-<rid>.tar.gz` |
| GPL | `--features gpl` | The default build plus libavcodec's H.264 decoder and libx264 | GPL-2.0-or-later as a whole | `sme-<v>-<rid>-gpl.tar.gz`; Stratos (E-11 D1) |

GPL-only code lives under `crates/gpl/`, outside the workspace, so no default build and no `cargo deny` run of the
default build sees it (E-01). The default build refuses the libx264 line before it opens anything, and the fallback
runs it.

**What each build does for video (E-21):** the default build gets libavcodec's decoders, hardware encoders once the
GPU plane exists, SVT-AV1 and libvpx later, and never a software H.264 or HEVC encoder. The GPL build adds libx264 and
later libx265.

## Transcode lines — Served

All three ride on the direct-stream HLS route; the copy parts are the [remux pipeline](remux-hls.md).

```mermaid
flowchart LR
    src["Packet source"] --> v{"Video"}
    src --> a{"Audio"}
    v -- "copy" --> mux["fMP4 / HLS mux"]
    v -- "libx264 (GPL build)" --> dec["libavcodec H.264 decode"] --> filt["setparams, scale, format (Rust)"] --> enc["libx264 encode"] --> mux
    a -- "copy" --> mux
    a -- "ac3 or aac" --> adec["AC-3, E-AC-3 or DTS decode (Rust)"] --> afil["volume, 5.1 to stereo mix (Rust)"] --> aenc["AC-3 or AAC-LC encode (Rust)"] --> mux
```

| Line | Served for | Falls back |
|---|---|---|
| Audio to AC-3 (`-codec:a:0 ac3 -ac 1/2/6 -ab`) | AC-3 and E-AC-3 sources in MP4/MOV/Matroska, DTS core in Matroska; `-ss`; `-af volume=<n>` | AAC, TrueHD and DTS-HD sources; 7.1; other `-af`; `-ar` |
| Audio to AAC (`-codec:a:0 aac`, `-profile:a aac_low`) | The same sources | HE-AAC and other profiles, `-aac_coder` |
| Video to H.264 (`-codec:v:0 libx264`), GPL build | Progressive 8-bit 4:2:0 H.264 in MP4/MOV/Matroska; Jellyfin's and Stratos's shape; CRF or VBV; `-ss`; audio copied or on the lines above | HEVC and other sources; 10-bit, HDR, interlaced; libx265, libsvtav1; other filters; the default build |

Where the reference does not repeat itself (libx264 frame threads with VBV), bytes cannot be equal. The stated
threshold there: every packet's pts, dts and flags equal, PSNR at least 38 dB, SSIM at least 0.98 (SERVED.md, VID-02b).

## Planned

| Part | Path | Card or row |
|---|---|---|
| AAC decoder (LC first, then HE-AAC) | ported (E-08) | AUD-02, AUD-03 (step 2) |
| TrueHD decoder; DTS-HD and the DTS extensions | ported | AUD-04, AUD-05 (step 2) |
| E-AC-3 as a transcode target | wire the built encoder | AUD-06 (step 8) |
| Opus encode and decode | libopus ported as `sme-opus` (E-12) | AUD-07 (step 8) |
| FLAC, MP3, Vorbis, PCM decode; encode where a server asks for it | ported; LAME's C for MP3 encode | AUD-08 (step 8) |
| Audio filters: resample, general downmix, loudness scan | ported from libswresample and libavfilter | AUD-09, CLI-10 (step 8) |
| More libavcodec decoders (HEVC, VP9, MPEG-2, VC-1, MPEG-4 Part 2) | called through `sme-avcodec-sys`, in both builds | VID-09, VID-10, VID-14 (step 4) |
| AV1 decode | rav1d, preferred over dav1d (E-09) | VID-11 (step 4) |
| libx265 (GPL build), SVT-AV1, libvpx | called | VID-15 (later) |
| Software filters: deinterlace, crop, pad, format conversion, 10-bit, `tonemapx` | ported, C only | VID-12, VID-13 (step 4); plan in VID-01 |
| MJPEG encode for images and trickplay | ported | CLI-08, CLI-09 (step 8) |
| FFmpeg's FATE tests for what `sme` serves | proof | FATE-01 (step 1; [proof and testing](proof-testing.md)) |

**The order (E-22).** Audio: the AAC decoder, then TrueHD and DTS-HD, then E-AC-3 as a target, then Opus, then FLAC,
MP3 and Vorbis; resample and loudness with their first user. Video: software first (HEVC, VP9, MPEG-2 and VC-1
sources through libavcodec to libx264, then 10-bit, deinterlace and `tonemapx`), then the first GPU path. Software
comes first because it needs no hardware, reuses the crates of VID-02 and is proven byte for byte.

## Later — the end state of E-11

The `-sys` crates are a bridge. Their C is ported until only assembly is called, through a small `-sys` crate for the
DSP functions:

1. FFmpeg's H.264 and HEVC decoders (`sme-h264`, `sme-hevc`): hostile input, so they go first (E-09 step 4).
2. x264's C (`sme-x264`, GPL) and the other encoders' C, calling their own assembly.

Each step is proven byte-identical against the library it replaces, with a speed benchmark first.

Two limits: AC-4 decoding exists upstream only as a GPL-3.0-or-later patch, so it can only be in a GPL build (COVERAGE
"AC-4"). Non-free libraries such as fdk-aac are never shipped (E-12).
