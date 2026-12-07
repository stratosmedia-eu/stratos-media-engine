#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for hostile.py that require no FFmpeg. Run: python3 -I scripts/corpus/test_hostile.py"""
import contextlib
import importlib.util
import io
import json
import stat
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("sme_corpus_hostile", HERE / "hostile.py")
hostile = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(hostile)


class TruncationTests(unittest.TestCase):
    def test_truncate_valid_offset(self):
        data = b"0123456789abcdef"
        self.assertEqual(hostile.mutate_truncate(data, 5), b"01234")
        self.assertEqual(hostile.mutate_truncate(data, 0), b"")

    def test_truncate_invalid_offset(self):
        data = b"0123456789"
        with self.assertRaises(ValueError):
            hostile.mutate_truncate(data, 100)
        with self.assertRaises(ValueError):
            hostile.mutate_truncate(data, -1)


class LengthFieldTests(unittest.TestCase):
    def test_mp4_box_length_zero(self):
        # 4 bytes size 16, 4 bytes 'ftyp', 8 bytes payload
        box = (16).to_bytes(4, "big") + b"ftyp" + b"12345678"
        mutated = hostile.mutate_mp4_box_length(box, b"ftyp", 0)
        self.assertEqual(mutated[:4], (0).to_bytes(4, "big"))
        self.assertEqual(mutated[4:8], b"ftyp")

    def test_mp4_box_length_huge(self):
        box = (20).to_bytes(4, "big") + b"moov" + b"x" * 12
        mutated = hostile.mutate_mp4_box_length(box, b"moov", 0x7FFFFFFF)
        self.assertEqual(mutated[:4], (0x7FFFFFFF).to_bytes(4, "big"))
        self.assertEqual(mutated[4:8], b"moov")

    def test_mp4_missing_box_raises(self):
        data = b"\x00\x00\x00\x08mdat"
        with self.assertRaises(ValueError):
            hostile.mutate_mp4_box_length(data, b"moov", 0)

    def test_mkv_ebml_length_zero(self):
        # EBML ID 0x1A45DFA3 + length vint 0x85 + 5 bytes payload
        data = b"\x1a\x45\xdf\xa3\x85\x01\x02\x03\x04\x05"
        mutated = hostile.mutate_mkv_ebml_length_zero(data)
        self.assertEqual(mutated[4], 0x80)

    def test_mkv_ebml_length_huge(self):
        data = b"\x1a\x45\xdf\xa3\x85\x01\x02\x03\x04\x05"
        mutated = hostile.mutate_mkv_ebml_length_huge(data)
        self.assertEqual(mutated[4:12], b"\x01\x7f\xff\xff\xff\xff\xff\xff")


class NestingTests(unittest.TestCase):
    def test_deep_nesting_mp4(self):
        depth = 10
        buf = hostile.mutate_deep_nesting_mp4(depth)
        self.assertEqual(len(buf), 8 * depth)
        for i in range(depth):
            offset = i * 8
            sz = int.from_bytes(buf[offset:offset + 4], "big")
            tag = buf[offset + 4:offset + 8]
            self.assertEqual(sz, 8 * (depth - i))
            self.assertEqual(tag, b"udta")

    def test_deep_nesting_mkv(self):
        depth = 5
        buf = hostile.mutate_deep_nesting_mkv(depth)
        self.assertEqual(len(buf), 12 * depth)
        for i in range(depth):
            offset = i * 12
            self.assertEqual(buf[offset:offset + 5], b"\x18\x53\x80\x67\x01")


class ElementMutationTests(unittest.TestCase):
    def test_missing_element(self):
        data = b"PREFIX_TARGET_SUFFIX"
        mutated = hostile.mutate_missing_element(data, 7, 6)
        self.assertEqual(mutated, b"PREFIX__SUFFIX")

    def test_missing_element_invalid(self):
        data = b"TEST"
        with self.assertRaises(ValueError):
            hostile.mutate_missing_element(data, 2, 5)

    def test_duplicate_element(self):
        data = b"ABCXYZ"
        mutated = hostile.mutate_duplicate_element(data, 3, b"XYZ")
        self.assertEqual(mutated, b"ABCXYZXYZ")


class ByteFlipsTests(unittest.TestCase):
    def test_deterministic_seed(self):
        data = b"A" * 1000
        run1 = hostile.mutate_byte_flips(data, 30, seed=123)
        run2 = hostile.mutate_byte_flips(data, 30, seed=123)
        self.assertEqual(run1, run2)
        self.assertNotEqual(run1, data)

    def test_different_seeds_differ(self):
        data = b"B" * 1000
        run1 = hostile.mutate_byte_flips(data, 30, seed=1)
        run2 = hostile.mutate_byte_flips(data, 30, seed=2)
        self.assertNotEqual(run1, run2)


