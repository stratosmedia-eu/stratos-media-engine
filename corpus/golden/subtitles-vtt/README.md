<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden subtitle conversion to WebVTT

Reference conversion of the subtitle streams of the synthetic MKV files to WebVTT (MENG-R1-R1.3.md §11, the external
text-to-srt case generalised to `webvtt`), made by the reference build (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`):

`ffmpeg -nostdin -y -v error -i corpus/media/synthetic/<id>.mkv -map 0:1 -c:s webvtt <id>.vtt`

- `h264_srt.vtt`: from the SRT stream (two cues).
- `h264_ass.vtt`: from the ASS stream; the italic span of the ASS text becomes an inline `<i>` tag in the output (the
  writer's rule for other styles was not read here).
- Timestamps are written with the short form (`00:00.500`) when the hours are zero.
