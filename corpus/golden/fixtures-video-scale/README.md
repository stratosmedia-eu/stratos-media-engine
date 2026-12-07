<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# y4m scaler fixtures (VID-01)

Small `yuv420p` YUV4MPEG2 inputs (2 frames each, made with the reference's lavfi sources `testsrc2`, `mandelbrot` and a
`geq` noise source) and the reference's output of `-cpuflags 0 -y -i <input>.y4m -vf scale=W:H -f yuv4mpegpipe <input>.to_<W>x<H>.y4m`
for each listed size: down- and up-scaling, odd sizes, one dimension unchanged, the same size (a copy) and 1x1. Made by
`bash scripts/corpus/make_video_scale_fixtures.sh tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg corpus/golden/fixtures-video-scale`
(jellyfin-ffmpeg 8.1.3-1, x86-64). The outputs are made with `-cpuflags 0` (VID-01b, 2026-11-05): libswscale's C path, which
the Rust scaler ports; the default SIMD build rounds the vertical pass differently, so the goldens made before VID-01b (without
the flag) differ from these. Every file is under 64 KiB. Read by `crates/sme-media/tests/video_scale.rs`, which
expects byte-identical output.
