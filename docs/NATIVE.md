<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Native libraries

`sme` calls a few native codec libraries instead of rewriting them (only C is ported, never assembly). `scripts/native-libs.sh` fetches each one as a tarball, checks its SHA-256, and builds it statically into
`${XDG_CACHE_HOME:-~/.cache}/stratos-media-engine/native/prefix/<rid>/`. Nothing is downloaded when `sme` runs
(D-25). The upstream checkouts under `upstream/` are never built.

| Library | Version | Source tarball | SHA-256 | Licence | Linked into |
|---------|---------|----------------|---------|---------|-------------|
| libavcodec + libavutil (FFmpeg) | n8.1.3 | `https://ffmpeg.org/releases/ffmpeg-8.1.3.tar.xz` | `7138d28c96d9d3e3af4ee3d8cad72741f8ffb40da90c1112235dea3ecd3178a3` | LGPL-2.1-or-later (configured without `--enable-gpl`) | the GPL build (VID-02b); the default build later |
| x264 | `0480cb05fa188d37ae87e8f4fd8f1aea3711f7ee` (jellyfin-ffmpeg's pin) | `https://code.videolan.org/videolan/x264/-/archive/0480cb05fa188d37ae87e8f4fd8f1aea3711f7ee/x264-0480cb05fa188d37ae87e8f4fd8f1aea3711f7ee.tar.gz` | `5686546d663e7520bd05cd47a31d615d0dc707c089cfcb5924a1bcfd3aea7be5` (of the uncompressed tar, fetched as the pinned commit with git and packed by `git archive`) | GPL-2.0-or-later | the GPL build only (`crates/gpl/`) |
| NASM (build tool) | 2.16.03 | `https://www.nasm.us/pub/nasm/releasebuilds/2.16.03/nasm-2.16.03.tar.xz` | `1412a1c760bbd05db026b6c0d1657affd6631cd0a63cddb6f73cc6d4aa616148` | BSD-2-Clause | nothing; it only assembles the libraries |

## Configure lines

- FFmpeg: `--disable-everything --disable-programs --disable-doc --disable-network --disable-autodetect
  --disable-avdevice --disable-avformat --disable-avfilter --disable-swscale --disable-swresample
  --enable-decoder=h264 --enable-parser=h264 --enable-static --disable-shared --enable-pic --enable-pthreads`
- x264: `--disable-cli --enable-static --enable-pic --disable-lavf --disable-swscale`, with
  `CFLAGS="-O2 -pipe -fPIC -DPIC -D_FORTIFY_SOURCE=2 -fstack-protector-strong -pthread"` as jellyfin-ffmpeg's build
  image sets them. x264's configure puts them after its own `-O3 -ffast-math`, so it builds at `-O2`, and its
  floating-point rate control then rounds like the reference's (VID-03: at `-O3` the pictures drifted apart after some
  seconds of some inputs).

## Licences of the archives

- `sme-<version>-<rid>.tar.gz` (the default build) links none of these libraries yet. It is LGPL-2.1-or-later.
- `sme-<version>-<rid>-gpl.tar.gz` links libx264, so the whole program is distributed under **GPL-2.0-or-later**.
  The archive carries `COPYING.x264` (GPLv2) and `COPYING.LGPLv2.1` (libavcodec). The corresponding source is the
  tagged commit of this repository plus the tarballs above, which are identified by their SHA-256.
