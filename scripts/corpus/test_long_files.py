#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Unit tests for long_files.py (no FFmpeg needed): run with `python3 -I scripts/corpus/test_long_files.py`."""
import importlib.util
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("sme_corpus_long_files", HERE / "long_files.py")
long_files = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(long_files)


class ManifestTests(unittest.TestCase):
    def test_every_item_has_a_unique_id_and_an_expected_duration(self):
        ids = [item["id"] for item in long_files.ITEMS]
        self.assertEqual(len(ids), len(set(ids)))
        for item in long_files.ITEMS:
            self.assertEqual(long_files.DURATION, 600)
            self.assertIn("expect", item)

    def test_size_and_hash_are_marked_until_generated(self):
        for item in long_files.ITEMS:
            self.assertIn("to be filled", item["sha256"])
            self.assertIn("to be filled", item["bytes"])

    def test_command_is_an_argument_list_for_ten_minutes(self):
        item = long_files.ITEMS[0]
        cmd = long_files.build_command(item, "ffmpeg", Path("out.mkv"))
        self.assertIsInstance(cmd, list)
        self.assertEqual(cmd[0], "ffmpeg")
        self.assertEqual(cmd[-1], "out.mkv")
        self.assertIn("testsrc2=size=1280x720:rate=24000/1001:duration=600", cmd)
        self.assertEqual(cmd[cmd.index("-t") + 1], "600")

    def test_hevc_item_uses_hvc1_tag(self):
        item = next(i for i in long_files.ITEMS if i["id"] == "long_hevc_aac_mp4")
        cmd = long_files.build_command(item, "ffmpeg", Path("out.mp4"))
        self.assertEqual(cmd[cmd.index("-tag:v") + 1], "hvc1")


if __name__ == "__main__":
    unittest.main()
