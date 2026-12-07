#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""ISO-BMFF box dump: walks the boxes of an MP4, MOV or fragmented MP4 file and prints one line per box.

  boxdump.py FILE [FILE ...]          print path, offset, size and type of every box
  boxdump.py --max-depth N FILE       stop descending below depth N (default 16, the limit in PROBE-01-limits.md)
  options: --max-boxes N              stop after N boxes (default 1000000; a malformed file never runs unbounded)

Output line: `<path> offset=<n> size=<n> header=<n>`, where path is the fourcc chain joined with `/`. A box whose size
is 0 runs to the end of its parent (or of the file at the top level); a size of 1 means a 64-bit size follows the type.
A box that is smaller than its header, or that runs past its parent, is reported as `malformed` with its offset and a
short reason, and the walk of that level stops. Nothing is read beyond the file.

Standard library only. Exit code: 0 ok, 1 a malformed box was reported, 2 bad usage.
"""
import argparse
import struct
import sys
from pathlib import Path

CONTAINERS = {"moov", "trak", "mdia", "minf", "stbl", "edts", "dinf", "udta", "mvex", "moof", "traf", "mfra",
              "sinf", "schi", "ilst", "meta"}
META_FULL_BOX_HEADER = 4          # `meta` is a full box: version and flags precede its children
DEFAULT_MAX_DEPTH = 16
DEFAULT_MAX_BOXES = 1_000_000


class Malformed(Exception):
    pass


def read_header(data: bytes, pos: int, end: int):
    """Return (size, fourcc, header_len) of the box at pos, or raise Malformed."""
    if end - pos < 8:
        raise Malformed(f"offset {pos}: fewer than 8 bytes left for a box header")
    size, fourcc = struct.unpack_from(">I4s", data, pos)
    fourcc = fourcc.decode("latin-1")
    header = 8
    if size == 1:
        if end - pos < 16:
            raise Malformed(f"offset {pos}: 64-bit size cut short")
        (size,) = struct.unpack_from(">Q", data, pos + 8)
        header = 16
    elif size == 0:
        size = end - pos
    if size < header:
        raise Malformed(f"offset {pos}: size {size} smaller than the header of {fourcc}")
    if pos + size > end:
        raise Malformed(f"offset {pos}: {fourcc} size {size} runs past its parent (end {end})")
    return size, fourcc, header


def walk(data: bytes, start: int, end: int, prefix: str, depth: int, max_depth: int, budget: list, out: list):
    """Append one line per box in [start, end). Returns the number of malformed boxes found."""
    bad = 0
    pos = start
    while pos < end:
        budget[0] -= 1
        if budget[0] < 0:
            raise Malformed("box limit reached (--max-boxes)")
        try:
            size, fourcc, header = read_header(data, pos, end)
        except Malformed as exc:
            out.append(f"malformed {exc}")
            return bad + 1
        path = f"{prefix}/{fourcc}" if prefix else fourcc
        out.append(f"{path} offset={pos} size={size} header={header}")
        if fourcc in CONTAINERS and depth + 1 < max_depth:
            child_start = pos + header + (META_FULL_BOX_HEADER if fourcc == "meta" else 0)
            if child_start <= pos + size:
                bad += walk(data, child_start, pos + size, path, depth + 1, max_depth, budget, out)
        elif fourcc in CONTAINERS:
            out.append(f"{path} depth-limit offset={pos}")
        pos += size
    return bad


def dump(data: bytes, max_depth: int = DEFAULT_MAX_DEPTH, max_boxes: int = DEFAULT_MAX_BOXES):
    """Return (lines, malformed_count) for the whole file bytes."""
    out = []
    try:
        bad = walk(data, 0, len(data), "", 0, max_depth, [max_boxes], out)
    except Malformed as exc:
        out.append(f"malformed {exc}")
        bad = 1
    return out, bad


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="Dump the ISO-BMFF boxes of MP4 files.")
    parser.add_argument("files", nargs="+")
    parser.add_argument("--max-depth", type=int, default=DEFAULT_MAX_DEPTH)
    parser.add_argument("--max-boxes", type=int, default=DEFAULT_MAX_BOXES)
    args = parser.parse_args(argv)
    if args.max_depth < 1 or args.max_boxes < 1:
        print("error: --max-depth and --max-boxes must be at least 1", file=sys.stderr)
        return 2
    status = 0
    for name in args.files:
        path = Path(name)
        if not path.is_file():
            print(f"error: not a file: {name}", file=sys.stderr)
            return 2
        lines, bad = dump(path.read_bytes(), args.max_depth, args.max_boxes)
        print(f"# {path.name}")
        print("\n".join(lines))
        if bad:
            status = 1
    return status


if __name__ == "__main__":
    sys.exit(main())
