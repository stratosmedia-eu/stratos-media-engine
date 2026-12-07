#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Offline tests of boxdump.py (no FFmpeg, no media files): run with `python3 -I scripts/corpus/test_boxdump.py`."""
import struct
import sys
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import boxdump  # noqa: E402


def box(fourcc: bytes, payload: bytes = b"") -> bytes:
    return struct.pack(">I4s", 8 + len(payload), fourcc) + payload


def box64(fourcc: bytes, payload: bytes = b"") -> bytes:
    return struct.pack(">I4sQ", 1, fourcc, 16 + len(payload)) + payload


class DumpTests(unittest.TestCase):
    def test_flat_top_level_boxes_have_offsets_and_sizes(self):
        data = box(b"ftyp", b"isom0000") + box(b"free", b"xx")
        lines, bad = boxdump.dump(data)
        self.assertEqual(bad, 0)
        self.assertEqual(lines, ["ftyp offset=0 size=16 header=8", "free offset=16 size=10 header=8"])

    def test_nested_containers_are_walked_with_paths(self):
        data = box(b"moov", box(b"mvhd", b"\x00" * 4) + box(b"trak", box(b"tkhd", b"\x00" * 4)))
        lines, bad = boxdump.dump(data)
        self.assertEqual(bad, 0)
        self.assertIn("moov/trak/tkhd offset=", " ".join(lines) + " ")
        self.assertEqual(lines[0].split()[0], "moov")
        self.assertEqual(lines[1].split()[0], "moov/mvhd")

    def test_64_bit_size_is_read_after_the_type(self):
        data = box64(b"mdat", b"abcd")
        lines, bad = boxdump.dump(data)
        self.assertEqual(bad, 0)
        self.assertEqual(lines, ["mdat offset=0 size=20 header=16"])

    def test_size_zero_runs_to_the_end_of_the_file(self):
        data = struct.pack(">I4s", 0, b"mdat") + b"payload!"
        lines, bad = boxdump.dump(data)
        self.assertEqual(bad, 0)
        self.assertEqual(lines, ["mdat offset=0 size=16 header=8"])

    def test_meta_skips_its_four_byte_full_box_header(self):
        data = box(b"meta", b"\x00\x00\x00\x00" + box(b"hdlr", b"\x00" * 4))
        lines, bad = boxdump.dump(data)
        self.assertEqual(bad, 0)
        self.assertEqual(lines[1].split()[0], "meta/hdlr")

    def test_child_running_past_its_parent_is_malformed_not_a_crash(self):
        bad_child = struct.pack(">I4s", 100, b"stsz") + b"\x00" * 4
        data = box(b"moov", bad_child)
        lines, bad = boxdump.dump(data)
        self.assertEqual(bad, 1)
        self.assertTrue(lines[-1].startswith("malformed offset 8:"), lines)

    def test_size_smaller_than_header_is_malformed(self):
        data = struct.pack(">I4s", 4, b"free")
        lines, bad = boxdump.dump(data)
        self.assertEqual(bad, 1)
        self.assertIn("smaller than the header", lines[0])

    def test_truncated_header_is_malformed(self):
        lines, bad = boxdump.dump(b"\x00\x00\x00")
        self.assertEqual(bad, 1)
        self.assertIn("fewer than 8 bytes", lines[0])

    def test_depth_limit_stops_descending(self):
        data = b"\x00" * 0
        inner = box(b"free", b"")
        for _ in range(5):
            inner = box(b"moov", inner)
        lines, bad = boxdump.dump(data + inner, max_depth=3)
        self.assertEqual(bad, 0)
        self.assertTrue(any("depth-limit" in line for line in lines), lines)

    def test_box_limit_stops_the_walk(self):
        data = box(b"free") * 10
        lines, bad = boxdump.dump(data, max_boxes=3)
        self.assertEqual(bad, 1)
        self.assertTrue(lines[-1].startswith("malformed box limit"), lines)


class MainTests(unittest.TestCase):
    def test_bad_arguments_exit_2(self):
        self.assertEqual(boxdump.main(["--max-depth", "0", str(Path(__file__))]), 2)

    def test_missing_file_exits_2(self):
        self.assertEqual(boxdump.main(["/nonexistent/no-such-file.mp4"]), 2)

    def test_valid_file_exits_0(self):
        import tempfile
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "t.mp4"
            path.write_bytes(box(b"ftyp", b"isom0000"))
            self.assertEqual(boxdump.main([str(path)]), 0)


if __name__ == "__main__":
    unittest.main(verbosity=1)
