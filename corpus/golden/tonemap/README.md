<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden tone-mapping frame hashes

Reference software HDR to SDR tone mapping (the `tonemapx` filter, MENG-R1-R1.3 §9 A) of the first 30 frames of
`hevc_hdr10_tags.mkv`, hashed per frame with `framemd5`.

Command (reference `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`):
`ffmpeg -nostdin -v error -i corpus/media/synthetic/hevc_hdr10_tags.mkv -map 0:v:0 -vf "tonemapx=tonemap=hable:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p" -frames:v 30 -f framemd5 <out>.txt`

- `hevc_hdr10_tags.txt`: the `framemd5` output (header lines, then one line per frame: stream, frame, size, MD5).
- The input has HDR10 colour tags but no mastering-display data and no grading (see the synthetic set), so the
  hashes test the filter's output on those frames only; they are not a quality reference.
- The filter is a jellyfin-ffmpeg patch (P0053, the provenance note of that patch); the hash compares this build
  with itself. A port must match the hashes within a stated tolerance (testing.md), which this file does not give.
- `hable` and the other options are an example; Jellyfin's exact tone-map arguments per client are not reproduced here.
