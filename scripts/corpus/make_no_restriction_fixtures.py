#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""H.264 Matroska fixtures whose SPS states no reorder depth, and their HLS goldens.

Real encodes often have no `bitstream_restriction` in the SPS' VUI; FFmpeg's decoder then guesses the depth while the
stream is probed. x264 always writes one, so the script encodes with x264 and clears `bitstream_restriction_flag` in
the `avcC` SPS in place: the restriction's bits stay behind the cleared flag, where every decoder stops reading, so
the file keeps its length and layout.

  h264_norestr_d1.mkv    -bf 2, no pyramid: the reference guesses depth 1 (the SPS stated 2)
  h264_norestr_d2.mkv    -bf 3, normal pyramid, fixed B-frames: depth 2
  h264_norestr_late.mkv  -bf 3, normal pyramid, adaptive B-frames: depth 1 in the first pictures, 2 later (falls back)

Goldens: Stratos's and Jellyfin's direct-stream lines with `-hls_time 1` through the reference into
`corpus/golden/fixtures-hls/norestr-<fixture>-{stratos,jellyfin}` (for the served two only).

  make_no_restriction_fixtures.py --encoder FFMPEG [--reference FFMPEG] [--out DIR] [--goldens DIR]
  make_no_restriction_fixtures.py --strip FILE

