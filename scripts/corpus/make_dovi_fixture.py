#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Patches a Dolby Vision dvcC configuration box into an HEVC MP4 fixture.

Inserts a 32-byte dvcC box into the HEVC sample entry of hevc_aac.mp4, updates parent box
sizes and stco chunk offsets, and writes crates/sme-media/tests/fixtures/dovi/hevc_dovi.mp4
along with its reference ffprobe golden in corpus/golden/fixtures-ffprobe/hevc_dovi.mp4.json.

Usage: python3 -I scripts/corpus/make_dovi_fixture.py
"""
import json
import os
import struct
import subprocess
import sys
from pathlib import Path

PARENTS = [b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"hev1"]


def build_dvcc_payload(
    version_major: int = 1,
    version_minor: int = 0,
    profile: int = 8,
    level: int = 6,
    rpu_present: bool = True,
    el_present: bool = False,
    bl_present: bool = True,
    compatibility_id: int = 1,
    metadata_compression: int = 0,
) -> bytes:
    packed = (
        ((profile & 0x7F) << 9)
        | ((level & 0x3F) << 3)
        | (4 if rpu_present else 0)
        | (2 if el_present else 0)
        | (1 if bl_present else 0)
    )
    optional = ((compatibility_id & 0x0F) << 4) | ((metadata_compression & 3) << 2)
    core = bytes([version_major, version_minor, (packed >> 8) & 0xFF, packed & 0xFF, optional])
    return core + b"\x00" * 19


def patch_dovi_mp4(input_path: Path, output_path: Path, payload: bytes) -> None:
    data = bytearray(input_path.read_bytes())
    box = struct.pack(">I4s", len(payload) + 8, b"dvcC") + payload
    grow = len(box)

    hvcc_pos = data.find(b"hvcC") - 4
    if hvcc_pos < 0:
        sys.exit(f"hvcC box not found in {input_path}")
    hvcc_size = struct.unpack(">I", data[hvcc_pos : hvcc_pos + 4])[0]
    insert_pos = hvcc_pos + hvcc_size
    data[insert_pos:insert_pos] = box

    for name in PARENTS:
        at = 0
        while (at := data.find(name, at)) >= 4:
            start = at - 4
            size = struct.unpack(">I", data[start:at])[0]
            if start <= hvcc_pos < start + size:
                data[start:at] = struct.pack(">I", size + grow)
            at += 4

    mdat = data.find(b"mdat") - 4
    at = 0
    while (at := data.find(b"stco", at)) >= 4:
        count = struct.unpack(">I", data[at + 8 : at + 12])[0]
        for i in range(count):
            entry = at + 12 + 4 * i
            offset = struct.unpack(">I", data[entry : entry + 4])[0]
            if offset >= mdat - grow:
                data[entry : entry + 4] = struct.pack(">I", offset + grow)
        at += 4

    output_path.parent.mkdir(parents=True, exist_ok=True)
    output_path.write_bytes(data)


def find_ffprobe(repo_root: Path) -> Path:
    candidates = [
        repo_root / "tools/reference/jellyfin-ffmpeg-8.1.3-2/ffprobe",
        repo_root.parent / "StratosMediaEngine/tools/reference/jellyfin-ffmpeg-8.1.3-2/ffprobe",
    ]
    for c in candidates:
        if c.is_file() and os.access(c, os.X_OK):
            return c
    sys_probe = Path("/usr/bin/ffprobe")
    if sys_probe.is_file() and os.access(sys_probe, os.X_OK):
        return sys_probe
    sys.exit("no ffprobe binary found")


def main() -> None:
    repo_root = Path(__file__).resolve().parent.parent.parent
    input_path = repo_root / "crates/sme-media/tests/fixtures/mp4/hevc_aac.mp4"
    output_path = repo_root / "crates/sme-media/tests/fixtures/dovi/hevc_dovi.mp4"
    golden_path = repo_root / "corpus/golden/fixtures-ffprobe/hevc_dovi.mp4.json"

    payload = build_dvcc_payload(
        version_major=1,
        version_minor=0,
        profile=8,
        level=6,
        rpu_present=True,
        el_present=False,
        bl_present=True,
        compatibility_id=1,
        metadata_compression=0,
    )
    patch_dovi_mp4(input_path, output_path, payload)
    print(f"Written: {output_path} ({len(output_path.read_bytes())} bytes)")

    ffprobe = find_ffprobe(repo_root)
    # Generate golden probe JSON
    cmd = [
        str(ffprobe),
        "-v",
        "quiet",
        "-threads",
        "1",
        "-print_format",
        "json",
        "-show_format",
        "-show_streams",
        "-show_chapters",
        output_path.name,
    ]
    res = subprocess.run(cmd, cwd=output_path.parent, capture_output=True, text=True, check=True)
    parsed = json.loads(res.stdout)
    golden_path.parent.mkdir(parents=True, exist_ok=True)
    golden_path.write_text(json.dumps(parsed, indent=4) + "\n", encoding="utf-8")
    print(f"Written golden: {golden_path}")


if __name__ == "__main__":
    main()
