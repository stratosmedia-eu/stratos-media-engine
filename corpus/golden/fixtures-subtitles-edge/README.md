<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden WebVTT of the subtitle edge cases (K27)

One WebVTT file per input in `crates/sme-media/tests/fixtures/subtitles/edge/` (named `<input>.vtt`), made with the
reference build (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`, 8.1.3-Jellyfin):

```bash
ffmpeg -nostdin -y -v error -i <input> -c:s webvtt -f webvtt <input>.vtt
```

All seven inputs were accepted (rc 0). The table of what each input tests, and what the reference did with it, is in
`crates/sme-media/tests/fixtures/subtitles/edge/README.md`.
