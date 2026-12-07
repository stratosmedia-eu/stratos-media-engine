<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden restart-at-offset outputs

Reference HLS remux restarted at an offset (R1.3 §6 "seek model": a new job with `-ss` and `-start_number`), of three
synthetic files: `h264_aac_mp4`, `hevc_aac_mkv`, `av1_aac_mp4` (`corpus/media/synthetic/`).

- Command: the base HLS remux command (fMP4, `-hls_time 6`, copied video and audio) with `-ss 2` placed before `-i` and
  `-start_number 1` (run in a git-ignored work folder).
- `<item-id>/index.m3u8` and `<item-id>/packets.json`, as in `corpus/golden/hls/` (packet fields
  `stream_index,pts,dts,duration,size,flags`).
- `pts` values stay on the input timebase because of `-copyts`: the first packet of `h264_aac_mp4` has `pts` 25600
  (2 s at the 12800 timebase), so the output starts at 2 s, not at 0.
- The 3-second files give one segment each (`seg1.mp4`, `#EXT-X-MEDIA-SEQUENCE:1`).
