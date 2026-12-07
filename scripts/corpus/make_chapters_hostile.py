#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Hostile Matroska fixture: many empty Chapters elements before the first cluster.

Writes `crates/sme-media/tests/fixtures/mkv_empty_chapters.mkv` (under 4 KiB): `h264_only_n4.mkv` with
CHAPTERS_COUNT empty `Chapters` elements inserted between the Tracks and the first Cluster. The cap that T55 sets
(`MAX_TAGS_ELEMENTS`, 64 in `crates/sme-media/src/matroska/probe.rs`) is below CHAPTERS_COUNT, so a reader that keeps
every header before the first cluster fails the test. SeekHead and Cues positions are rewritten to the new layout, and
the decoded frames are checked against the source's.

  make_chapters_hostile.py [--src FILE] [--out FILE]

Standard library only. Exit code: 0 ok, 1 the input is not what the script expects or the check failed, 2 bad usage.
"""
import argparse
import importlib.util
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_SRC = REPO / "crates" / "sme-media" / "tests" / "fixtures" / "h264_only_n4.mkv"
DEFAULT_OUT = REPO / "crates" / "sme-media" / "tests" / "fixtures" / "mkv_empty_chapters.mkv"

CHAPTERS_COUNT = 80
MAX_BYTES = 4096
CHAPTERS = bytes.fromhex("1043A770")
CODEC = "V_MPEG4/ISO/AVC"

spec = importlib.util.spec_from_file_location("mk", HERE / "make_content_encoding_fixtures.py")
mk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mk)


def main(argv=None) -> int:
    parser = argparse.ArgumentParser(description="Write the empty-Chapters hostile fixture.")
    parser.add_argument("--src", type=Path, default=DEFAULT_SRC)
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    args = parser.parse_args(argv)
    try:
        src = args.src.read_bytes()
        top = mk.parse(src, 0, len(src))
        seg = mk.segment(top)
        first_cluster = next(i for i, n in enumerate(seg.children) if n.id == mk.CLUSTER)
        seg.children[first_cluster:first_cluster] = [mk.Node(CHAPTERS, children=[]) for _ in range(CHAPTERS_COUNT)]
        mk.rewrite_positions(top)
        out = mk.layout(top)
        if len(out) > MAX_BYTES:
            raise mk.Malformed(f"{len(out)} bytes, over {MAX_BYTES}")
        mk.verify(src, out, CODEC)
        args.out.write_bytes(out)
        print(f"{args.out.name}\t{len(out)} bytes, {CHAPTERS_COUNT} empty Chapters")
    except (mk.Malformed, StopIteration, IndexError, OSError) as error:
        print(f"error: {error}", file=sys.stderr)
        return 1
    return 0


if __name__ == "__main__":
    sys.exit(main())
