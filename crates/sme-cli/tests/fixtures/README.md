<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Fixtures of the `sme` program tests

## S31: mid-run hand-over (2026-10-31)

| File | Size | Made with |
|---|---|---|
| `s31_late_break.mkv` | 57507 | reference build: `testsrc2` 64x64 at 12 fps + `sine=f=330` 10 s, `-c:v libx264 -preset ultrafast -crf 40 -g 12 -c:a aac -b:a 16k -ar 8000 -ac 1`; then the 28 bytes after the id and size of the seventh cluster (offset 34958) set to zero (`python3`: `b[c+12:c+40] = bytes(28)`). `sme` stops there with "variable-length integer starts with a zero byte" after two 2-second segments |
