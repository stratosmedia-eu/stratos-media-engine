#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
# VID-01b: times the Rust scaler (the `y4m_scale` example, release build, libswscale's C path ported) against the reference's
# `-vf scale=W:H` with its normal SIMD build and with `-cpuflags 0`, on generated yuv420p y4m inputs. Whole process wall time
# (reads the input, writes to /dev/null) for all three, best of RUNS runs; prints frames/s and the ratios per size.
# Usage: bash bench_video_scale.sh <reference ffmpeg> <workdir> [small|full]
#   small (default): 1080p -> 720p, 10 frames, proves the script works.
#   full: 1080p->720p, 4K->1080p, 1080p->4K, 8K->4K, 8K->1080p, 4K->8K; 30 frames for 8K sources/targets, else 60.
# Needs: cargo (builds the example with the workspace's --release profile), python3. Run on an idle machine.
set -euo pipefail
ref=$1
work=$2
mode=${3:-small}
runs=${RUNS:-3}
root=$(cd "$(dirname "$0")/../.." && pwd)
mkdir -p "$work"
cargo build -q --release --locked -p sme-media --example y4m_scale --manifest-path "$root/Cargo.toml"
rs=$(cargo metadata --format-version 1 --no-deps --manifest-path "$root/Cargo.toml" |
  python3 -I -c 'import json,sys;print(json.load(sys.stdin)["target_directory"])')/release/examples/y4m_scale

if [ "$mode" = full ]; then
  jobs="1920x1080:1280x720:60 3840x2160:1920x1080:60 1920x1080:3840x2160:60 7680x4320:3840x2160:30 7680x4320:1920x1080:30 3840x2160:7680x4320:30"
else
  jobs="1920x1080:1280x720:10"
fi

now() { date +%s.%N; }
best() { # best wall seconds of RUNS runs of a command (stdout/stderr to /dev/null)
  local b=999999 t0 t1 d
  for _ in $(seq "$runs"); do
    t0=$(now); "$@" >/dev/null 2>&1; t1=$(now)
    d=$(python3 -I -c "print($t1-$t0)")
    b=$(python3 -I -c "print(min($b,$d))")
  done
  echo "$b"
}

printf '%-22s %7s %10s %10s %10s %9s %9s\n' "scale" "frames" "rust f/s" "simd f/s" "c f/s" "vs simd" "vs c"
for job in $jobs; do
  IFS=: read -r src dst frames <<<"$job"
  in="$work/in_${src}_${frames}.y4m"
  [ -f "$in" ] || "$ref" -v error -f lavfi -i "testsrc2=size=$src:rate=25" -frames:v "$frames" -pix_fmt yuv420p -y "$in"
  w=${dst%x*}; h=${dst#*x}
  t_rs=$(best "$rs" "$in" /dev/null "$w" "$h")
  t_simd=$(best "$ref" -v error -y -i "$in" -vf "scale=$w:$h" -f yuv4mpegpipe /dev/null)
  t_c=$(best "$ref" -v error -cpuflags 0 -y -i "$in" -vf "scale=$w:$h" -f yuv4mpegpipe /dev/null)
  python3 -I - "$src->$dst" "$frames" "$t_rs" "$t_simd" "$t_c" <<'PY'
import sys
name, n, rs, simd, c = sys.argv[1], int(sys.argv[2]), *map(float, sys.argv[3:6])
print(f"{name:<22} {n:>7} {n/rs:>10.2f} {n/simd:>10.2f} {n/c:>10.2f} {simd/rs:>9.2f} {c/rs:>9.2f}")
PY
done
echo "(vs = the reference's time divided by the Rust time: above 1 the Rust scaler is faster; whole-process wall time, best of $runs)"
