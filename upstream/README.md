<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# upstream/: reference sources

Read-only shallow checkouts of the projects SME studies or ports code from. **Never edit, build, link or reference
them.** The checkouts are git-ignored (and excluded from backups by `.backupignore`); this file and
`fetch-upstream.sh` are tracked. In a fresh clone run `bash upstream/fetch-upstream.sh`. A changed pin changes both
files in the same commit, and ported files keep the commit they were ported from until they are re-checked.

Licences were read from each checkout's LICENSE/COPYING files and sample source headers on 2026-10-20.

| Folder | Source | Commit | License | Use |
|--------|--------|--------|---------|-----|
| `jellyfin-ffmpeg` | github.com/jellyfin/jellyfin-ffmpeg, tag `v8.1.3-2` | `7250de8375a4` | Same as FFmpeg: `LICENSE.md` identical to FFmpeg's (LGPL-2.1-or-later overall, GPL-2.0-or-later parts listed there; COPYING.GPLv2/GPLv3/LGPLv2.1/LGPLv3 included). The tree is pristine FFmpeg 8.1.3 plus **106 patches in `debian/patches/`** (listed in `series`), applied at build time | **Port with provenance.** Check each file's own header: LGPL or permissive → core; GPL-only → `crates/gpl/` only. A port of a patch cites the patch file |
| `ffmpeg` | code.ffmpeg.org/FFmpeg/FFmpeg (FFmpeg's primary since 2025; github.com/FFmpeg/FFmpeg is a read-only mirror with the same commits), tag `n8.1.3` (the release jellyfin-ffmpeg 8.1.3-2 is based on, as 8.1.3-1 was, per its `VERSION` and `debian/changelog`) | `1041abdc962f` | `LICENSE.md`: most files LGPL-2.1-or-later, some MIT/X11/BSD-style; optional parts GPL-2.0-or-later (`--enable-gpl`, the files are listed in `LICENSE.md`); some external libraries make it GPLv3 or non-free | **Port with provenance**, same per-file rule. Also the reference for comparison tests (testing.md) |
| `jellyfin` | github.com/jellyfin/jellyfin, tag `v12.4` | `83d0d0e7f76e` | `LICENSE`: GPL-2.0 text; its packages declare GPL-3.0-only (e.g. `MediaBrowser.Controller.csproj`); source files carry no licence header | **Read only.** The command lines `MediaBrowser.Controller/MediaEncoding/EncodingHelper.cs` builds are the target of the compatible command line (E-03). **Never copy or port its code** (GPL; the header check refuses `Derived from: jellyfin/…`) |
| `rav1d` | github.com/memorysafety/rav1d, tag `v1.1.0` | `782dab2135ea` | `COPYING`: BSD-2-Clause (VideoLAN, dav1d authors, ISRG); `Cargo.toml` says `BSD-2-Clause` | Pattern for Rust + kept assembly; candidate AV1 decoder dependency; port with provenance (keeps BSD-2-Clause) |
| `libplacebo` | code.videolan.org/videolan/libplacebo, tag `v7.387.0` | `275f7dea2792` | `LICENSE`: LGPL-2.1 text; source headers say "version 2.1 of the License, or (at your option) any later version" (e.g. `src/tone_mapping.c`) → LGPL-2.1-or-later | Tone mapping and GPU rendering reference; candidate dependency; port with provenance into the core |
| `glibc` | sourceware.org/git/glibc.git, tag `glibc-2.39` | `ef321e23c20e` | Source headers: LGPL-2.1-or-later (e.g. `sysdeps/ieee754/flt-32/s_cbrtf.c`); some files other licences, check each | **Port with provenance**, per-file rule. Only libm functions whose exact bits the reference's output depends on (`cbrtf` in the AAC escape-band cost) |

Pins checked 2026-10-27: jellyfin v12.2 → v12.4 (EncodingHelper unchanged; v12.3/12.4 fix the half top-and-bottom 3D
image-extraction filter, pass `-sub_charenc` for subtitle charsets .NET cannot read, and skip probes without frame size),
libplacebo v7.360.1 → v7.387.0 (nothing ported from either; licences re-read, unchanged). jellyfin-ffmpeg v8.1.3-1, FFmpeg
n8.1.3 and rav1d v1.1.0 are current (FFmpeg n9.0.2 exists, but jellyfin-ffmpeg is still on 8.1.3).
Checked again 2026-11-02 (`git ls-remote` tags): all five pins are still the latest releases; nothing to update.
Checked 2026-11-09 (weekly upstream check): jellyfin-ffmpeg **v8.1.3-2** exists (2026-11-03; FFmpeg base still 8.1.3, six
new patches P0101–P0106, all hardware paths or asm except P0106 in `fftools/ffmpeg_filter.c`). Moved to v8.1.3-2 on
2026-11-11, with the comparison reference (`tools/reference/README.md`): regenerated goldens (2248 files) and the
AAC, AC-3, DTS and libx264 lines are byte-identical between the two builds. No ported file is affected (every port cites
pristine `ffmpeg/`). The other pins are current.

Every file ported into this repository gets a row in the root `UPSTREAM.md` (checked by `scripts/ci/check-headers.py`).
