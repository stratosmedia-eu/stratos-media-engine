#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Manifest of the synthetic test media set (CORPUS-01a).

Why a Python module and not `corpus/synthetic.json`: scripts/ci/check-headers.py requires a `#`, `//` or `<!--`
SPDX comment on the first line of every tracked `.json` file, which JSON cannot hold. The manifest is plain data
(nothing runs on import besides building the lists below); generate.py validates it before using it.

Item fields:
  id        unique name
  file      output file name inside the output folder
  encoders  FFmpeg encoders the item needs; the item is skipped when the local FFmpeg lacks one
  side      optional {name: text} files written to a temp folder, referenced in args as {work}/<name>
  args      FFmpeg arguments between the global options and the output file (lavfi sources, codecs, muxer flags)
  expect    what ffprobe must report: container (a token of format_name), duration (seconds, +-0.1),
            optional fragmented (MP4: the file holds moof boxes), streams (in file order, each a dict of
            ffprobe stream fields; numbers are compared as numbers, everything else as text)
"""

DURATION = 3.0
SIZE = "320x180"
VIDEO_SRC = ["-f", "lavfi", "-i", f"testsrc2=size={SIZE}:rate=25:duration={DURATION}"]
TONE = ["-f", "lavfi", "-i", f"sine=frequency=440:sample_rate=48000:duration={DURATION}"]  # mono
# Stereo sources: the left channel carries the tone/noise, the right one the same signal.
TONE2 = ["-f", "lavfi", "-i", f"sine=frequency=440:sample_rate=48000:duration={DURATION},pan=stereo|c0=c0|c1=c0"]
NOISE2 = ["-f", "lavfi", "-i",
          f"anoisesrc=color=pink:sample_rate=48000:duration={DURATION}:amplitude=0.3,pan=stereo|c0=c0|c1=c0"]
# 5.1 from one mono source: every channel carries the same signal (enough for property checks).
TO_51 = ["-af", "pan=5.1|FL=c0|FR=c0|FC=c0|LFE=c0|BL=c0|BR=c0"]


def video(codec, pix_fmt="yuv420p"):
    return {"codec_type": "video", "codec_name": codec, "width": 320, "height": 180, "pix_fmt": pix_fmt}


def audio(codec, channels=2, layout="stereo"):
    return {"codec_type": "audio", "codec_name": codec, "channels": channels, "channel_layout": layout,
            "sample_rate": 48000}


X264 = ["-c:v", "libx264", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "25"]
X265 = ["-c:v", "libx265", "-preset", "ultrafast", "-pix_fmt", "yuv420p", "-g", "25", "-x265-params", "log-level=error"]
AV1 = ["-c:v", "libsvtav1", "-preset", "12", "-pix_fmt", "yuv420p", "-g", "25"]
AAC = ["-c:a", "aac", "-b:a", "96k"]

ITEMS = [
    {"id": "h264_aac_mkv", "file": "h264_aac_stereo.mkv", "encoders": ["libx264", "aac"],
     "args": VIDEO_SRC + TONE2 + X264 + AAC,
     "expect": {"container": "matroska", "duration": DURATION, "streams": [video("h264"), audio("aac")]}},
    {"id": "h264_aac_mp4", "file": "h264_aac_stereo.mp4", "encoders": ["libx264", "aac"],
     "args": VIDEO_SRC + TONE2 + X264 + AAC + ["-movflags", "+faststart"],
     "expect": {"container": "mp4", "duration": DURATION, "streams": [video("h264"), audio("aac")]}},
    {"id": "h264_aac_fmp4", "file": "h264_aac_stereo_frag.mp4", "encoders": ["libx264", "aac"],
     "args": VIDEO_SRC + TONE2 + X264 + AAC + ["-movflags", "frag_keyframe+empty_moov+default_base_moof"],
     "expect": {"container": "mp4", "duration": DURATION, "fragmented": True,
                "streams": [video("h264"), audio("aac")]}},
    {"id": "h264_aac_ts", "file": "h264_aac_stereo.ts", "encoders": ["libx264", "aac"],
     "args": VIDEO_SRC + TONE2 + X264 + AAC + ["-f", "mpegts"],
     "expect": {"container": "mpegts", "duration": DURATION, "streams": [video("h264"), audio("aac")]}},
    {"id": "hevc_aac_mkv", "file": "hevc_aac_stereo.mkv", "encoders": ["libx265", "aac"],
     "args": VIDEO_SRC + TONE2 + X265 + AAC,
     "expect": {"container": "matroska", "duration": DURATION, "streams": [video("hevc"), audio("aac")]}},
    {"id": "hevc_aac_mp4", "file": "hevc_aac_stereo.mp4", "encoders": ["libx265", "aac"],
     "args": VIDEO_SRC + TONE2 + X265 + AAC + ["-tag:v", "hvc1", "-movflags", "+faststart"],
     "expect": {"container": "mp4", "duration": DURATION, "streams": [video("hevc"), audio("aac")]}},
    {"id": "hevc_aac_ts", "file": "hevc_aac_stereo.ts", "encoders": ["libx265", "aac"],
     "args": VIDEO_SRC + TONE2 + X265 + AAC + ["-f", "mpegts"],
     "expect": {"container": "mpegts", "duration": DURATION, "streams": [video("hevc"), audio("aac")]}},
    {"id": "av1_opus_mkv", "file": "av1_opus_stereo.mkv", "encoders": ["libsvtav1", "libopus"],
     "args": VIDEO_SRC + TONE2 + AV1 + ["-c:a", "libopus", "-b:a", "96k"],
     "expect": {"container": "matroska", "duration": DURATION, "streams": [video("av1"), audio("opus")]}},
    {"id": "av1_aac_mp4", "file": "av1_aac_stereo.mp4", "encoders": ["libsvtav1", "aac"],
     "args": VIDEO_SRC + TONE2 + AV1 + AAC + ["-movflags", "+faststart"],
     "expect": {"container": "mp4", "duration": DURATION, "streams": [video("av1"), audio("aac")]}},
    {"id": "aac_51_m4a", "file": "aac_51.m4a", "encoders": ["aac"],
     "args": TONE + TO_51 + ["-c:a", "aac", "-b:a", "256k", "-f", "mp4"],
     "expect": {"container": "mp4", "duration": DURATION, "streams": [audio("aac", 6, "5.1")]}},
    {"id": "opus_stereo_mka", "file": "opus_stereo.mka", "encoders": ["libopus"],
     "args": NOISE2 + ["-c:a", "libopus", "-b:a", "96k"],
     "expect": {"container": "matroska", "duration": DURATION, "streams": [audio("opus")]}},
    {"id": "flac_stereo_flac", "file": "flac_stereo.flac", "encoders": ["flac"],
     "args": TONE2 + ["-c:a", "flac"],
     "expect": {"container": "flac", "duration": DURATION, "streams": [audio("flac")]}},
    {"id": "flac_51_mka", "file": "flac_51.mka", "encoders": ["flac"],
     "args": TONE + TO_51 + ["-c:a", "flac"],
     "expect": {"container": "matroska", "duration": DURATION, "streams": [audio("flac", 6, "5.1")]}},
    {"id": "ac3_51_mka", "file": "ac3_51.mka", "encoders": ["ac3"],
     "args": TONE + TO_51 + ["-c:a", "ac3", "-b:a", "384k"],
     "expect": {"container": "matroska", "duration": DURATION, "streams": [audio("ac3", 6, "5.1(side)")]}},
    {"id": "h264_srt_mkv", "file": "h264_srt.mkv", "encoders": ["libx264", "srt"],
     "side": {"sub.srt": "1\n00:00:00,500 --> 00:00:01,500\nHello, SME\n\n2\n00:00:01,800 --> 00:00:02,800\nSecond line\n"},
     "args": VIDEO_SRC + ["-i", "{work}/sub.srt"] + X264 + ["-c:s", "srt"],
     "expect": {"container": "matroska", "duration": DURATION,
                "streams": [video("h264"), {"codec_type": "subtitle", "codec_name": "subrip"}]}},
    {"id": "h264_ass_mkv", "file": "h264_ass.mkv", "encoders": ["libx264", "ass"],
     "side": {"sub.ass": (
         "[Script Info]\nScriptType: v4.00+\nPlayResX: 320\nPlayResY: 180\n\n"
         "[V4+ Styles]\nFormat: Name, Fontname, Fontsize, PrimaryColour, SecondaryColour, OutlineColour, BackColour, "
         "Bold, Italic, Underline, StrikeOut, ScaleX, ScaleY, Spacing, Angle, BorderStyle, Outline, Shadow, "
         "Alignment, MarginL, MarginR, MarginV, Encoding\n"
         "Style: Default,Arial,20,&H00FFFFFF,&H000000FF,&H00000000,&H00000000,0,0,0,0,100,100,0,0,1,1,0,2,10,10,10,1\n\n"
         "[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n"
         "Dialogue: 0,0:00:00.50,0:00:01.50,Default,,0,0,0,,Hello {\\i1}SME{\\i0}\n"
         "Dialogue: 0,0:00:01.80,0:00:02.80,Default,,0,0,0,,Second line\n")},
     "args": VIDEO_SRC + ["-i", "{work}/sub.ass"] + X264 + ["-c:s", "ass"],
     "expect": {"container": "matroska", "duration": DURATION,
                "streams": [video("h264"), {"codec_type": "subtitle", "codec_name": "ass"}]}},
    {"id": "hevc_hdr10_tags_mkv", "file": "hevc_hdr10_tags.mkv", "encoders": ["libx265"],
     "args": VIDEO_SRC + ["-c:v", "libx265", "-preset", "ultrafast", "-pix_fmt", "yuv420p10le", "-g", "25",
                          "-x265-params", "log-level=error",
                          "-color_primaries", "bt2020", "-color_trc", "smpte2084", "-colorspace", "bt2020nc",
                          "-color_range", "tv"],
     "expect": {"container": "matroska", "duration": DURATION,
                "streams": [dict(video("hevc", "yuv420p10le"), color_primaries="bt2020",
                                 color_transfer="smpte2084", color_space="bt2020nc", color_range="tv")]}},
]
