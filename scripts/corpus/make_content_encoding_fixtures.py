#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Matroska ContentEncodings fixtures.

Writes two small Matroska files from `crates/sme-media/tests/fixtures/h264_ac3.mkv`:

  h264_ac3_strip.mkv  the AC-3 track with header stripping (ContentCompAlgo 3): the longest common prefix of its frames
                      is removed from every frame and kept in ContentCompSettings
  h264_zlib.mkv       the H.264 track with zlib compression (ContentCompAlgo 0) of every frame

Only the two tracks named above change. Every element is written with an 8-byte size, so the sizes of the
`SeekHead` and `Cues` positions (written as fixed 8-byte integers) do not depend on where things land: the layout is
computed in two passes and checked to be stable. `--verify` (always on) decodes both outputs back to frames and
compares them with the source's frames.

  make_content_encoding_fixtures.py [--src FILE] [--out DIR]

Standard library only. Exit code: 0 ok, 1 the input is not what the script expects or the check failed, 2 bad usage.
"""
import argparse
import sys
import zlib
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_SRC = REPO / "crates" / "sme-media" / "tests" / "fixtures" / "h264_ac3.mkv"
DEFAULT_OUT = REPO / "crates" / "sme-media" / "tests" / "fixtures"

# Element ids (hex as written in the EBML specs).
SEGMENT = bytes.fromhex("18538067")
SEEK_HEAD = bytes.fromhex("114D9B74")
SEEK = bytes.fromhex("4DBB")
SEEK_ID = bytes.fromhex("53AB")
SEEK_POSITION = bytes.fromhex("53AC")
TRACKS = bytes.fromhex("1654AE6B")
TRACK_ENTRY = bytes.fromhex("AE")
TRACK_NUMBER = bytes.fromhex("D7")
CODEC_ID = bytes.fromhex("86")
CONTENT_ENCODINGS = bytes.fromhex("6D80")
CONTENT_ENCODING = bytes.fromhex("6240")
CONTENT_ENCODING_ORDER = bytes.fromhex("5031")
CONTENT_ENCODING_SCOPE = bytes.fromhex("5032")
CONTENT_ENCODING_TYPE = bytes.fromhex("5033")
CONTENT_COMPRESSION = bytes.fromhex("5034")
CONTENT_COMP_ALGO = bytes.fromhex("4254")
CONTENT_COMP_SETTINGS = bytes.fromhex("4255")
CLUSTER = bytes.fromhex("1F43B675")
SIMPLE_BLOCK = bytes.fromhex("A3")
BLOCK_GROUP = bytes.fromhex("A0")
BLOCK = bytes.fromhex("A1")
CUES = bytes.fromhex("1C53BB6B")
CUE_POINT = bytes.fromhex("BB")
CUE_TRACK_POSITIONS = bytes.fromhex("B7")
CUE_TRACK = bytes.fromhex("F7")
CUE_CLUSTER_POSITION = bytes.fromhex("F1")
CUE_RELATIVE_POSITION = bytes.fromhex("F0")

# Masters: parsed into children. Everything else is a leaf whose payload is copied.
MASTERS = {SEGMENT, SEEK_HEAD, SEEK, TRACKS, TRACK_ENTRY, CLUSTER, BLOCK_GROUP, CUES, CUE_POINT, CUE_TRACK_POSITIONS,
           CONTENT_ENCODINGS, CONTENT_ENCODING, CONTENT_COMPRESSION}

# Header sizes of the elements whose positions are written: id length + 8-byte size.
SEG_HDR = len(SEGMENT) + 8
CLUSTER_HDR = len(CLUSTER) + 8

# Methods per codec: which tracks are changed in each output.
PLANS = [
    ("h264_ac3_strip.mkv", "A_AC3", "strip"),
    ("h264_zlib.mkv", "V_MPEG4/ISO/AVC", "zlib"),
]


class Malformed(Exception):
    """The input is not a file this script can rewrite."""


class Node:
    """One element. `payload` is bytes or, for a position, a function of the previous pass's positions."""

    def __init__(self, id_, payload=None, children=None, orig=None, pstart=None):
        self.id = id_
        self.payload = payload
        self.children = children
        self.orig = orig      # start of the element in the source file (None for new elements)
        self.pstart = pstart  # start of the payload in the source file


def vint_len(first: int) -> int:
    """Length of an EBML variable-length integer from its first byte."""
    if first == 0:
        raise Malformed("EBML vint longer than 8 bytes")
    return 9 - first.bit_length()


def parse(data: bytes, start: int, end: int) -> list:
    """Parse the elements between start and end; masters in MASTERS get children."""
    nodes = []
    pos = start
    while pos < end:
        orig = pos
        id_len = vint_len(data[pos])
        if id_len > 4 or pos + id_len > end:
            raise Malformed(f"bad element id at {pos}")
        id_ = data[pos:pos + id_len]
        pos += id_len
        size_len = vint_len(data[pos])
        raw = int.from_bytes(data[pos:pos + size_len], "big")
        size = raw & ((1 << (7 * size_len)) - 1)
        if size == (1 << (7 * size_len)) - 1:
            raise Malformed(f"unknown size at {orig}")
        pos += size_len
        if pos + size > end:
            raise Malformed(f"element at {orig} runs past its parent")
        if id_ in MASTERS:
            node = Node(id_, children=parse(data, pos, pos + size), orig=orig, pstart=pos)
        else:
            node = Node(id_, payload=data[pos:pos + size], orig=orig, pstart=pos)
        nodes.append(node)
        pos += size
    return nodes


