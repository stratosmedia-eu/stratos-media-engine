#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
#
# VID-02b (E-11): fetches and builds the native libraries `sme` links statically, for one RID.
#   - FFmpeg n8.1.3 libavcodec + libavutil, LGPL (no --enable-gpl), only the H.264 decoder and parser (D3);
#   - x264 at jellyfin-ffmpeg's pin 0480cb05, GPL, for the GPL build only (D2), configured like
#     jellyfin-ffmpeg's builder/scripts.d/50-x264.sh;
#   - nasm, a build tool only (assembles x264's and FFmpeg's assembly, which is called, never translated).
# Sources come as tarballs checked by SHA-256, never from the upstream/ checkouts. Nothing here runs when `sme` runs
# (D-25): the libraries are linked into the executable.
#
# Usage: scripts/native-libs.sh [rid] [--with-x264]
# Output: $SME_NATIVE_DIR/prefix/<rid>/lgpl (libavcodec, libavutil) and .../gpl (libx264); default
# SME_NATIVE_DIR=${XDG_CACHE_HOME:-~/.cache}/stratos-media-engine/native, the folder the -sys build scripts read, shared
# by all worktrees.
# Parallel jobs: SME_NATIVE_JOBS (default 2; the laptop has 15 GB and Stratos builds there too).
set -euo pipefail
RID=linux-x64
WITH_X264=false
for arg in "$@"; do
    case "$arg" in
        --with-x264) WITH_X264=true ;;
        -h|--help) sed -n '4,17p' "$0"; exit 0 ;;
        -*) echo "error: unknown option $arg" >&2; exit 1 ;;
        *) RID=$arg ;;
    esac
done
[ "$RID" = linux-x64 ] || { echo "error: only linux-x64 is built so far (cross builds are a later task)" >&2; exit 1; }
NATIVE=${SME_NATIVE_DIR:-${XDG_CACHE_HOME:-$HOME/.cache}/stratos-media-engine/native}
JOBS=${SME_NATIVE_JOBS:-2}
SRC=$NATIVE/src
TOOLS=$NATIVE/tools
PREFIX=$NATIVE/prefix/$RID
mkdir -p "$SRC" "$TOOLS" "$PREFIX"

# name|url|sha256|licence[|tar|repo]: "tar" means the SHA-256 is of the uncompressed tar, for archives a forge generates
# on request (GitLab's gzip bytes differ between servers, the tar inside does not). With a repo, the pinned commit is
# fetched with git and packed by `git archive` (the same tar GitLab serves), because the forge answers some automated
# downloads with a challenge page instead of the tarball.
FFMPEG="ffmpeg-8.1.3.tar.xz|https://ffmpeg.org/releases/ffmpeg-8.1.3.tar.xz|7138d28c96d9d3e3af4ee3d8cad72741f8ffb40da90c1112235dea3ecd3178a3|LGPL-2.1-or-later (built without --enable-gpl)"
X264_COMMIT=0480cb05fa188d37ae87e8f4fd8f1aea3711f7ee
X264="x264-$X264_COMMIT.tar.gz|https://code.videolan.org/videolan/x264/-/archive/$X264_COMMIT/x264-$X264_COMMIT.tar.gz|5686546d663e7520bd05cd47a31d615d0dc707c089cfcb5924a1bcfd3aea7be5|GPL-2.0-or-later|tar|https://code.videolan.org/videolan/x264.git"
NASM="nasm-2.16.03.tar.xz|https://www.nasm.us/pub/nasm/releasebuilds/2.16.03/nasm-2.16.03.tar.xz|1412a1c760bbd05db026b6c0d1657affd6631cd0a63cddb6f73cc6d4aa616148|BSD-2-Clause (build tool only)"

