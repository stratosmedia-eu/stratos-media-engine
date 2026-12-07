<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden capability-query outputs

Output of the reference build `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg` (8.1.3-Jellyfin), stdout and stderr
together, used as parser test data for the `sme` command line (CLI-02 forwards these queries).

| File | Command |
|---|---|
| `version.txt` | `ffmpeg -version` (banner included, as the command prints it) |
| `encoders.txt` | `ffmpeg -hide_banner -encoders` |
| `decoders.txt` | `ffmpeg -hide_banner -decoders` |
| `filters.txt` | `ffmpeg -hide_banner -filters` |
| `hwaccels.txt` | `ffmpeg -hide_banner -hwaccels` |
| `h-filter-scale_vaapi.txt` | `ffmpeg -hide_banner -h filter=scale_vaapi` |

Line counts (from `wc -l`): encoders 228, decoders 561, filters 566, hwaccels 9, scale_vaapi help 35.
The `-hide_banner` flag is added to the list queries only; the version output keeps its banner.
These outputs depend on the build: the reference build's list is the one the parser must read, not a claim about other builds.