class SuiteBuildTests(unittest.TestCase):
    def test_suite_build_with_synthetic_files(self):
        with tempfile.TemporaryDirectory() as td:
            p_td = Path(td)
            # Create minimal valid landmarks for MP4 and MKV
            # MP4: ftyp (20b), moov (20b)
            mp4 = ((20).to_bytes(4, "big") + b"ftyp" + b"isom" + b"\x00" * 8 +
                   (20).to_bytes(4, "big") + b"moov" + b"\x00" * 12 +
                   (20).to_bytes(4, "big") + b"mdat" + b"\x00" * 12)
            # MKV: EBML header (10b), Segment (0x18538067), Info (0x1549a966), Tracks (0x1654ae6b), Cluster (0x1f43b675)
            mkv = (b"\x1a\x45\xdf\xa3\x85\x00\x00\x00\x00\x00" +
                   b"\x18\x53\x80\x67\x01\x00\x00\x00\x00\x00\x00\x50" +
                   b"\x15\x49\xa9\x66\x84\x01\x02\x03\x04" +
                   b"\x16\x54\xae\x6b\x84\x05\x06\x07\x08" +
                   b"\x1f\x43\xb6\x75\x84\x09\x0a\x0b\x0c" + b"\x00" * 100)

            (p_td / "h264_aac_stereo.mp4").write_bytes(mp4)
            (p_td / "h264_aac_stereo.mkv").write_bytes(mkv)

            suite = hostile.build_hostile_suite(p_td, seed=42)
            self.assertEqual(len(suite), 18)
            for name, item in suite.items():
                self.assertIn("file", item)
                self.assertIn("sha256", item)
                self.assertGreater(len(item["bytes"]), 0)


class ExpectationTests(unittest.TestCase):
    FAKE_FFPROBE = (f"#!{sys.executable}\nimport sys\n"
                    "if '-version' in sys.argv:\n    print('ffprobe version fake'); sys.exit(0)\n"
                    "print('[mov,mp4 @ 0x5a1b2c] bad data in ' + sys.argv[-1], file=sys.stderr)\nsys.exit(1)\n")

    def make_inputs(self, folder: Path) -> tuple[Path, str]:
        synthetic = folder / "synthetic"
        synthetic.mkdir()
        (synthetic / "h264_aac_stereo.mp4").write_bytes((20).to_bytes(4, "big") + b"ftyp" + b"isom" + b"\x00" * 8 +
                                                        (20).to_bytes(4, "big") + b"moov" + b"\x00" * 12 +
                                                        (20).to_bytes(4, "big") + b"mdat" + b"\x00" * 12)
        (synthetic / "h264_aac_stereo.mkv").write_bytes(b"\x1a\x45\xdf\xa3\x85\x00\x00\x00\x00\x00" +
                                                        b"\x18\x53\x80\x67\x01\x00\x00\x00\x00\x00\x00\x50" +
                                                        b"\x15\x49\xa9\x66\x84\x01\x02\x03\x04" +
                                                        b"\x16\x54\xae\x6b\x84\x05\x06\x07\x08" +
                                                        b"\x1f\x43\xb6\x75\x84\x09\x0a\x0b\x0c" + b"\x00" * 100)
        fake = folder / "ffprobe"
        fake.write_text(self.FAKE_FFPROBE, encoding="utf-8")
        fake.chmod(fake.stat().st_mode | stat.S_IXUSR)
        return synthetic, str(fake)

    def run_main(self, *args: str) -> tuple[int, str]:
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            return hostile.main(list(args)), out.getvalue()

    def test_normalize_error_replaces_path_and_address(self):
        line = "[mov,mp4 @ 0x5a1b2c] bad data in /tmp/x/a.mp4"
        self.assertEqual(hostile.normalize_error(line, Path("/tmp/x/a.mp4")), "[mov,mp4 @ {addr}] bad data in {input}")

    def test_diff_expectations_reports_changed_missing_and_extra_files(self):
        item = {"exit_code": 1, "first_error": "e", "sha256": "s"}
        expected = {"items": {"a": item, "b": item, "c": item}}
        actual = {"items": {"a": item, "b": dict(item, exit_code=0), "d": item}}
        problems = hostile.diff_expectations(expected, actual)
        self.assertEqual(len(problems), 3)
        self.assertTrue(any(p.startswith("b: exit_code") for p in problems))
        self.assertTrue(any("c: not generated" in p for p in problems))
        self.assertTrue(any("d: missing from the committed file" in p for p in problems))

    def test_main_write_then_check_expectations_roundtrip(self):
        with tempfile.TemporaryDirectory() as td:
            folder = Path(td)
            synthetic, fake = self.make_inputs(folder)
            target = folder / "golden" / "expectations.json"
            args = ("--synthetic-dir", str(synthetic), "--ffprobe", fake, "--expectations", str(target))
            self.assertEqual(self.run_main("--write-expectations", *args)[0], 0)
            data = json.loads(target.read_text(encoding="utf-8"))
            self.assertEqual(data["reference"], "ffprobe version fake")
            first = next(iter(data["items"].values()))
            self.assertEqual((first["exit_code"], first["first_error"]), (1, "[mov,mp4 @ {addr}] bad data in {input}"))
            self.assertEqual(self.run_main("--check-expectations", *args)[0], 0)
            first["exit_code"] = 0
            target.write_text(json.dumps(data), encoding="utf-8")
            code, out = self.run_main("--check-expectations", *args)
            self.assertEqual(code, 1)
            self.assertIn("exit_code expected 0, got 1", out)

    def test_main_check_expectations_without_file_returns_2(self):
        with tempfile.TemporaryDirectory() as td:
            synthetic, fake = self.make_inputs(Path(td))
            code, _ = self.run_main("--check-expectations", "--synthetic-dir", str(synthetic), "--ffprobe", fake,
                                    "--expectations", str(Path(td) / "none.json"))
            self.assertEqual(code, 2)


if __name__ == "__main__":
    unittest.main()