# fetch <entry>: downloads into $SRC once and checks the SHA-256 every time.
fetch() {
    local name url sha kind repo
    IFS='|' read -r name url sha _ kind repo <<<"$1"
    if [ ! -f "$SRC/$name" ] && [ -n "$repo" ]; then
        # The commit is the one in the tarball's name (x264-<commit>.tar.gz).
        local commit=${name%.tar.gz} git_dir="$SRC/$name.git"
        commit=${commit##*-}
        rm -rf "$git_dir"
        git init -q "$git_dir"
        git -C "$git_dir" fetch -q --depth 1 "$repo" "$commit"
        git -C "$git_dir" archive --format=tar --prefix="${name%.tar.gz}/" FETCH_HEAD | gzip -n > "$SRC/$name.part"
        rm -rf "$git_dir"
        mv "$SRC/$name.part" "$SRC/$name"
    elif [ ! -f "$SRC/$name" ]; then
        curl -fL --proto '=https' --max-time 600 -o "$SRC/$name.part" "$url"
        mv "$SRC/$name.part" "$SRC/$name"
    fi
    local got
    if [ "$kind" = tar ]; then
        got=$(gzip -dc "$SRC/$name" | sha256sum | cut -d' ' -f1)
    else
        got=$(sha256sum "$SRC/$name" | cut -d' ' -f1)
    fi
    if [ "$got" != "$sha" ]; then
        echo "error: $name has SHA-256 $got, expected $sha" >&2
        exit 1
    fi
}

# unpack <entry> <dir>: a fresh copy of the source in $NATIVE/build/<dir>.
unpack() {
    local name
    IFS='|' read -r name _ <<<"$1"
    rm -rf "$NATIVE/build/$2"
    mkdir -p "$NATIVE/build/$2"
    tar -xf "$SRC/$name" -C "$NATIVE/build/$2" --strip-components=1
}

# A stamp per library: the configure line and the tarball's hash; the build is redone when either changes.
stamped() { [ -f "$1" ] && [ "$(cat "$1")" = "$2" ]; }

fetch "$NASM"
fetch "$FFMPEG"
if $WITH_X264; then fetch "$X264"; fi

NASM_STAMP="nasm 2.16.03 $(cut -d'|' -f3 <<<"$NASM")"
if ! stamped "$TOOLS/nasm.stamp" "$NASM_STAMP"; then
    unpack "$NASM" nasm
    (cd "$NATIVE/build/nasm" && ./configure --prefix="$TOOLS" >/dev/null && make -j"$JOBS" >/dev/null && make install >/dev/null)
    echo "$NASM_STAMP" > "$TOOLS/nasm.stamp"
fi
export PATH="$TOOLS/bin:$PATH"

FFMPEG_CONF=(
    --prefix="$PREFIX/lgpl"
    --disable-everything --disable-programs --disable-doc --disable-network --disable-autodetect
    --disable-avdevice --disable-avformat --disable-avfilter --disable-swscale --disable-swresample
    --enable-decoder=h264 --enable-parser=h264
    --enable-static --disable-shared --enable-pic --enable-pthreads
    --x86asmexe=nasm
)
FFMPEG_STAMP="${FFMPEG_CONF[*]} $(cut -d'|' -f3 <<<"$FFMPEG")"
if ! stamped "$PREFIX/lgpl.stamp" "$FFMPEG_STAMP"; then
    unpack "$FFMPEG" ffmpeg
    (cd "$NATIVE/build/ffmpeg" && ./configure "${FFMPEG_CONF[@]}" >/dev/null && make -j"$JOBS" >/dev/null && make install >/dev/null)
    cp "$NATIVE/build/ffmpeg/COPYING.LGPLv2.1" "$PREFIX/lgpl/COPYING.LGPLv2.1"
    echo "$FFMPEG_STAMP" > "$PREFIX/lgpl.stamp"
fi

if $WITH_X264; then
    X264_CONF=(--disable-cli --enable-static --enable-pic --disable-lavf --disable-swscale --prefix="$PREFIX/gpl")
    # jellyfin-ffmpeg's build image passes these CFLAGS (builder/images/base-linux64/Dockerfile); x264's configure puts
    # them after its own "-O3 -ffast-math", so x264 is built at -O2. Its floating-point rate control (CRF, VBV, the
    # lookahead) then rounds as the reference's does: at -O3 the encoded pictures drift apart after some seconds of
    # some inputs (measured, VID-03).
    X264_CFLAGS="-O2 -pipe -fPIC -DPIC -D_FORTIFY_SOURCE=2 -fstack-protector-strong -pthread"
    X264_STAMP="${X264_CONF[*]} CFLAGS=$X264_CFLAGS $(cut -d'|' -f3 <<<"$X264")"
    if ! stamped "$PREFIX/gpl.stamp" "$X264_STAMP"; then
        unpack "$X264" x264
        (cd "$NATIVE/build/x264" && CFLAGS="$X264_CFLAGS" ./configure "${X264_CONF[@]}" >/dev/null && make -j"$JOBS" >/dev/null && make install >/dev/null)
        cp "$NATIVE/build/x264/COPYING" "$PREFIX/gpl/COPYING.x264"
        echo "$X264_STAMP" > "$PREFIX/gpl.stamp"
    fi
fi
echo "native libraries ready in $PREFIX"
