#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Unit tests for make_no_restriction_fixtures.py: python3 -I scripts/corpus/test_make_no_restriction_fixtures.py"""
import importlib.util
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
spec = importlib.util.spec_from_file_location("mk", HERE / "make_no_restriction_fixtures.py")
mk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mk)
FIXTURES = REPO / "crates" / "sme-media" / "tests" / "fixtures"


class StripTests(unittest.TestCase):
    def test_strip_clears_the_flag_of_an_x264_sps_and_keeps_the_length(self):
        # h264_aac.mkv is x264 output with a bitstream restriction.
        original = (FIXTURES / "h264_aac.mkv").read_bytes()
        stripped = mk.strip(original)
        self.assertEqual(len(stripped), len(original))
        self.assertEqual(sum(a != b for a, b in zip(original, stripped)), 1)

    def test_strip_twice_is_malformed(self):
        stripped = (FIXTURES / "h264_norestr_d1.mkv").read_bytes()
        with self.assertRaises(mk.Malformed):
            mk.strip(stripped)

    def test_strip_without_avcc_is_malformed(self):
        with self.assertRaises(mk.Malformed):
            mk.strip(b"\x00" * 64)

    def test_unescape_drops_emulation_prevention_and_maps_positions(self):
        rbsp, where = mk.unescape(bytes([0x00, 0x00, 0x03, 0x01, 0x02]))
        self.assertEqual(rbsp, bytes([0x00, 0x00, 0x01, 0x02]))
        self.assertEqual(where, [0, 1, 3, 4])

    def test_bits_past_the_end_is_malformed(self):
        with self.assertRaises(mk.Malformed):
            mk.Bits(b"\xff").u(9)


if __name__ == "__main__":
    unittest.main()
