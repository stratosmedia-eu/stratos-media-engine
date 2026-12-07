#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
#
# Builds the release archive of the `sme` program for one RID:
#   artifacts/release/sme-<version>-<rid>.tar.gz   with sme, sme-probe, LICENSE, UPSTREAM.md, RELEASE.md
#   artifacts/release/sme-<version>-<rid>.tar.gz.sha256
# win-x64 gets a .zip with sme.exe and sme-probe.exe. Each RID is built on a machine of that RID (the release
# workflow runs one runner per RID); the archive is packed by pack_archive.py so its bytes do not depend on the host.
# With --gpl (VID-02b, E-01's GPL build, linux-x64 only so far): sme-<version>-<rid>-gpl.tar.gz, built with
# `--features gpl` (libx264 and libavcodec linked statically from scripts/native-libs.sh --with-x264), plus
# COPYING.LGPLv2.1, COPYING.x264 (GPLv2) and NATIVE.md (the library sources, pins and SHA-256). The whole -gpl program
# is under GPL-2.0-or-later.
# Nothing is uploaded. No file named like FFmpeg's programs goes into the archive (project naming rule).
# Usage: bash scripts/release/build-archive.sh [rid] [--gpl]   (default linux-x64)
# Environment: SME_RELEASE_OUT overrides the output directory (tests).
set -euo pipefail
cd "$(dirname "$0")/../.."

rid=linux-x64
gpl=false
for arg in "$@"; do
  case "$arg" in
    --gpl) gpl=true ;;
    -*) echo "unknown option $arg" >&2; exit 1 ;;
    *) rid=$arg ;;
  esac
done
host="$(uname -s)-$(uname -m)"
exe=sme format=tar.gz
case "$rid" in
  linux-x64) [ "$host" = "Linux-x86_64" ] || { echo "build $rid on a Linux x86_64 machine" >&2; exit 1; } ;;
  linux-arm64) [[ "$host" =~ ^Linux-(aarch64|arm64)$ ]] || { echo "build $rid on a Linux arm64 machine" >&2; exit 1; } ;;
  osx-arm64) [[ "$host" =~ ^Darwin-(arm64|aarch64)$ ]] || { echo "build $rid on an arm64 Mac" >&2; exit 1; } ;;
  win-x64)
    [[ "$host" =~ ^(MINGW|MSYS|CYGWIN).*-(x86_64|AMD64)$ ]] || { echo "build $rid on Windows x64 (Git Bash)" >&2; exit 1; }
    exe=sme.exe format=zip
    ;;
  *) echo "unsupported RID $rid (linux-x64, linux-arm64, osx-arm64, win-x64)" >&2; exit 1 ;;
esac
if $gpl && [ "$rid" != linux-x64 ]; then
  echo "the GPL build is linux-x64 only so far (scripts/native-libs.sh)" >&2
  exit 1
fi
python=$(command -v python3 || command -v python)

version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n 1)
[ -n "$version" ] || { echo "no version in Cargo.toml" >&2; exit 1; }
commit=$(git rev-parse --short=12 HEAD 2>/dev/null || echo unknown)
date_utc=$(date -u +%Y-%m-%d)

native=${SME_NATIVE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/stratos-media-engine/native}/prefix/$rid
if $gpl; then
  bash scripts/native-libs.sh "$rid" --with-x264 >/dev/null
  cargo build --release --locked -p sme-cli --features gpl -q
else
  cargo build --release --locked -p sme-cli -q
fi

out=${SME_RELEASE_OUT:-artifacts/release}
name="sme-$version-$rid"
$gpl && name="$name-gpl"
stage=$(mktemp -d)
trap 'rm -rf "$stage"' EXIT
mkdir -p "$stage/$name" "$out"
cp "target/release/$exe" "$stage/$name/$exe"
cp "target/release/$exe" "$stage/$name/${exe/sme/sme-probe}"
cp LICENSE UPSTREAM.md "$stage/$name/"
if $gpl; then
  cp "$native/lgpl/COPYING.LGPLv2.1" "$native/gpl/COPYING.x264" docs/NATIVE.md "$stage/$name/"
fi
"$python" -I scripts/release/release_notes.py . "$version" "$rid" "$commit" "$date_utc" > "$stage/$name/RELEASE.md"

# Fixed order, owner and times so the same inputs give the same bytes.
"$python" -I scripts/release/pack_archive.py "$stage" "$name" "$out" "$format" \
  "$(git log -1 --format=%ct 2>/dev/null || echo 0)"
echo "git tag v$version $commit"
