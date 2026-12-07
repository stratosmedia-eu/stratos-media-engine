#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
#
# Downloads the reference upstream sources at the exact commits recorded in upstream/README.md.
# Read-only shallow clones: never edit, build or reference them. Checkouts are git-ignored; only this script and
# README.md are tracked.
# Usage (from anywhere): bash upstream/fetch-upstream.sh
# Windows PowerShell: & "C:\Program Files\Git\bin\bash.exe" upstream/fetch-upstream.sh
set -euo pipefail
cd "$(dirname "$0")"

# fetch <folder> <url> <commit>
fetch() {
  local name=$1 url=$2 commit=$3
  if [ -d "$name/.git" ]; then
    echo "skip  $name (already present)"
    return
  fi
  git init -q "$name"
  git -C "$name" remote add origin "$url"
  git -C "$name" fetch -q --depth 1 origin "$commit"
  git -C "$name" checkout -q FETCH_HEAD
  echo "ok    $name @ ${commit:0:12}"
}

# jellyfin-ffmpeg v8.1.3-2 and the FFmpeg release it is based on (n8.1.3)
fetch jellyfin-ffmpeg https://github.com/jellyfin/jellyfin-ffmpeg.git 7250de8375a4959ac1c25c139ce9789fdac199fb
fetch ffmpeg https://code.ffmpeg.org/FFmpeg/FFmpeg.git 1041abdc962f4cc4f394aa8de9dc5236c0c3b9e7
# Jellyfin server v12.4: the command lines its EncodingHelper builds (the target of the compatible command line)
fetch jellyfin https://github.com/jellyfin/jellyfin.git 83d0d0e7f76e23e2e085c8ff67d28b772d35967d
# rav1d v1.1.0: the Rust port of dav1d that keeps its assembly (the pattern D-31 follows)
fetch rav1d https://github.com/memorysafety/rav1d.git 782dab2135ea64a057c097088a13eb8ed3cc3320
# libplacebo v7.387.0: GPU rendering and tone mapping (official repository on VideoLAN's GitLab)
fetch libplacebo https://code.videolan.org/videolan/libplacebo.git 275f7dea27924cdd34ab2e6c20e448b6bc4fab65
# glibc 2.39: libm's cbrtf, which the reference's AAC encoder calls (not correctly rounded; the AAC encoder port needs it)
fetch glibc https://sourceware.org/git/glibc.git ef321e23c20eebc6d6fb4044425c00e6df27b05f
