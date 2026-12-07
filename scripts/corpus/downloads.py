#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Manifest of downloadable test media samples (CORPUS-01).

Curated list of real-world sample media covering
features and formats that the synthetic generator cannot synthesize (VC-1, Dolby TrueHD,
DTS-HD Master Audio, Dolby AC-4, Blu-ray PGS subtitles, DVB subtitles, DVD VobSub, complex ASS,
and standard Matroska reference bitstreams).

Item fields:
  id              unique identifier
  file            destination filename in corpus/media/downloads/
  url             source URL from CORPUS-R1
  license         license as audited in CORPUS-R1
  redistribution  "mirror allowed" or "test-time download only"
  size            expected file size in bytes
  sha256          SHA-256 checksum
  expect          expected probe properties (container, duration, streams)
"""

ITEMS = [
    {
        "id": "ietf_mkv_test1",
        "file": "test1.mkv",
        "url": "https://raw.githubusercontent.com/ietf-wg-cellar/matroska-test-files/master/test_files/test1.mkv",
        "license": "BSD-2-Clause / CC-BY-4.0",
        "redistribution": "mirror allowed",
        "size": 23339337,
        "sha256": "0996a309ff2095910b9d30d5253b044d637154297ddf7d0bda7f3adedf5addc1",
        "expect": {
            "container": "matroska",
            "duration": 87.336,
            "streams": [
                {"codec_type": "video", "codec_name": "msmpeg4v2", "width": 854, "height": 480},
                {"codec_type": "audio", "codec_name": "mp3", "channels": 2, "channel_layout": "stereo", "sample_rate": 48000},
            ],
        },
    },
    {
        "id": "ogg_vorbis_coyote",
        "file": "coyote.ogg",
        "url": "https://samples.ffmpeg.org/ogg/Vorbis/coyote.ogg",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 1536315,
        "sha256": "42f09baa7dcdd15af07d0a3312d0eae12a2d6058bc795ca6bc293be04edb0680",
        "expect": {
            "container": "ogg",
            "duration": 76.488,
            "streams": [
                {"codec_type": "audio", "codec_name": "vorbis", "channels": 2, "channel_layout": "stereo", "sample_rate": 48000},
            ],
        },
    },
    {
        "id": "vc1_truehd_m2ts",
        "file": "vc1-with-truehd.m2ts",
        "url": "https://samples.ffmpeg.org/A-codecs/TrueHD/vc1-with-truehd.m2ts",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 10485760,
        "sha256": "6be3d4610db236096ca2cb48619393f46a857e4607c7f3300c180b329110647b",
        "expect": {
            "container": "mpegts",
            "duration": 5.902,
            "streams": [
                {"codec_type": "video", "codec_name": "vc1", "width": 1920, "height": 1080},
                {"codec_type": "audio", "codec_name": "truehd", "channels": 6, "sample_rate": 48000},
                {"codec_type": "audio", "codec_name": "ac3", "channels": 6, "sample_rate": 48000},
                {"codec_type": "audio", "codec_name": "ac3", "channels": 6, "sample_rate": 48000},
                {"codec_type": "audio", "codec_name": "ac3", "channels": 6, "sample_rate": 48000},
                {"codec_type": "audio", "codec_name": "ac3", "channels": 6, "sample_rate": 48000},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
            ],
        },
    },
    {
        "id": "ac3_broadway",
        "file": "Broadway-5.1-48khz-448kbit.ac3",
        "url": "https://samples.ffmpeg.org/A-codecs/AC3/Broadway-5.1-48khz-448kbit.ac3",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 1903104,
        "sha256": "d359a455b048620726b43afdb09eb338dd07f6fad46001d0e9d2bea896c384d1",
        "expect": {
            "container": "ac3",
            "duration": 33.984,
            "streams": [
                {"codec_type": "audio", "codec_name": "ac3", "channels": 6, "sample_rate": 48000},
            ],
        },
    },
    {
        "id": "dtshd_ma_71",
        "file": "Master_Audio_7.1.dts",
        "url": "https://samples.ffmpeg.org/A-codecs/DTS/dts/Master%20Audio%207.1.dts",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 5242880,
        "sha256": "08b6289cceedadfd2e9e7be833e60bb8afd751564cf5e6543fecbc6a3a22f8d9",
        "expect": {
            "container": "dts",
            "duration": None,
            "streams": [
                {"codec_type": "audio", "codec_name": "dts", "channels": 8, "channel_layout": "7.1", "sample_rate": 48000},
            ],
        },
    },
    {
        "id": "ac4_believer",
        "file": "believer.mp4",
        "url": "https://samples.ffmpeg.org/A-codecs/ac-4/believer.mp4",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 6587109,
        "sha256": "234a21fc965ddbc6e3a2a53f5eb7e0297eb2600129e74cb420c21f693ee98e8e",
        "expect": {
            "container": "mp4",
            "duration": 205.013,
            "streams": [
                {"codec_type": "audio", "codec_name": "ac4", "channels": 2, "sample_rate": 48000},
            ],
        },
    },
    {
        "id": "pgs_sub_20",
        "file": "Subpictures_20.sup",
        "url": "https://samples.ffmpeg.org/sub/BluRay/Subpictures_20.sup",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 913926,
        "sha256": "5147481961a2dcd2dacbbe51053f322b0477eaf2f462bee35b9697ee9b1065ba",
        "expect": {
            "container": "sup",
            "duration": None,
            "streams": [
                {"codec_type": "subtitle", "codec_name": "hdmv_pgs_subtitle"},
            ],
        },
    },
    {
        "id": "ts_dvb_sub",
        "file": "dvbtnorway_1.ts",
        "url": "https://samples.ffmpeg.org/archive/all/mpegts+h264++dvbsub+dvbtnorway_1.ts",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 5242880,
        "sha256": "55eebf6f376282fc302fda49ff7e996a5e2a957914e25eed32dd99d940381230",
        "expect": {
            "container": "mpegts",
            "duration": 20.620,
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 720, "height": 576},
                {"codec_type": "audio", "codec_name": "aac_latm", "channels": 2, "sample_rate": 48000},
                {"codec_type": "subtitle", "codec_name": "dvb_teletext", "width": 492, "height": 250},
                {"codec_type": "subtitle", "codec_name": "dvb_subtitle"},
                {"codec_type": "subtitle", "codec_name": "dvb_subtitle"},
                {},
                {},
                {},
            ],
        },
    },
    {
        "id": "mkv_vobsub",
        "file": "reddwarf-vobsub.mkv",
        "url": "https://samples.ffmpeg.org/archive/all/matroska+h264+mp3+dvdsub+reddwarf-vobsub.mkv",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 5763403,
        "sha256": "9e7bad1400a472e37b7e5b271d90ea0c5b4ad99aa19ad16ab7295c904b4042ed",
        "expect": {
            "container": "matroska",
            "duration": 60.248,
            "streams": [
                {"codec_type": "video", "codec_name": "h264", "width": 640, "height": 480},
                {"codec_type": "audio", "codec_name": "mp3", "channels": 2, "sample_rate": 48000},
                {"codec_type": "audio", "codec_name": "mp3", "channels": 2, "sample_rate": 48000},
                {"codec_type": "subtitle", "codec_name": "dvd_subtitle", "width": 720, "height": 576},
            ],
        },
    },
    {
        "id": "ass_sub_02",
        "file": "test_02.ass",
        "url": "https://samples.ffmpeg.org/Matroska/subtitles/test_02.ass",
        "license": "none stated (samples.ffmpeg.org archive, no licence published; test-time download only, never mirrored)",
        "redistribution": "test-time download only",
        "size": 1783,
        "sha256": "db4c0fe806c54db329f24a8a1f4b54f84b1280e8e9949ace0f4e58f400b33dbc",
        "expect": {
            "container": "ass",
            "duration": None,
            "streams": [
                {"codec_type": "subtitle", "codec_name": "ass"},
            ],
        },
    },
]
