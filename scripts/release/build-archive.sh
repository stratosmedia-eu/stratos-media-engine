#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
#
# Builds the release archive of the `sme` program for one RID:
#   artifacts/release/sme-<version>-<rid>.tar.gz   with sme, sme-probe, LICENSE, UPSTREAM.md, RELEASE.md
#   artifacts/release/sme-<version>-<rid>.tar.gz.sha256
# With --gpl (VID-02b, E-01's GPL build): sme-<version>-<rid>-gpl.tar.gz, built with `--features gpl` (libx264 and
# libavcodec linked statically from scripts/native-libs.sh --with-x264), plus COPYING.LGPLv2.1, COPYING.x264 (GPLv2)
# and NATIVE.md (the library sources, pins and SHA-256). The whole -gpl program is under GPL-2.0-or-later.
# Nothing is uploaded. No file named like FFmpeg's programs goes into the archive (project naming rule).
# Usage: bash scripts/release/build-archive.sh [rid] [--gpl]   (default linux-x64; only this machine's RID can be built)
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
case "$rid" in
  linux-x64) [ "$(uname -s)-$(uname -m)" = "Linux-x86_64" ] || { echo "build $rid on a Linux x86_64 machine" >&2; exit 1; } ;;
  *) echo "unsupported RID $rid (linux-x64 first)" >&2; exit 1 ;;
esac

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
cp target/release/sme "$stage/$name/sme"
cp target/release/sme "$stage/$name/sme-probe"
cp LICENSE UPSTREAM.md "$stage/$name/"
if $gpl; then
  cp "$native/lgpl/COPYING.LGPLv2.1" "$native/gpl/COPYING.x264" docs/NATIVE.md "$stage/$name/"
fi
python3 -I scripts/release/release_notes.py . "$version" "$rid" "$commit" "$date_utc" > "$stage/$name/RELEASE.md"

# Fixed order, owner and times so the same inputs give the same bytes.
tar --sort=name --owner=0 --group=0 --numeric-owner --mtime="@$(git log -1 --format=%ct 2>/dev/null || echo 0)" \
  -C "$stage" -czf "$out/$name.tar.gz" "$name"
(cd "$out" && sha256sum "$name.tar.gz" > "$name.tar.gz.sha256")
echo "$out/$name.tar.gz"
echo "git tag v$version $commit"
