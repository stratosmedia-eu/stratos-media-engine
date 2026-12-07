#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
# VID-01b: y4m_scale (C-path scaler) against the reference run with -cpuflags 0, byte for byte.
# Usage: compare.sh <y4m_scale example> <reference ffmpeg> <outdir>
set -euo pipefail
SME=$1; REF=$2; OUT=$3; mkdir -p "$OUT"
same=0; diff=0; fb=0
gen() { local src="$2"; [ -n "$3" ] && src="$2=size=$3:rate=25"
  [ -f "$OUT/$1.y4m" ] || "$REF" -v error -f lavfi -i "$src" -frames:v "$4" -pix_fmt yuv420p -y "$OUT/$1.y4m"; }
RND="geq=lum=random(1)*255:cb=random(2)*255:cr=random(3)*255,null"
gen t320 testsrc2 320x240 3
gen m321 mandelbrot 321x241 2
gen n97 "nullsrc=size=97x63:rate=25,geq=lum=random(1)*255:cb=128+30*sin(X/3):cr=128+60*cos(Y/5),null" "" 2
gen s1 "nullsrc=size=1x1:rate=25,$RND" "" 2
gen s2 "nullsrc=size=2x2:rate=25,$RND" "" 2
gen t5 "nullsrc=size=5x3:rate=25,$RND" "" 2
gen big testsrc2 1920x1080 2
gen tall testsrc2 64x480 2
gen hf "nullsrc=size=256x144:rate=25,geq=lum=if(mod(X+Y\,2)\,255\,0):cb=if(mod(X\,4)\,255\,0):cr=if(mod(Y\,4)\,0\,255),null" "" 2
gen odd "nullsrc=size=203x117:rate=25,$RND" "" 3
while read -r name size; do
  in="$OUT/$name.y4m"
  "$REF" -v error -cpuflags 0 -y -i "$in" -vf "scale=$size" -f yuv4mpegpipe "$OUT/ref.y4m"
  set +e; "$SME" "$in" "$OUT/sme.y4m" "${size%:*}" "${size#*:}" 2>"$OUT/err"; rc=$?; set -e
  if [ $rc -ne 0 ]; then fb=$((fb+1)); echo "REFUSED  $name $size $(head -c 100 "$OUT/err")"
  elif cmp -s "$OUT/ref.y4m" "$OUT/sme.y4m"; then same=$((same+1)); echo "same     $name $size"
  else diff=$((diff+1)); echo "DIFF     $name $size $(cmp "$OUT/ref.y4m" "$OUT/sme.y4m" | head -1)"; fi
  rm -f "$OUT/sme.y4m"
done <<'LIST'
t320 200:150
t320 640:480
t320 100:150
t320 319:241
t320 320:240
t320 320:120
t320 160:240
t320 1:1
t320 2:2
t320 3:7
t320 1919:1079
t320 16:12
t320 1000:2
t320 2:1000
t320 321:240
t320 320:241
m321 320:240
m321 161:121
m321 642:482
m321 33:999
m321 1:241
n97 96:64
n97 200:31
n97 7:5
n97 97:126
n97 98:63
n97 97:62
s1 1:1
s1 9:9
s1 2:3
s2 5:5
s2 1:1
t5 4:4
t5 11:2
t5 5:6
big 1280:720
big 640:360
big 854:480
big 3840:2160
big 100:56
big 1920:1080
big 1921:1080
big 1280:1080
big 1920:540
tall 64:120
tall 32:480
tall 640:48
tall 1:1
tall 1:480
tall 640:1
hf 128:72
hf 100:100
hf 512:288
hf 255:143
odd 101:59
odd 405:233
odd 203:117
odd 202:117
odd 203:116
LIST
echo "identical=$same different=$diff refused=$fb"
