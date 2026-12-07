#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""EBML element dump: walks the elements of a Matroska or WebM file and prints one line per element.

  ebmldump.py FILE [FILE ...]          print path, id, name, offset, size and header length of every element
  options: --names PATH                element names JSON (default corpus/golden/specs/ebml-elements.json)
           --max-depth N               stop descending below depth N (default 16, PROBE-01-limits.md)
           --max-elements N            stop after N elements (default 1000000)

Output line: `<path> id=<HEX> name=<Name or ?> offset=<n> size=<n or unknown> header=<n>`. The id keeps its length marker
(the VINT form as written, so `1A45DFA3` is the EBML header). A size whose data bits are all ones is `unknown`: the element
then runs to the end of its parent, which is how a live Segment or Cluster is read here. An id longer than 4 bytes, a size
longer than 8 bytes, or an element that runs past its parent is `malformed` with its offset and a short reason, and the walk
of that level stops. Nothing is read beyond the file.

Standard library only. Exit code: 0 ok, 1 a malformed element was reported, 2 bad usage.
"""
import argparse
import json
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_NAMES = REPO / "corpus" / "golden" / "specs" / "ebml-elements.json"
MASTERS_FALLBACK = {"1A45DFA3", "18538067", "114D9B74", "1549A966", "1654AE6B", "AE", "E0", "E1", "41E4",
                    "1C53BB6B", "BB", "1043A770", "1254C367", "1F43B675", "A0"}
DEFAULT_MAX_DEPTH = 16
DEFAULT_MAX_ELEMENTS = 1_000_000
MAX_ID_BYTES = 4
MAX_SIZE_BYTES = 8


class Malformed(Exception):
    pass


def load_names(path: Path):
    """Return (names by hex id, set of master ids). Falls back to the masters list when the names file is absent."""
    if not path.is_file():
        return {}, set(MASTERS_FALLBACK)
    doc = json.loads(path.read_text(encoding="utf-8"))
    names, masters = {}, set()
    for e in doc.get("elements", []):
        names[e["id_hex"].upper()] = e["name"]
        if e.get("type") == "master":
            masters.add(e["id_hex"].upper())
    return names, masters


def read_vint(data: bytes, pos: int, end: int, max_len: int, what: str):
    """Return (length, raw bytes, value without marker) for the VINT at pos."""
    if pos >= end:
        raise Malformed(f"offset {pos}: no byte left for the {what}")
    first = data[pos]
    length = 1
    mask = 0x80
    while length <= 8 and not first & mask:
        length += 1
        mask >>= 1
    if length > 8:
        raise Malformed(f"offset {pos}: {what} starts with a zero byte")
    if length > max_len:
        raise Malformed(f"offset {pos}: {what} is {length} bytes, the limit is {max_len}")
    if pos + length > end:
        raise Malformed(f"offset {pos}: {what} cut short")
    raw = data[pos:pos + length]
    value = int.from_bytes(raw, "big") & ((1 << (7 * length)) - 1)
    return length, raw, value


def walk(data, start, end, prefix, depth, max_depth, budget, names, masters, out):
    bad = 0
    pos = start
    while pos < end:
        budget[0] -= 1
        if budget[0] < 0:
            raise Malformed("element limit reached (--max-elements)")
        try:
            id_len, id_raw, _ = read_vint(data, pos, end, MAX_ID_BYTES, "element id")
            size_pos = pos + id_len
            size_len, _, value = read_vint(data, size_pos, end, MAX_SIZE_BYTES, "element size")
            unknown = value == (1 << (7 * size_len)) - 1
            header = id_len + size_len
            body_start = pos + header
            if unknown:
                size = end - body_start
            else:
                size = value
                if body_start + size > end:
                    raise Malformed(f"offset {pos}: element size {size} runs past its parent (end {end})")
        except Malformed as exc:
            out.append(f"malformed {exc}")
            return bad + 1
        hex_id = id_raw.hex().upper()
        name = names.get(hex_id, "?")
        label = name if name != "?" else hex_id
        path = f"{prefix}/{label}" if prefix else label
        size_text = "unknown" if unknown else str(size)
        out.append(f"{path} id={hex_id} name={name} offset={pos} size={size_text} header={header}")
        if hex_id in masters:
            if depth + 1 >= max_depth:
                out.append(f"{path} depth-limit offset={pos}")
            else:
                bad += walk(data, body_start, body_start + size, path, depth + 1, max_depth, budget, names,
                            masters, out)
        pos = body_start + size
    return bad


def dump(data: bytes, names: dict, masters: set, max_depth: int = DEFAULT_MAX_DEPTH,
         max_elements: int = DEFAULT_MAX_ELEMENTS):
    out = []
    try:
        bad = walk(data, 0, len(data), "", 0, max_depth, [max_elements], names, masters, out)
    except Malformed as exc:
        out.append(f"malformed {exc}")
        bad = 1
    return out, bad


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="Dump the EBML elements of Matroska and WebM files.")
    parser.add_argument("files", nargs="+")
    parser.add_argument("--names", type=Path, default=DEFAULT_NAMES)
    parser.add_argument("--max-depth", type=int, default=DEFAULT_MAX_DEPTH)
    parser.add_argument("--max-elements", type=int, default=DEFAULT_MAX_ELEMENTS)
    args = parser.parse_args(argv)
    if args.max_depth < 1 or args.max_elements < 1:
        print("error: --max-depth and --max-elements must be at least 1", file=sys.stderr)
        return 2
    names, masters = load_names(args.names)
    status = 0
    for name in args.files:
        path = Path(name)
        if not path.is_file():
            print(f"error: not a file: {name}", file=sys.stderr)
            return 2
        lines, bad = dump(path.read_bytes(), names, masters, args.max_depth, args.max_elements)
        print(f"# {path.name}")
        print("\n".join(lines))
        if bad:
            status = 1
    return status


if __name__ == "__main__":
    sys.exit(main())
