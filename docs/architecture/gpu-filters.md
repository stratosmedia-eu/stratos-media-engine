<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# GPU and filter plane

**Status: planned.** The crate `crates/sme-gpu` is empty on purpose. Every hardware command goes to the fallback
today. This page describes the target; nothing on it can be used.

How `sme` will keep frames on the GPU from decode to encode, tone-map HDR and draw subtitles there. Sources: E-02,
E-06 (vendor order), E-09 (called drivers, port order), E-12, E-24; research
GPU-R1, GPU-R2,
MENG-R1 R1.2; measurement
TRN-M1; cards in step 6; rows in COVERAGE
"Hardware paths" and "Filters".

## The target chain — Planned (GPU-01, GPU-05)

```mermaid
flowchart LR
    pkt["Packets from the Rust demuxer"] --> dec["Hardware decode<br/>(driver, called)"]
    dec --> surf["Hardware frame, owned by a Rust type"]
    surf --> filt["GPU filters: scale, deinterlace,<br/>tone mapping, overlay"]
    filt --> enc["Hardware encode<br/>(driver, called)"]
    enc --> mux["fMP4 / HLS mux (Rust)"]
```

- **Zero-copy:** a frame never leaves GPU memory between decode and encode. No `hwdownload` round trip.
- **Every native resource has an owner** (E-02): each surface, context and device is a Rust type with `Drop`, so every
  error path frees it. The acceptance test of GPU-01 is a long session without growth in GPU memory.
- **Drivers are called, never rewritten** (E-09): VA-API, QSV/oneVPL, NVENC/NVDEC/CUDA, AMF, Vulkan, VideoToolbox,
  RKMPP. Encoders and drivers never see hostile bytes; the Rust demuxer has checked the container first.
- **`unsafe` only in leaf crates** (E-11 D5): one `sme-<lib>-sys` crate per driver API, hand-written declarations,
  reviewed with care for pointer validity, lengths and lifetimes.
- **`sme` picks the chain per vendor** from the command the server sent. The command shapes are Jellyfin's hardware
  lines (COVERAGE "HLS transcode, VA-API" and the following rows; vectors in `CLI-01-vectors-3.md`).

## Vendors in order — Planned

| Order | Path | Platforms | Note |
|---|---|---|---|
| 1 | VA-API | Linux | First path (E-06). Fact sheet of the Intel test machine: GPU-01-hd630.md |
| 2 | NVENC / NVDEC (CUDA) | Linux, Windows | Consumer cards cap the number of sessions |
| 3 | QSV / oneVPL | Linux, Windows | Our own wrapper over `vpl-sys` |
| 4 | VideoToolbox | macOS | |
| later | Vulkan Video, AMF, RKMPP/RGA, D3D11VA, V4L2 M2M, Android MediaCodec | per COVERAGE | Vulkan Video is experimental (E-06) |

Hardware tests are marked and skipped on machines without the device, never faked (testing.md).

**Where they run (E-24):** VA-API work is tested only on one Intel test server, as hardware-marked
tests outside the gate. NVENC, QSV on Windows and VideoToolbox each
wait for hardware named for it (GPU-04, later).

## Filters on the GPU — Planned

| Filter | Source to port | Card or row |
|---|---|---|
| HDR10 to SDR tone mapping, then Dolby Vision profiles 5 and 8 | jellyfin-ffmpeg's patches per hardware path (`tonemap_vaapi`, `tonemap_cuda`, `tonemap_opencl`, `vpp_qsv`, `tonemap_videotoolbox`) and the used parts of libplacebo | GPU-02; COVERAGE "Filters" |
| Scale, crop, pad, format conversion, rotation, deinterlace per hardware path | FFmpeg's C glue and jellyfin-ffmpeg's patches | COVERAGE "Filters" |
| Subtitle compositing on GPU surfaces; `sub2video`; `alphasrc` | jellyfin-ffmpeg patches | GPU-03 |

**Provenance sheets** are kept for the main patches (0004, 0007, 0014, 0053,
`tonemap-vaapi`, `libplacebo-tone-mapping`, `subtitles-hw`). Each lists files, licence lines and functions, with no
code. One licence trap is known: the VideoToolbox `bwdif` Metal shader is GPL-2.0-or-later (COVERAGE).

**Proof** cannot be byte identity: drivers differ by vendor and version. The measure is PSNR and SSIM against
jellyfin-ffmpeg's output on HDR corpus samples, with a stated threshold (GPU-02), plus speed against it.

## What TRN-M1 measured — input to the design

On the Intel test server (VA-API), for one 1080p stream:

- The full-GPU video chain costs about 2.5 % of a core. The audio encode is most of a stream's CPU: 6-channel AAC is
  about 85 % of it, AC-3 about a sixth of AAC. This is why AC-3 was ported first (E-08).
- HLS runs the encode free, so a stream that needs 23 % of a core paced shows up as a burst of 75 to 90 %.
  Pacing ("encode-ahead") belongs to server mode, which is later (E-14).

## Later

- **Ports in E-09's order:** FFmpeg's C glue for the hardware APIs and the GPU filters into `sme-gpu`; the parts of
  libplacebo Jellyfin uses as `sme-placebo` (tone mapping, scaling, Dolby Vision first; shaders unchanged).
- **Software tone mapping** (`tonemapx`) is a CPU filter and is on the [codecs page](codecs.md).
- **Client-side tone mapping in a player:** COVERAGE "Player needs" (E-14).