def size8(n: int) -> bytes:
    """A size written as an 8-byte vint, whatever its value."""
    return b"\x01" + n.to_bytes(7, "big")


def emit(node: Node, start: int, prev: dict, new: dict) -> bytes:
    """Serialise a node at file offset `start`; records every node's new start in `new`."""
    if node.orig is not None:
        new[node.orig] = start
    if node.children is None:
        payload = node.payload(prev) if callable(node.payload) else node.payload
    else:
        parts = []
        cursor = start + len(node.id) + 8
        for child in node.children:
            part = emit(child, cursor, prev, new)
            parts.append(part)
            cursor += len(part)
        payload = b"".join(parts)
    return node.id + size8(len(payload)) + payload


def write(top: list, prev: dict):
    """Serialise the top-level nodes; returns the bytes and the new start of every source element."""
    new = {}
    out = bytearray()
    for node in top:
        out += emit(node, len(out), prev, new)
    return bytes(out), new


def layout(top: list) -> bytes:
    """Two passes: the first gives the positions, the second writes them; the positions must not move."""
    out1, map1 = write(top, {})
    out2, map2 = write(top, map1)
    if map1 != map2 or len(out1) != len(out2):
        raise Malformed("layout is not stable")
    return out2


def child(nodes: list, id_: bytes) -> Node:
    """The one child with this id."""
    found = [n for n in nodes if n.id == id_]
    if len(found) != 1:
        raise Malformed(f"expected one element {id_.hex().upper()}, found {len(found)}")
    return found[0]


def child_opt(nodes: list, id_: bytes):
    """The child with this id, or None."""
    found = [n for n in nodes if n.id == id_]
    if len(found) > 1:
        raise Malformed(f"more than one element {id_.hex().upper()}")
    return found[0] if found else None


def uint_of(node: Node) -> int:
    return int.from_bytes(node.payload, "big")


def segment(top: list) -> Node:
    return child(top, SEGMENT)


def track_entry_for(top: list, codec: str) -> Node:
    entries = [e for e in child(segment(top).children, TRACKS).children
               if e.id == TRACK_ENTRY and child(e.children, CODEC_ID).payload == codec.encode("ascii")]
    if len(entries) != 1:
        raise Malformed(f"expected one {codec} track, found {len(entries)}")
    return entries[0]


def track_number(entry: Node) -> int:
    return uint_of(child(entry.children, TRACK_NUMBER))


def clusters(top: list) -> list:
    return [n for n in segment(top).children if n.id == CLUSTER]


def simple_blocks(top: list) -> list:
    """Every frame-carrying block: SimpleBlocks and the Block inside a BlockGroup (same payload layout)."""
    blocks = []
    for cluster in clusters(top):
        for n in cluster.children:
            if n.id == SIMPLE_BLOCK:
                blocks.append(n)
            elif n.id == BLOCK_GROUP:
                blocks.extend(b for b in n.children if b.id == BLOCK)
    return blocks


def split_block(payload: bytes):
    """Track number, the 4-byte header (track, timecode, flags) and the frame data of a SimpleBlock."""
    if len(payload) < 4 or not payload[0] & 0x80:
        raise Malformed("SimpleBlock header is malformed or the track number is not one byte")
    if payload[3] & 0x06:
        raise Malformed("laced blocks are not supported")
    return payload[0] & 0x7F, payload[:4], payload[4:]


def frames(top: list, track: int) -> list:
    """(block, header, frame data) for every SimpleBlock of one track."""
    found = []
    for block in simple_blocks(top):
        number, head, data = split_block(block.payload)
        if number == track:
            found.append((block, head, data))
    return found


def common_prefix(items: list) -> bytes:
    """The longest byte prefix that every item starts with."""
    first = items[0]
    n = len(first)
    for item in items[1:]:
        n = min(n, len(item))
        i = 0
        while i < n and item[i] == first[i]:
            i += 1
        n = i
    return first[:n]


def content_encodings(algo: int, settings) -> Node:
    comp = [Node(CONTENT_COMP_ALGO, payload=bytes([algo]))]
    if settings is not None:
        comp.append(Node(CONTENT_COMP_SETTINGS, payload=settings))
    encoding = Node(CONTENT_ENCODING, children=[
        Node(CONTENT_ENCODING_ORDER, payload=b"\x00"),
        Node(CONTENT_ENCODING_SCOPE, payload=b"\x01"),
        Node(CONTENT_ENCODING_TYPE, payload=b"\x00"),
        Node(CONTENT_COMPRESSION, children=comp),
    ])
    return Node(CONTENT_ENCODINGS, children=[encoding])


