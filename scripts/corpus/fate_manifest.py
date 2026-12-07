# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Manifest of the FFmpeg FATE cases `sme` is checked against (FATE-01, E-12, E-27).

Each case is one `fate-*` target of `upstream/ffmpeg/tests/fate/*.mak` (the pinned commit, `upstream/README.md`).
The fate-suite samples and the expected outputs the cases name are fetched from https://fate-suite.ffmpeg.org/ by
`scripts/corpus/fate.py` into the git-ignored `corpus/media/fate-suite/`; nothing in here is committed media, and `sme`
itself never touches the network (the download happens at test time only).

Case fields:
  name       the FATE target without the `fate-` prefix
  mak        the makefile it comes from (under tests/fate/)
  kind       `decode` (fate_decode example -> PCM), `encode` (fate_encode example -> reference decode -> PCM),
             `framecrc` (fate_framecrc example -> FFmpeg's framecrc lines of `-c copy`, FATE-02)
  codec      what the example is told (`ac3`, `ac3_fixed`, `dts`)
  sample     the input in the fate-suite
  ref        the expected output in the fate-suite (`framecrc` cases: None, the file is `local_ref`, committed)
  local_ref  `framecrc` only: the reference under `corpus/golden/fate/ref/` (a copy of FFmpeg's tests/ref/fate file)
  which      `framecrc` only: the streams copied, `all`, `a`, `v` or `s`
  out_format `s16le` or `f32le` (the FATE command's `-f`)
  downmix    `mono`, `stereo` or None (the FATE command's `-downmix`)
  cmp        how FATE compares (a `framecrc` case: every `#tb` and packet line must be equal, nothing else is read: the
             `#extradata`, `#codec_id` ... lines describe the codec, not the demuxer; tolerance 0; `ignore` names packet columns
             left out of the comparison; `untimed` also leaves out dts and pts of a packet `sme` gives no time, with the reason next
             to the case), with its numbers (the tolerance of the case): mode `maxdiff` (tiny_psnr MAXDIFF, passes
             when it is at most `fuzz`) or `stddev` (tiny_psnr stddev, within `fuzz` of `target`); sizes within
             `size_tolerance` (default 0);
             `unit` s16 or f32; `fuzz` (FATE default 1); `shift`; `target`; `size_tolerance`
  sme_code   the `sme` code the case checks
  expect     `pass` or `unsupported`: what `sme` does today; the runner fails on any other outcome
  reason     why a case is expected to be unsupported (a listed gap, not a bug in the case)

`PENDING` lists FATE cases of served formats that are not run yet, each with the reason.
"""

BASE_URL = "https://fate-suite.ffmpeg.org/"
MAK_COMMIT_NOTE = "tests/fate/*.mak and tests/ref/fate/ at the commit pinned in upstream/README.md"

_AC3_FLOAT = "crates/sme-audio/src/ac3/decoder.rs (float decoder, Ac3Decoder)"
_AC3_FIXED = "crates/sme-audio/src/ac3/decoder.rs (fixed-point decoder, Precision::Fixed)"
_DTS = "crates/sme-audio/src/dca/ (DcaDecoder, the core decoder)"
_AC3_ENC = "crates/sme-audio/src/ac3/encoder.rs (float encoder, Ac3Encoder)"

# FATE's rule (tests/fate-run.sh `compare`): the case passes when |value - target| <= fuzz. `oneoff` compares tiny_psnr's
# MAXDIFF with 0 and `fuzz` defaults to 1, so a 16-bit sample may be one step off; sizes must be equal unless the case has
# a `size_tolerance`. That is FATE's own bound, applied unchanged: the float AC-3 and DTS decoders here are scalar, the
# reference's are SIMD and round by an ulp differently (docs/SERVED.md), which the one step allows for.


def _pcm(name, sample, ref, codec, code, downmix=None, expect="pass", reason=None, mak="ac3.mak"):
    return {
        "name": name, "mak": mak, "kind": "decode", "codec": codec, "sample": sample, "ref": ref,
        "out_format": "s16le", "downmix": downmix,
        "cmp": {"mode": "maxdiff", "unit": "s16", "fuzz": 1},
        "sme_code": code, "expect": expect, "reason": reason,
    }


def _dca(name, expect="pass", reason=None):
    return {
        "name": f"dca-{name}", "mak": "dca.mak", "kind": "decode", "codec": "dts",
        "sample": f"dts/dcadec-suite/{name}.dtshd", "ref": f"dts/dcadec-suite/{name}.f32",
        "out_format": "f32le", "downmix": None,
        # FUZZ = 9 and CMP_UNIT = f32 in dca.mak: MAXDIFF is the largest float difference times 2**24, below 9
        "cmp": {"mode": "maxdiff", "unit": "f32", "fuzz": 9},
        "sme_code": _DTS, "expect": expect, "reason": reason,
    }


_CRC_DEMUX = "crates/sme-media/src/remux/mkv_source.rs (MatroskaPacketSource, through the fate_framecrc example)"
_CRC_ENC = ("the track has ContentEncodings ({}); `MatroskaPacketSource` returns the stored bytes and does not undo "
            "the compression, so the packet sizes and checksums cannot match (the remux paths refuse such tracks)")


def _framecrc(name, sample, which, expect="pass", encoding=None, ignore=(), untimed=False):
    return {
        "name": name, "mak": "matroska.mak", "kind": "framecrc", "codec": None, "sample": sample, "ref": None,
        "local_ref": f"corpus/golden/fate/ref/{name}.framecrc", "which": which, "out_format": None, "downmix": None,
        "cmp": {"mode": "lines", "unit": None, "fuzz": 0, "ignore": ignore, "untimed": untimed},
        "sme_code": _CRC_DEMUX, "expect": expect,
        "reason": _CRC_ENC.format(encoding) if encoding else None,
    }


_EXT = "the stream has a core extension (XCH, XXCH, X96 or XBR); the reference decodes it, `sme` has no port and falls back"

CASES = [
    _pcm("ac3-2.0", "ac3/monsters_inc_2.0_192_small.ac3", "ac3/monsters_inc_2.0_192_small_v2.pcm", "ac3", _AC3_FLOAT),
    _pcm("ac3-4.0", "ac3/millers_crossing_4.0.ac3", "ac3/millers_crossing_4.0_v2.pcm", "ac3", _AC3_FLOAT),
    _pcm("ac3-4.0-downmix-mono", "ac3/millers_crossing_4.0.ac3", "ac3/millers_crossing_4.0_mono_v2.pcm", "ac3",
         _AC3_FLOAT, downmix="mono"),
    _pcm("ac3-4.0-downmix-stereo", "ac3/millers_crossing_4.0.ac3", "ac3/millers_crossing_4.0_stereo_v2.pcm", "ac3",
         _AC3_FLOAT, downmix="stereo"),
    _pcm("ac3-5.1", "ac3/monsters_inc_5.1_448_small.ac3", "ac3/monsters_inc_5.1_448_small_v2.pcm", "ac3", _AC3_FLOAT),
    _pcm("ac3-5.1-downmix-mono", "ac3/monsters_inc_5.1_448_small.ac3", "ac3/monsters_inc_5.1_448_small_mono_v2.pcm",
         "ac3", _AC3_FLOAT, downmix="mono"),
    _pcm("ac3-5.1-downmix-stereo", "ac3/monsters_inc_5.1_448_small.ac3",
         "ac3/monsters_inc_5.1_448_small_stereo_v2.pcm", "ac3", _AC3_FLOAT, downmix="stereo"),
    _pcm("ac3-fixed-2.0", "ac3/monsters_inc_2.0_192_small.ac3", "ac3/monsters_inc_2.0_192_small_v2.pcm", "ac3_fixed",
         _AC3_FIXED),
    _pcm("ac3-fixed-4.0-downmix-mono", "ac3/millers_crossing_4.0.ac3", "ac3/millers_crossing_4.0_mono_v2.pcm",
         "ac3_fixed", _AC3_FIXED, downmix="mono"),
    _pcm("ac3-fixed-5.1-downmix-mono", "ac3/monsters_inc_5.1_448_small.ac3",
         "ac3/monsters_inc_5.1_448_small_mono_v2.pcm", "ac3_fixed", _AC3_FIXED, downmix="mono"),
    _pcm("ac3-fixed-5.1-downmix-stereo", "ac3/monsters_inc_5.1_448_small.ac3",
         "ac3/monsters_inc_5.1_448_small_stereo_v2.pcm", "ac3_fixed", _AC3_FIXED, downmix="stereo"),
    _pcm("eac3-1", "eac3/csi_miami_5.1_256_spx_small.eac3", "eac3/csi_miami_5.1_256_spx_small_v2.pcm", "ac3",
         _AC3_FLOAT),
    _pcm("eac3-2", "eac3/csi_miami_stereo_128_spx_small.eac3", "eac3/csi_miami_stereo_128_spx_small_v2.pcm", "ac3",
         _AC3_FLOAT),
    _pcm("eac3-3", "eac3/matrix2_commentary1_stereo_192_small.eac3",
         "eac3/matrix2_commentary1_stereo_192_small_v2.pcm", "ac3", _AC3_FLOAT),
    _pcm("eac3-4", "eac3/serenity_english_5.1_1536_small.eac3", "eac3/serenity_english_5.1_1536_small_v2.pcm", "ac3",
         _AC3_FLOAT),
    _pcm("eac3-5", "eac3/the_great_wall_7.1.eac3", "eac3/the_great_wall_7.1.pcm", "ac3", _AC3_FLOAT),
    _pcm("dts_es", "dts/dts_es.dts", "dts/dts_es_2.pcm", "dts", _DTS, mak="dca.mak",
         expect="unsupported", reason="DTS-ES carries the XCH extension (6.1); `sme` serves the core only and falls back"),
    _dca("core_51_24_48_768_0"),
    _dca("core_51_24_48_768_1"),
    _dca("x96_51_24_96_1509", "unsupported", _EXT),
    _dca("x96_xch_61_24_96_3840", "unsupported", _EXT),
    _dca("x96_xxch_71_24_96_3840", "unsupported", _EXT),
    _dca("xbr_51_24_48_3840", "unsupported", _EXT),
    _dca("xbr_xch_61_24_48_3840", "unsupported", _EXT),
    _dca("xbr_xxch_71_24_48_3840", "unsupported", _EXT),
    _dca("xch_61_24_48_768", "unsupported", _EXT),
    _dca("xxch_71_24_48_2046", "unsupported", _EXT),
    {
        "name": "ac3-encode", "mak": "ac3.mak", "kind": "encode", "codec": "ac3",
        "sample": "audio-reference/luckynight_2ch_44kHz_s16.wav", "ref": "audio-reference/luckynight_2ch_44kHz_s16.wav",
        "out_format": "s16le", "downmix": None, "bit_rate": 128000,
        # fate-ac3-encode: CMP = stddev, CMP_SHIFT = -1024, CMP_TARGET = 404.53, SIZE_TOLERANCE = 488, FUZZ = 1 (default)
        "cmp": {"mode": "stddev", "unit": "s16", "fuzz": 1, "shift": -1024, "target": 404.53, "size_tolerance": 488},
        "sme_code": _AC3_ENC, "expect": "pass", "reason": None,
    },
    {
        "name": "aac-ln-encode", "mak": "aac.mak", "kind": "encode", "codec": "aac",
        "sample": "audio-reference/luckynight_2ch_44kHz_s16.wav", "ref": "audio-reference/luckynight_2ch_44kHz_s16.wav",
        "out_format": "s16le", "downmix": None, "bit_rate": 512000,
        "cmp": {"mode": "stddev", "unit": "s16", "fuzz": 30, "shift": -4096, "target": 72, "size_tolerance": 3560},
        "sme_code": "crates/sme-audio/src/aac_enc/ (AacEncoder, the twoloop coder)",
        "expect": "unsupported",
        "reason": "the command is `-aac_coder fast -aac_is 0 -aac_pns 0 -aac_ms 0 -aac_tns 0`; `sme` serves only the "
                  "default coder and falls back on any encoder option (docs/SERVED.md), so the case is not run",
    },
    # The reference's durations (128, 576, 1024 ...) come from libavcodec's Vorbis parser, which `ffmpeg -c copy` runs
    # (FATE's `VORBIS_PARSER` dependency); the demuxer alone, and `MatroskaPacketSource`, give 0 for a laced block without a
    # BlockDuration or DefaultDuration, and the frames after the first in a laced block get no time from the demuxer
    # (the parser times them). Compared: every packet's stream, size and checksum (the lace is split right), and dts and
    # pts of each packet `sme` gives a time.
    _framecrc("matroska-xiph-lacing", "mkv/xiph_lacing.mka", "a", ignore=("duration",), untimed=True),
    _framecrc("matroska-prores-zlib", "mkv/prores_zlib.mkv", "v", "unsupported", "zlib"),
    _framecrc("matroska-prores-header-insertion-bz2", "mkv/prores_bz2.mkv", "all", "unsupported", "bzip2"),
    _framecrc("matroska-wavpack-missing-codecprivate", "mkv/wavpack_missing_codecprivate.mka", "all", "unsupported",
              "zlib"),
    _framecrc("matroska-zlib-decompression", "mkv/subtitle_zlib.mks", "s", "unsupported", "zlib"),
    _framecrc("matroska-lzo-decompression", "mkv/lzo.mka", "all", "unsupported", "LZO"),
    _framecrc("matroska-flac-channel-mapping", "mkv/flac_channel_layouts.mka", "all", "unsupported", "header stripping"),
]

PENDING = [
    ("dca-core", "dca.mak", "dts/dts.ts is MPEG-TS; `sme` has no packet or PCM path for TS audio outside HLS"),
    ("dca-*-dmix_2, dca-*-dmix_6", "dca.mak", "the `-downmix` of the DTS decoder is not ported (the port mixes with swresample's levels)"),
    ("dca-xll, dca-*lossless", "dca.mak", "DTS-HD lossless (XLL) is not served; `sme` falls back"),
    ("eac3-encode, ac3-fixed-encode(-2)", "ac3.mak", "E-AC-3 as an encoder target and the fixed-point encoder with `-flags +bitexact` md5 are not served on a command line"),
    ("aac-* (decode: al04_44 ... ct-sbr/ps)", "aac.mak", "no AAC decoder in `sme` (AAC is only copied or encoded)"),
    ("mov-* (framemd5, ffprobe, remux)", "mov.mak",
     "the mov cases decode the video (framemd5), ask ffprobe for fields or remux to MP4; none is a framecrc of `-c copy`, so "
     "they need H.264/HEVC decoding to PCM-like output or ffprobe's JSON, which are other proofs (the probe and remux tests)"),
    ("matroska-* other than the seven above", "matroska.mak",
     "transcode/remux cases (`-c copy` into Matroska, `-show_entries`, `-bsf`, ...): `sme` serves Matroska as an input only; "
     "the muxer side and the other demuxers (mxf, ogg, sup, mpegts inputs) are not served"),
]
