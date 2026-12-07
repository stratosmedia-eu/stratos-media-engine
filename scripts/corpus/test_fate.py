#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests of scripts/corpus/fate.py and fate_manifest.py (FATE-01): the comparison rules and the manifest's shape."""
import array
import importlib.util
import json
import struct
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent


def load(name):
    spec = importlib.util.spec_from_file_location(name, HERE / f"{name}.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


fate = load("fate")
manifest = load("fate_manifest")


def s16(*values):
    return array.array("h", values).tobytes()


def wav(samples: bytes) -> bytes:
    fmt = struct.pack("<HHIIHH", 1, 2, 44100, 176400, 4, 16)
    body = b"WAVE" + b"fmt " + struct.pack("<I", len(fmt)) + fmt + b"data" + struct.pack("<I", len(samples)) + samples
    return b"RIFF" + struct.pack("<I", len(body)) + body


class TinyPsnrTests(unittest.TestCase):
    def test_tiny_psnr_equal_s16_gives_zero(self):
        got = fate.tiny_psnr(s16(1, -2, 3), s16(1, -2, 3), "s16")
        self.assertEqual((got["stddev"], got["maxdiff"]), (0, 0))

    def test_tiny_psnr_one_step_off_reports_maxdiff_one(self):
        got = fate.tiny_psnr(s16(1, 2, 3, 4), s16(1, 3, 3, 4), "s16")
        self.assertEqual(got["maxdiff"], 1)
        self.assertEqual(got["stddev"], 0.5)

    def test_tiny_psnr_skips_wav_headers(self):
        got = fate.tiny_psnr(wav(s16(5, 6)), s16(5, 6), "s16")
        self.assertEqual((got["maxdiff"], got["size_a"], got["size_b"]), (0, 4, 4))

    def test_tiny_psnr_negative_shift_skips_bytes_of_second_file(self):
        got = fate.tiny_psnr(s16(7, 8), s16(0, 0, 7, 8), "s16", shift=-4)
        self.assertEqual((got["maxdiff"], got["size_b"]), (0, 4))

    def test_tiny_psnr_f32_scales_maxdiff_by_two_to_the_24(self):
        a = array.array("f", [0.5, 0.25]).tobytes()
        b = array.array("f", [0.5, 0.25 + 2 ** -24]).tobytes()
        self.assertAlmostEqual(fate.tiny_psnr(a, b, "f32")["maxdiff"], 1.0, places=3)


class JudgeTests(unittest.TestCase):
    CASE = {"cmp": {"mode": "maxdiff", "unit": "s16", "fuzz": 1}}

    def got(self, maxdiff, a=10, b=10):
        return {"stddev": 0.0, "maxdiff": maxdiff, "size_a": a, "size_b": b}

    def test_judge_maxdiff_at_the_fuzz_passes(self):
        self.assertEqual(fate.judge(self.CASE, self.got(1))[0], "pass")

    def test_judge_maxdiff_above_the_fuzz_fails(self):
        self.assertEqual(fate.judge(self.CASE, self.got(2))[0], "FAIL")

    def test_judge_size_difference_fails_without_a_tolerance(self):
        self.assertEqual(fate.judge(self.CASE, self.got(0, 10, 12))[0], "FAIL")

    def test_judge_stddev_within_fuzz_of_target_and_size_tolerance_passes(self):
        case = {"cmp": {"mode": "stddev", "unit": "s16", "fuzz": 1, "target": 404.53, "size_tolerance": 488}}
        got = {"stddev": 404.52, "maxdiff": 4000, "size_a": 1675800, "size_b": 1676288}
        self.assertEqual(fate.judge(case, got)[0], "pass")
        got["size_b"] += 1
        self.assertEqual(fate.judge(case, got)[0], "FAIL")


REF = "#tb 0: 1/1000\n0,          0,          0,      128,       84, 0x1beb2cc9\n0,        128,        128,      576,      533, 0xa5d425e9\n"


class FramecrcTests(unittest.TestCase):
    def test_judge_framecrc_equal_output_passes_whatever_the_padding(self):
        got = "#tb 0: 1/1000\n0, 0, 0, 128, 84, 0x1beb2cc9\n0, 128, 128, 576, 533, 0xa5d425e9\n"
        self.assertEqual(fate.judge_framecrc(REF, got)[0], "pass")

    def test_judge_framecrc_one_wrong_checksum_fails_and_names_the_column(self):
        got = REF.replace("0xa5d425e9", "0xa5d425e8")
        outcome, detail = fate.judge_framecrc(REF, got)
        self.assertEqual(outcome, "FAIL")
        self.assertIn("crc", detail)

    def test_judge_framecrc_missing_packet_fails(self):
        self.assertEqual(fate.judge_framecrc(REF, REF.rsplit("\n", 2)[0] + "\n")[0], "FAIL")

    def test_judge_framecrc_ignored_column_may_differ(self):
        got = REF.replace("128,       84", "0,       84")
        self.assertEqual(fate.judge_framecrc(REF, got)[0], "FAIL")
        self.assertEqual(fate.judge_framecrc(REF, got, {"ignore": ["duration"]})[0], "pass")

    def test_judge_framecrc_untimed_packet_skips_time_but_not_size(self):
        untimed = "0, 128, -9223372036854775808, 576, 533, 0xa5d425e9"
        got = "#tb 0: 1/1000\n0, 0, 0, 128, 84, 0x1beb2cc9\n" + untimed + "\n"
        self.assertEqual(fate.judge_framecrc(REF, got)[0], "FAIL")
        self.assertEqual(fate.judge_framecrc(REF, got, {"untimed": True})[0], "pass")
        self.assertEqual(fate.judge_framecrc(REF, got.replace(", 533,", ", 534,"), {"untimed": True})[0], "FAIL")

    def test_framecrc_cases_name_a_committed_reference(self):
        for case in manifest.CASES:
            if case["kind"] == "framecrc":
                self.assertTrue((HERE.parent.parent / case["local_ref"]).is_file(), case["name"])


class ManifestTests(unittest.TestCase):
    def test_manifest_names_are_unique_and_fields_complete(self):
        names = [c["name"] for c in manifest.CASES]
        self.assertEqual(len(names), len(set(names)))
        for case in manifest.CASES:
            for field in ("name", "mak", "kind", "codec", "sample", "ref", "cmp", "sme_code", "expect"):
                self.assertIn(field, case, case["name"])
            self.assertIn(case["expect"], ("pass", "unsupported"))
            self.assertIn(case["cmp"]["mode"], ("maxdiff", "stddev", "lines"))
            if case["expect"] == "unsupported":
                self.assertTrue(case["reason"], case["name"])

    def test_every_fetched_file_has_a_sha256_in_the_committed_list(self):
        hashes = json.loads((HERE.parent.parent / "corpus" / "golden" / "fate" / "fate_hashes.json").read_text())
        for rel in fate.needed_files(manifest.CASES):
            self.assertIn(rel, hashes)
            self.assertEqual(len(hashes[rel]), 64)


if __name__ == "__main__":
    unittest.main()
