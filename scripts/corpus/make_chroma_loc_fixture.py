#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Writes h264_aac_chromaloc6.mp4: h264_aac.mp4 with its SPS given a VUI chroma location of 6 for both
fields, a value FFmpeg has no location for (it reports "unspecified", which ffprobe leaves out). No encoder writes such
a value, so the SPS is re-encoded by hand: the chroma_loc_info_present_flag (bit 74 of the RBSP, the fixture's own SPS
has it at 0) is set and two ue(6) codes follow it; the stop bit is re-aligned, the emulation prevention bytes are put
back, and the sizes of avcC and its parent boxes and both stco tables (moov comes before mdat) grow with it.

Usage: python3 -I make_chroma_loc_fixture.py <fixtures dir>
"""
import struct
import sys
from pathlib import Path

FLAG_BIT = 74
PARENTS = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"avc1", b"avcC"]


def unescape(data):
    out, zeros = bytearray(), 0
    for byte in data:
        if zeros >= 2 and byte == 3:
            zeros = 0
            continue
        zeros = zeros + 1 if byte == 0 else 0
        out.append(byte)
    return bytes(out)


def escape(data):
    out, zeros = bytearray(), 0
    for byte in data:
        if zeros >= 2 and byte <= 3:
            out.append(3)
            zeros = 0
        out.append(byte)
        zeros = zeros + 1 if byte == 0 else 0
    return bytes(out)


def main():
    folder = Path(sys.argv[1])
    data = bytearray((folder / "h264_aac.mp4").read_bytes())
    avcc = data.find(b"avcC") - 4
    length_at = avcc + 8 + 6
    old_length = struct.unpack(">H", data[length_at:length_at + 2])[0]
    nal = bytes(data[length_at + 2:length_at + 2 + old_length])
    bits = "".join(f"{b:08b}" for b in unescape(nal[1:]))
    if bits[FLAG_BIT] != "0":
        sys.exit("the fixture's SPS already has a chroma location")
    bits = bits[:FLAG_BIT] + "1" + "00111" + "00111" + bits[FLAG_BIT + 1:]
    bits = bits.rstrip("0")  # ends with the stop bit
    bits += "0" * (-len(bits) % 8)
    rbsp = bytes(int(bits[i:i + 8], 2) for i in range(0, len(bits), 8))
    new = nal[:1] + escape(rbsp)
    grow = len(new) - old_length
    data[length_at:length_at + 2 + old_length] = struct.pack(">H", len(new)) + new
    # Every box that contains avcC grows; they all start before it.
    for name in PARENTS:
        at = 0
        while (at := data.find(name, at)) >= 4:
            start = at - 4
            size = struct.unpack(">I", data[start:at])[0]
            if start <= avcc < start + size:
                data[start:at] = struct.pack(">I", size + grow)
            at += 4
    mdat = data.find(b"mdat") - 4
    at = 0
    while (at := data.find(b"stco", at)) >= 4:
        count = struct.unpack(">I", data[at + 8:at + 12])[0]
        for i in range(count):
            entry = at + 12 + 4 * i
            offset = struct.unpack(">I", data[entry:entry + 4])[0]
            if offset >= mdat - grow:
                data[entry:entry + 4] = struct.pack(">I", offset + grow)
        at += 4
    (folder / "h264_aac_chromaloc6.mp4").write_bytes(data)
    print(f"h264_aac_chromaloc6.mp4: {len(data)} bytes, SPS {old_length} -> {len(new)} bytes")


if __name__ == "__main__":
    main()
