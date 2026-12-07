<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# FATE reference files (framecrc)

Byte-for-byte copies of `tests/ref/fate/<name>` of FFmpeg at the commit pinned in `upstream/README.md` (`1041abdc962f`,
n8.1.3), the expected output of the FATE cases `fate-<name>` of `tests/fate/matroska.mak`. They are plain data
without a header (FFmpeg's reference files carry none, so they cannot be given ours); `scripts/corpus/fate.py` compares
`sme`'s `fate_framecrc` example against them (FATE-02). The files are small (under 5 KB each) and contain no FFmpeg code.
Licence of the project they come from: LGPL-2.1-or-later for the core (FFmpeg `LICENSE.md`); to be confirmed
because the files themselves state none.