`--encoder` needs libx264 (the fixtures were made with Ubuntu's FFmpeg 6.1.1 and x264 0.164); a different x264 makes
different bytes, so fixtures and goldens are made together. Standard library only. Exit code: 0 ok, 1 the input is
not what the script expects, 2 bad usage.
"""
import argparse
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_OUT = REPO / "crates" / "sme-media" / "tests" / "fixtures"
DEFAULT_GOLDENS = REPO / "corpus" / "golden" / "fixtures-hls"

# (fixture, x264 settings, served)
FIXTURES = [
    ("h264_norestr_d1", ["-bf", "2", "-x264-params", "b-pyramid=none:b-adapt=0"], True),
    ("h264_norestr_d2", ["-bf", "3", "-x264-params", "b-pyramid=normal:b-adapt=0"], True),
    ("h264_norestr_late", ["-bf", "3", "-x264-params", "b-pyramid=normal:b-adapt=2"], False),
]

# The profiles that state chroma format and bit depth (`h264_ps.c`).
HIGH_PROFILES = (100, 110, 122, 244, 44, 83, 86, 118, 128, 138, 144)


class Malformed(Exception):
    """The input is not an SPS or file this script handles."""


class Bits:
    """MSB-first reader over an RBSP; reading past the end is Malformed."""

    def __init__(self, data):
        self.data, self.at = data, 0

    def u(self, count):
        value = 0
        for _ in range(count):
            if self.at // 8 >= len(self.data):
                raise Malformed("SPS cut short")
            value = (value << 1) | ((self.data[self.at // 8] >> (7 - self.at % 8)) & 1)
            self.at += 1
        return value

    def ue(self):
        zeros = 0
        while self.u(1) == 0:
            zeros += 1
            if zeros > 31:
                raise Malformed("Exp-Golomb code too long")
        return (1 << zeros) - 1 + self.u(zeros)

    def se(self):
        code = self.ue()
        return (code + 1) // 2 if code & 1 else -(code // 2)


def unescape(payload):
    """The RBSP of a NAL payload and, per RBSP byte, its index in the payload."""
    out, where, zeros = bytearray(), [], 0
    for index, byte in enumerate(payload):
        if zeros >= 2 and byte == 3:
            zeros = 0
            continue
        zeros = zeros + 1 if byte == 0 else 0
        out.append(byte)
        where.append(index)
    return bytes(out), where


def restriction_flag_bit(rbsp):
    """The bit position of `bitstream_restriction_flag` in an SPS RBSP (without the NAL header)."""
    bits = Bits(rbsp)
    profile = bits.u(8)
    bits.u(16)
    bits.ue()
    if profile in HIGH_PROFILES:
        if bits.ue() == 3:
            bits.u(1)
        bits.ue()
        bits.ue()
        bits.u(1)
        if bits.u(1):
            raise Malformed("scaling matrices are not handled")
    bits.ue()
    poc_type = bits.ue()
    if poc_type == 0:
        bits.ue()
    elif poc_type == 1:
        bits.u(1)
        bits.se()
        bits.se()
        for _ in range(bits.ue()):
            bits.se()
    bits.ue()
    bits.u(1)
    bits.ue()
    bits.ue()
    if bits.u(1) == 0:
        bits.u(1)
    bits.u(1)
    if bits.u(1):
        for _ in range(4):
            bits.ue()
    if bits.u(1) == 0:
        raise Malformed("no VUI")
    if bits.u(1) and bits.u(8) == 255:
        bits.u(32)
    if bits.u(1):
        bits.u(1)
    if bits.u(1):
        bits.u(4)
        if bits.u(1):
            bits.u(24)
    if bits.u(1):
        bits.ue()
        bits.ue()
    if bits.u(1):
        bits.u(65)
    if bits.u(1) or bits.u(1):
        raise Malformed("HRD parameters are not handled")
    bits.u(1)  # pic_struct_present_flag
    return bits.at


def strip(data):
    """`data` (a whole file) with `bitstream_restriction_flag` of its one `avcC` SPS cleared."""
    data = bytearray(data)
    at = data.find(b"\xff\xe1")
    while at >= 4 and not (at + 5 <= len(data) and data[at + 4] & 0x1F == 7 and data[at - 4] == 1):
        at = data.find(b"\xff\xe1", at + 1)
    if at < 4:
        raise Malformed("no avcC with one SPS")
    length = int.from_bytes(data[at + 2:at + 4], "big")
    start = at + 5
    rbsp, where = unescape(bytes(data[start:at + 4 + length]))
    bit = restriction_flag_bit(rbsp)
    if bit // 8 >= len(where):
        raise Malformed("SPS ends before its bitstream restriction")
    byte, shift = start + where[bit // 8], 7 - bit % 8
    if not data[byte] >> shift & 1:
        raise Malformed("the SPS has no bitstream restriction to clear")
    data[byte] &= ~(1 << shift) & 0xFF
    return bytes(data)


def encode(encoder, name, settings, out):
    path = out / f"{name}.mkv"
    with tempfile.TemporaryDirectory() as tmp:
        raw = Path(tmp) / "raw.mkv"
        subprocess.run([encoder, "-hide_banner", "-loglevel", "error", "-y", "-f", "lavfi", "-i",
                        "testsrc2=size=320x180:rate=24", "-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000",
                        "-t", "3", "-c:v", "libx264", "-preset", "veryfast", "-crf", "40", "-g", "24", *settings, "-c:a", "aac",
                        "-b:a", "48k", "-fflags", "+bitexact", "-map_metadata", "-1", str(raw)], check=True)
        path.write_bytes(strip(raw.read_bytes()))
    return path


def goldens(reference, fixture, goldens_dir):
    """Stratos's and Jellyfin's lines (as `crates/sme-media/tests/remux_mkv.rs` runs them) through the reference."""
    name = fixture.stem
    lines = {
        "stratos": ["-hide_banner", "-nostdin", "-v", "error", "-y", "-i", str(fixture), "-map", "0:v:0", "-map",
                    "0:a:0", "-c:v", "copy", "-c:a", "copy", "-map_metadata", "-1", "-map_chapters", "-1", "-copyts",
                    "-output_ts_offset", "0", "-max_muxing_queue_size", "2048", "-f", "hls", "-hls_time", "1",
                    "-hls_playlist_type", "event", "-hls_list_size", "0", "-hls_segment_type", "fmp4",
                    "-hls_fmp4_init_filename", "init.mp4", "-hls_segment_filename", "%d.m4s", "-start_number", "0",
                    "main.m3u8"],
        "jellyfin": ["-nostdin", "-y", "-v", "error", "-i", str(fixture), "-map_metadata", "-1", "-map_chapters",
                     "-1", "-threads", "1", "-map", "0:v:0", "-map", "0:a:0", "-codec:v:0", "copy", "-codec:a:0",
                     "copy", "-copyts", "-avoid_negative_ts", "disabled", "-max_muxing_queue_size", "2048", "-f",
                     "hls", "-max_delay", "5000000", "-hls_time", "1", "-hls_segment_type", "fmp4",
                     "-hls_fmp4_init_filename", "init.mp4", "-hls_segment_filename", "seg%d.mp4",
                     "-hls_segment_options", "movflags=+frag_discont+skip_sidx", "-start_number", "0",
                     "-hls_playlist_type", "vod", "-hls_list_size", "0", "index.m3u8"],
    }
    for shape, args in lines.items():
        folder = goldens_dir / f"norestr-{name}-{shape}"
        folder.mkdir(parents=True, exist_ok=True)
        for old in folder.iterdir():
            old.unlink()
        subprocess.run([reference, *args], check=True, cwd=folder)


def main(argv):
    parser = argparse.ArgumentParser(description=__doc__.splitlines()[0])
    parser.add_argument("--encoder", help="an FFmpeg with libx264")
    parser.add_argument("--reference", help="the reference FFmpeg (goldens are skipped without it)")
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--goldens", type=Path, default=DEFAULT_GOLDENS)
    parser.add_argument("--strip", type=Path, help="clear the flag in this file in place and stop")
    args = parser.parse_args(argv)
    try:
        if args.strip:
            args.strip.write_bytes(strip(args.strip.read_bytes()))
            return 0
        if not args.encoder:
            parser.error("--encoder or --strip is needed")
        for name, settings, served in FIXTURES:
            path = encode(args.encoder, name, settings, args.out)
            print(f"{path}: {path.stat().st_size} bytes")
            if served and args.reference:
                goldens(args.reference, path, args.goldens)
    except Malformed as err:
        print(f"error: {err}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv[1:]))