def place(prev: dict, target: int, base: int, hdr: int) -> bytes:
    """A position relative to the segment data (or to the cluster payload is handled by the caller)."""
    if not prev:
        return bytes(8)
    return (prev[target] - prev[base] - hdr).to_bytes(8, "big")


def rewrite_positions(top: list) -> None:
    """Point every SeekHead and Cues position at the element it names, in the layout `layout` will write."""
    seg = segment(top)
    cluster_by_start = {c.orig: c for c in clusters(top)}
    block_starts = {b.orig for b in simple_blocks(top)}
    for seek_head in [n for n in seg.children if n.id == SEEK_HEAD]:
        for seek in [n for n in seek_head.children if n.id == SEEK]:
            node = child(seek.children, SEEK_POSITION)
            target = seg.pstart + uint_of(node)
            node.payload = (lambda t, s: lambda prev: _seek_value(prev, t, s.orig))(target, seg)
    for cues in [n for n in seg.children if n.id == CUES]:
        for point in [n for n in cues.children if n.id == CUE_POINT]:
            for positions in [n for n in point.children if n.id == CUE_TRACK_POSITIONS]:
                cluster_node = child(positions.children, CUE_CLUSTER_POSITION)
                cluster_src = seg.pstart + uint_of(cluster_node)
                if cluster_src not in cluster_by_start:
                    raise Malformed("a cue points to no cluster")
                cluster_node.payload = (lambda t, s: lambda prev: _cluster_value(prev, t, s.orig))(cluster_src, seg)
                rel_node = child_opt(positions.children, CUE_RELATIVE_POSITION)
                if rel_node is not None:
                    block_src = cluster_by_start[cluster_src].pstart + uint_of(rel_node)
                    if block_src not in block_starts:
                        raise Malformed("a cue relative position points to no block")
                    rel_node.payload = (lambda b, c: lambda prev: _relative_value(prev, b, c))(block_src, cluster_src)


def build(src: bytes, codec: str, method: str):
    """The source with one track re-encoded; returns the bytes and the header-stripping prefix (or None)."""
    top = parse(src, 0, len(src))
    seg = segment(top)
    entry = track_entry_for(top, codec)
    track = track_number(entry)
    found = frames(top, track)
    if not found:
        raise Malformed(f"{codec} track has no blocks")

    prefix = None
    if method == "strip":
        prefix = common_prefix([data for _, _, data in found])
        if not prefix:
            raise Malformed(f"{codec} frames have no common prefix to strip")
        entry.children.append(content_encodings(3, prefix))
    elif method == "zlib":
        entry.children.append(content_encodings(0, None))
    else:
        raise Malformed(f"unknown method {method}")

    for block, head, data in found:
        stored = data[len(prefix):] if method == "strip" else zlib.compress(data)
        block.payload = head + stored

    rewrite_positions(top)
    return layout(top), prefix


def _seek_value(prev: dict, target: int, seg_orig: int) -> bytes:
    return place(prev, target, seg_orig, SEG_HDR)


def _cluster_value(prev: dict, target: int, seg_orig: int) -> bytes:
    return place(prev, target, seg_orig, SEG_HDR)


def _relative_value(prev: dict, block: int, cluster: int) -> bytes:
    if not prev:
        return bytes(8)
    return (prev[block] - (prev[cluster] + CLUSTER_HDR)).to_bytes(8, "big")


def decoded_frames(data: bytes, codec: str) -> list:
    """The frames of one codec's track, with ContentEncodings undone (zlib, header stripping)."""
    top = parse(data, 0, len(data))
    entry = track_entry_for(top, codec)
    track = track_number(entry)
    encodings = child_opt(entry.children, CONTENT_ENCODINGS)
    algo, settings = None, None
    if encodings is not None:
        encoding = child(encodings.children, CONTENT_ENCODING)
        compression = child(encoding.children, CONTENT_COMPRESSION)
        algo = uint_of(child(compression.children, CONTENT_COMP_ALGO))
        settings_node = child_opt(compression.children, CONTENT_COMP_SETTINGS)
        settings = settings_node.payload if settings_node is not None else b""
    out = []
    for _, _, stored in frames(top, track):
        if algo == 0:
            out.append(zlib.decompress(stored))
        elif algo == 3:
            out.append(settings + stored)
        elif algo is None:
            out.append(stored)
        else:
            raise Malformed(f"unexpected ContentCompAlgo {algo}")
    return out


def verify(src: bytes, out: bytes, codec: str) -> None:
    """Both files decode to the same frames of the codec's track."""
    if decoded_frames(out, codec) != decoded_frames(src, codec):
        raise Malformed(f"{codec} frames differ after decoding")


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="Write the Matroska ContentEncodings fixtures.")
    parser.add_argument("--src", type=Path, default=DEFAULT_SRC)
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    args = parser.parse_args(argv)
    try:
        src = args.src.read_bytes()
        for name, codec, method in PLANS:
            out, prefix = build(src, codec, method)
            verify(src, out, codec)
            (args.out / name).write_bytes(out)
            detail = f" prefix {prefix.hex()}" if prefix is not None else " zlib"
            print(f"{name}\t{len(out)} bytes{detail}")
    except (Malformed, zlib.error, IndexError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
