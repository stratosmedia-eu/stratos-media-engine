#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Offline tests of ebmldump.py (no FFmpeg, no media): run with `python3 -I scripts/corpus/test_ebmldump.py`."""
import sys
import tempfile
import unittest
from pathlib import Path

sys.path.insert(0, str(Path(__file__).resolve().parent))
import ebmldump  # noqa: E402

NAMES = {"1A45DFA3": "EBML", "18538067": "Segment", "1F43B675": "Cluster", "E7": "Timestamp",
         "A3": "SimpleBlock", "AE": "TrackEntry", "1654AE6B": "Tracks", "D7": "TrackNumber"}
MASTERS = {"1A45DFA3", "18538067", "1F43B675", "1654AE6B", "AE"}


def size_vint(n: int) -> bytes:
    """Smallest VINT for n, as the writer would use it (1 to 8 bytes)."""
    for length in range(1, 9):
        if n < (1 << (7 * length)) - 1:
            return (n | (1 << (7 * length))).to_bytes(length, "big")
    raise ValueError(n)


def elem(id_hex: str, payload: bytes = b"") -> bytes:
    return bytes.fromhex(id_hex) + size_vint(len(payload)) + payload


def dump(data: bytes, **kwargs):
    return ebmldump.dump(data, NAMES, MASTERS, **kwargs)


class DumpTests(unittest.TestCase):
    def test_flat_elements_have_ids_names_offsets_and_sizes(self):
        data = elem("1A45DFA3", b"") + elem("E7", b"\x01")
        lines, bad = dump(data)
        self.assertEqual(bad, 0)
        self.assertEqual(lines, ["EBML id=1A45DFA3 name=EBML offset=0 size=0 header=5",
                                 "Timestamp id=E7 name=Timestamp offset=5 size=1 header=2"])

    def test_nested_masters_build_paths(self):
        data = elem("1F43B675", elem("E7", b"\x00") + elem("A3", b"abc"))
        lines, bad = dump(data)
        self.assertEqual(bad, 0)
        self.assertEqual(lines[1].split()[0], "Cluster/Timestamp")
        self.assertEqual(lines[2].split()[0], "Cluster/SimpleBlock")

    def test_unknown_size_runs_to_the_end_of_the_parent(self):
        cluster = bytes.fromhex("1F43B675") + bytes.fromhex("01FFFFFFFFFFFFFF") + elem("E7", b"\x05")
        lines, bad = dump(cluster)
        self.assertEqual(bad, 0)
        self.assertIn("size=unknown", lines[0])
        self.assertEqual(lines[1].split()[0], "Cluster/Timestamp")

    def test_unknown_element_name_is_a_question_mark_with_the_hex_id(self):
        lines, bad = dump(elem("BF", b"\x00\x00\x00\x00"))
        self.assertEqual(bad, 0)
        self.assertIn("name=?", lines[0])
        self.assertTrue(lines[0].startswith("BF "))

    def test_id_longer_than_four_bytes_is_malformed(self):
        data = bytes.fromhex("0000000000") + b"\x81"
        lines, bad = dump(data)
        self.assertEqual(bad, 1)
        self.assertIn("zero byte", lines[0])

    def test_size_past_the_parent_is_malformed_not_a_crash(self):
        data = bytes.fromhex("1F43B675") + bytes.fromhex("8A") + b"\x00"
        lines, bad = dump(data)
        self.assertEqual(bad, 1)
        self.assertTrue(lines[-1].startswith("malformed offset 0:"), lines)

    def test_truncated_size_is_malformed(self):
        lines, bad = dump(bytes.fromhex("1A45DFA3"))
        self.assertEqual(bad, 1)
        self.assertIn("no byte left", lines[-1])

    def test_depth_limit_stops_descending(self):
        inner = elem("E7", b"\x00")
        for _ in range(5):
            inner = elem("1F43B675", inner)
        lines, bad = dump(inner, max_depth=2)
        self.assertEqual(bad, 0)
        self.assertTrue(any("depth-limit" in line for line in lines), lines)

    def test_element_limit_stops_the_walk(self):
        data = elem("E7", b"\x00") * 10
        lines, bad = dump(data, max_elements=3)
        self.assertEqual(bad, 1)
        self.assertTrue(lines[-1].startswith("malformed element limit"), lines)

    def test_names_file_is_read_when_present(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "names.json"
            path.write_text('{"elements": [{"id_hex": "E7", "name": "Timestamp", "type": "uint"}]}', encoding="utf-8")
            names, masters = ebmldump.load_names(path)
            self.assertEqual(names, {"E7": "Timestamp"})
            self.assertEqual(masters, set())


class MainTests(unittest.TestCase):
    def test_bad_arguments_exit_2(self):
        self.assertEqual(ebmldump.main(["--max-depth", "0", str(Path(__file__))]), 2)

    def test_missing_file_exits_2(self):
        self.assertEqual(ebmldump.main(["/nonexistent/no-such-file.mkv"]), 2)

    def test_valid_file_exits_0(self):
        with tempfile.TemporaryDirectory() as tmp:
            path = Path(tmp) / "t.mkv"
            path.write_bytes(elem("1A45DFA3", elem("E7", b"\x00")))
            self.assertEqual(ebmldump.main(["--names", str(Path(tmp) / "none.json"), str(path)]), 0)


if __name__ == "__main__":
    unittest.main(verbosity=1)
