#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
# VID-01: writes the golden fixtures of the y4m scaler: small yuv420p inputs made with the reference's lavfi sources and
# the reference's `-cpuflags 0 -vf scale=W:H` output (libswscale's C path, VID-01b) for each listed size (`<input>.to_<W>x<H>.y4m`), every file under 64 KiB.
# Usage: bash make_video_scale_fixtures.sh <reference ffmpeg> <fixtures dir>
set -euo pipefail
ref=$1
dir=$2
mkdir -p "$dir"
make_input() { # name lavfi-graph
  "$ref" -v error -f lavfi -i "$2" -frames:v 2 -pix_fmt yuv420p -y "$dir/$1.y4m"
}
make_input testsrc2_64x48 "testsrc2=size=64x48:rate=25"
make_input mandelbrot_33x25 "mandelbrot=size=33x25:rate=25"
make_input noise_17x11 "nullsrc=size=17x11:rate=25,geq=lum=random(1)*255:cb=random(2)*255:cr=random(3)*255,null"
make_input noise_1x1 "nullsrc=size=1x1:rate=25,geq=lum=random(1)*255:cb=random(2)*255:cr=random(3)*255,null"
while read -r name size; do
  "$ref" -v error -cpuflags 0 -y -i "$dir/$name.y4m" -vf "scale=$size" -f yuv4mpegpipe "$dir/$name.to_${size/:/x}.y4m"
done <<'LIST'
testsrc2_64x48 40:30
testsrc2_64x48 128:96
testsrc2_64x48 63:49
testsrc2_64x48 64:17
testsrc2_64x48 64:48
testsrc2_64x48 1:48
mandelbrot_33x25 16:12
mandelbrot_33x25 67:51
mandelbrot_33x25 33:80
noise_17x11 5:3
noise_17x11 2:1
noise_17x11 34:11
noise_1x1 1:1
noise_1x1 3:2
LIST
