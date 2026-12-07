<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Tiny FLV fixtures (K20, TAIL-08)

FLV files for the FLV reader (`TAIL-08`). Made by the reference build (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`,
8.1.3-Jellyfin) with `-nostdin -y -v error -fflags +bitexact -flags:a +bitexact -flags:v +bitexact`. Every file is under 4 KiB.
Probe subsets: `corpus/golden/fixtures-probe/<file>.probe.json`.

| File | Bytes | Command (lavfi inputs as shown) |
|---|---|---|
| `flv_h264_aac.flv` | 2989 | `-f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -f flv` |
| `flv_audio_only.flv` | 1430 | `-f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -c:a aac -ac 1 -b:a 32k -f flv` |
| `flv_keyframe_index.flv` | 3271 | as `flv_h264_aac.flv`, plus `-flvflags add_keyframe_index`; the `onMetaData` carries `keyframes` and `filepositions` |

Checked: `flv_h264_aac.flv` has h264 video and aac audio; `flv_audio_only.flv` has only aac; `flv_keyframe_index.flv` has
the `keyframes` and `filepositions` keys in its script tag (byte search for the names). Enhanced FLV (fourcc) was not made:
the reference build's FLV muxer writes the legacy codec ids in these commands.

## FLV with and without a duration value
`flv_pipe_meta_duration0.flv` (2,989 bytes): the same H.264 64x36 and AAC 8 kHz mono input as `flv_h264_aac.flv`, written to a
pipe (`... -f flv - | cat > file`, so the output is not seekable). The reference keeps the `duration` key in `onMetaData` with
the value 0.0 (checked with a byte search and a double decode after `duration`); ffprobe's format duration is 0.228 s from
the packets.

`flv_meta_no_duration.flv` (2,989 bytes): the same bytes with the one `duration` key renamed to `dur_tion` (same length,
`python3 -I` in `make.sh`). The reference's build never omits the key, so this is the only way to get
`onMetaData` without `duration` here. ffprobe reads it as a tag `dur_tion` = `0` and the same 0.228 s duration.
