<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden probe of the HLS output

What a player sees of a direct-stream HLS segment: `init.mp4` followed by the first media segment `seg0.mp4`,
concatenated (the byte order the player reads), probed with the reference ffprobe (`tools/reference/jellyfin-ffmpeg-8.1.3-1`)
using the probe skeleton of MENG-R1-R1.3 §5.1:
`ffprobe -v warning -threads 1 -print_format json -show_streams -show_chapters -show_format -i init_seg0.mp4`.

Inputs: `h264_aac_mp4`, `hevc_aac_mp4`, `av1_aac_mp4`, `h264_aac_fmp4` (synthetic). Each is one 3-second segment. The HLS
remux is the base HLS remux command (fMP4, copy, `-hls_time 6`); the segment files are in the git-ignored work folder.

Each `<id>.json` holds the streams with their codec parameters as the player will see them, for example the `codec_tag_string`
and the `mime_codec_string` that the reference prints (`avc1.42c00c`, `mp4a.40.2`, `av01.0.00M.08` for the three MP4 inputs).
The HEVC MP4 keeps the `hvc1` tag and prints no `mime_codec_string`.
