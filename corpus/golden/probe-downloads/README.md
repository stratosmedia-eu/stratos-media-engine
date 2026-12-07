<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden probe output of the downloaded samples

Reference ffprobe output (jellyfin-ffmpeg 8.1.3, `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe`) for the 10 samples
of `scripts/corpus/downloads.py`, fetched with `python3 -I scripts/corpus/fetch.py` into the git-ignored
`corpus/media/downloads/` (all 10 verified by SHA-256 on download).

- Command per file, run inside `corpus/media/downloads/` so `format.filename` is the bare file name:
  `ffprobe -v warning -threads 1 -print_format json -show_streams -show_chapters -show_format -i <file>`
- Output: `<item-id>.json`, the item ids of the manifest (`ietf_mkv_test1`, `ogg_vorbis_coyote`, ...).
- The ffprobe warnings on stderr (for example `Format sup detected only with low score of 1` and
  `Could not find codec parameters for stream 0 ... unspecified size` for the PGS sample) are not stored here.
  They come from the probe defaults (`analyzeduration` 0, `probesize` 5000000) and are part of what the
  comparison must allow for.
- Not verified by this card: the Jellyfin library-scan arguments (R1.3 §5.1 skeleton with the optional flags left out).
