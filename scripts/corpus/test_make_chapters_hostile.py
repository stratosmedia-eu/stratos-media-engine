#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Unit tests for make_chapters_hostile.py: python3 -I scripts/corpus/test_make_chapters_hostile.py"""
import importlib.util
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("hostile", HERE / "make_chapters_hostile.py")
hostile = importlib.util.module_from_spec(spec)
spec.loader.exec_module(hostile)


class EmptyChaptersTests(unittest.TestCase):
    def test_fixture_is_small_and_holds_the_chapters_before_the_first_cluster(self):
        with tempfile.TemporaryDirectory() as tmp:
            out = Path(tmp) / "mkv_empty_chapters.mkv"
            self.assertEqual(hostile.main(["--out", str(out)]), 0)
            data = out.read_bytes()
        self.assertLessEqual(len(data), hostile.MAX_BYTES)
        top = hostile.mk.parse(data, 0, len(data))
        children = hostile.mk.segment(top).children
        first_cluster = next(i for i, n in enumerate(children) if n.id == hostile.mk.CLUSTER)
        chapters = [n for n in children[:first_cluster] if n.id == hostile.CHAPTERS]
        self.assertEqual(len(chapters), hostile.CHAPTERS_COUNT)
        self.assertGreater(hostile.CHAPTERS_COUNT, 64)  # over MAX_TAGS_ELEMENTS, the cap T55 sets


if __name__ == "__main__":
    unittest.main()
