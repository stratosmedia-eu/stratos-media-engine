#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Unit tests for make_content_encoding_fixtures.py: python3 -I scripts/corpus/test_make_content_encoding_fixtures.py"""
import importlib.util
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("mk", HERE / "make_content_encoding_fixtures.py")
mk = importlib.util.module_from_spec(spec)
spec.loader.exec_module(mk)


class VintTests(unittest.TestCase):
    def test_vint_len_counts_leading_zero_bits(self):
        self.assertEqual(mk.vint_len(0x80), 1)
        self.assertEqual(mk.vint_len(0x40), 2)
        self.assertEqual(mk.vint_len(0x01), 8)

    def test_vint_len_zero_first_byte_is_malformed(self):
        with self.assertRaises(mk.Malformed):
            mk.vint_len(0x00)

    def test_size8_round_trips_through_parse(self):
        element = bytes.fromhex("4286") + mk.size8(1) + b"\x01"
        top = mk.parse(element, 0, len(element))
        self.assertEqual(top[0].id, bytes.fromhex("4286"))
        self.assertEqual(top[0].payload, b"\x01")
        self.assertEqual(top[0].orig, 0)


class PrefixTests(unittest.TestCase):
    def test_common_prefix_of_frames(self):
        self.assertEqual(mk.common_prefix([b"\x0b\x77\x01", b"\x0b\x77\x02", b"\x0b\x77"]), b"\x0b\x77")

    def test_common_prefix_empty_when_frames_differ_at_once(self):
        self.assertEqual(mk.common_prefix([b"\x01", b"\x02"]), b"")


class RoundTripTests(unittest.TestCase):
    SOURCE = HERE.parent.parent / "crates" / "sme-media" / "tests" / "fixtures" / "h264_ac3.mkv"

    @classmethod
    def setUpClass(cls):
        cls.src = cls.SOURCE.read_bytes()

    def test_header_stripping_decodes_to_the_source_frames(self):
        out, prefix = mk.build(self.src, "A_AC3", "strip")
        self.assertEqual(prefix, b"\x0b\x77")
        mk.verify(self.src, out, "A_AC3")

    def test_zlib_decodes_to_the_source_frames(self):
        out, prefix = mk.build(self.src, "V_MPEG4/ISO/AVC", "zlib")
        self.assertIsNone(prefix)
        mk.verify(self.src, out, "V_MPEG4/ISO/AVC")

    def test_untouched_track_keeps_its_frames(self):
        out, _ = mk.build(self.src, "A_AC3", "strip")
        self.assertEqual(mk.decoded_frames(out, "V_MPEG4/ISO/AVC"), mk.decoded_frames(self.src, "V_MPEG4/ISO/AVC"))


if __name__ == "__main__":
    unittest.main()
