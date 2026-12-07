<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Reference FFmpeg for comparison tests

The pinned reference build that comparison tests run against (testing.md, CORPUS), approved on
2026-10-20. The binaries are git-ignored and excluded from backups; only this README is tracked. **Used for tests only,
never shipped or linked** (it is a GPL build).

| Folder | Release | Asset | SHA-256 (computed on download; the release publishes none) |
|--------|---------|-------|---------|
| `jellyfin-ffmpeg-8.1.3-2/` (**current**, since 2026-11-11) | github.com/jellyfin/jellyfin-ffmpeg, tag `v8.1.3-2` (2026-11-03) | `jellyfin-ffmpeg_8.1.3-2_portable_linux64-gpl.tar.xz` | `1df84d04c4322902dba81c290508cdf3d89524d210b9fe03154bea6c4e3bfbb6` |
| `jellyfin-ffmpeg-8.1.3-1/` (previous, until 2026-11-11; kept for older spikes and fixture notes) | github.com/jellyfin/jellyfin-ffmpeg, tag `v8.1.3-1` (2026-09-27) | `jellyfin-ffmpeg_8.1.3-1_portable_linux64-gpl.tar.xz` | `b86dc023c64a5a9a410e6e3a938a970460214fae78f31c1553c9f88f1c289b6a` |

Fetch on a fresh machine (Linux x64):

```bash
D=tools/reference/jellyfin-ffmpeg-8.1.3-2; mkdir -p "$D"
gh release download v8.1.3-2 -R jellyfin/jellyfin-ffmpeg -p 'jellyfin-ffmpeg_8.1.3-2_portable_linux64-gpl.tar.xz' -D "$D"
(cd "$D" && echo "1df84d04c4322902dba81c290508cdf3d89524d210b9fe03154bea6c4e3bfbb6  jellyfin-ffmpeg_8.1.3-2_portable_linux64-gpl.tar.xz" | sha256sum -c && tar -xJf ./*.tar.xz)
```

`ffmpeg -version` prints `ffmpeg version 8.1.3-Jellyfin` (both builds).

**The move to 8.1.3-2 (2026-11-11)** changed no output we compare: `golden.py --write` with each build over the
same generated media gave byte-identical goldens (2248 files: probe, keyframes, HLS, HLS-TS, HLS seek, capabilities), and
the AAC, AC-3 (`-cpuflags 0`), DTS-to-AAC and libx264 HLS lines gave byte-identical files. The six new patches are
hardware paths, asm, and one fps-frame fix in `fftools/ffmpeg_filter.c` for graph rebuilds. Scripts take its path as an option
(e.g. `scripts/corpus/generate.py --ffmpeg tools/reference/jellyfin-ffmpeg-8.1.3-2/ffmpeg`).
