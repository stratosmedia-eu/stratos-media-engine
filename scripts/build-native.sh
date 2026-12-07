#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
#
# Builds the native library (crates/sme-ffi) and the sme program in release mode for one .NET RID and copies them to
# artifacts/native/<rid>/, where `dotnet pack` of StratosMedia.Engine picks the library up (E-04).
# Usage: bash scripts/build-native.sh [rid]   (default: this machine's RID)
# Cross builds need the Rust target (`rustup target add <triple>`) and a linker for it; CI builds each RID on its own
# runner (PKG epic).
set -euo pipefail
cd "$(dirname "$0")/.."

rid=${1:-}
if [ -z "$rid" ]; then
  case "$(uname -s)" in
    Linux)
      case "$(uname -m)" in
        x86_64) rid=linux-x64 ;;
        aarch64 | arm64) rid=linux-arm64 ;;
        *) echo "unknown Linux architecture $(uname -m): pass a RID" >&2; exit 1 ;;
      esac
      ;;
    Darwin)
      case "$(uname -m)" in
        arm64 | aarch64) rid=osx-arm64 ;;
        *) echo "unknown macOS architecture $(uname -m): pass a RID" >&2; exit 1 ;;
      esac
      ;;
    MINGW* | MSYS* | CYGWIN* | Windows_NT*)
      case "$(uname -m)" in
        x86_64 | AMD64 | x64) rid=win-x64 ;;
        *) echo "unknown Windows architecture $(uname -m): pass a RID" >&2; exit 1 ;;
      esac
      ;;
    *) echo "unknown host $(uname -s)-$(uname -m): pass a RID" >&2; exit 1 ;;
  esac
fi

case "$rid" in
  linux-x64) triple=x86_64-unknown-linux-gnu lib=libsme_native.so exe=sme ;;
  linux-arm64) triple=aarch64-unknown-linux-gnu lib=libsme_native.so exe=sme ;;
  win-x64) triple=x86_64-pc-windows-msvc lib=sme_native.dll exe=sme.exe ;;
  osx-arm64) triple=aarch64-apple-darwin lib=libsme_native.dylib exe=sme ;;
  *) echo "unsupported RID: $rid (linux-x64, linux-arm64, win-x64, osx-arm64)" >&2; exit 1 ;;
esac

if command -v rustup >/dev/null 2>&1; then
  if ! rustup target list --installed | grep -Fxq "$triple"; then
    echo "adding Rust target $triple..."
    rustup target add "$triple"
  fi
fi

cargo build --release --locked --target "$triple" -p sme-ffi -p sme-cli
out="artifacts/native/$rid"
mkdir -p "$out"
cp "target/$triple/release/$lib" "target/$triple/release/$exe" "$out/"
echo "ok    $out: $lib $exe"
