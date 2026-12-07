#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for compare.py. Golden files are used when present (corpus/golden/), otherwise those tests skip.
Run: python3 -I scripts/corpus/test_compare.py"""
import contextlib
import copy
import importlib.util
import io
import json
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
GOLDEN = HERE.parent.parent / "corpus" / "golden"
_spec = importlib.util.spec_from_file_location("sme_corpus_compare", HERE / "compare.py")
compare = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(compare)

PROBE = {"format": {"duration": "3.008000", "bit_rate": "100000", "tags": {"title": "a"}},
         "streams": [{"index": 0, "width": 320, "codec_name": "h264"}]}
PACKETS = [{"stream_index": 0, "pts": 0, "dts": 0, "duration": 512, "size": "100", "flags": "K__"},
           {"stream_index": 1, "pts": 5, "dts": 5, "duration": 10, "size": "20", "flags": "K__"},
           {"stream_index": 0, "pts": 512, "dts": 512, "duration": 512, "size": "50", "flags": "___"}]


def write_json(folder: Path, name: str, data) -> str:
    path = folder / name
    path.write_text(json.dumps(data), encoding="utf-8")
    return str(path)


class ProbeTests(unittest.TestCase):
    def test_compare_probe_identical_is_equal(self):
        self.assertEqual(compare.compare_probe(PROBE, copy.deepcopy(PROBE)), [])

    def test_compare_probe_changed_value_names_the_path(self):
        other = copy.deepcopy(PROBE)
        other["streams"][0]["width"] = 640
        diffs = compare.compare_probe(PROBE, other)
        self.assertEqual([str(d) for d in diffs], ["streams[0].width: expected 320, got 640"])

    def test_compare_probe_duration_within_default_tolerance(self):
        other = copy.deepcopy(PROBE)
        other["format"]["duration"] = "3.008400"
        self.assertEqual(compare.compare_probe(PROBE, other), [])

    def test_compare_probe_duration_beyond_tolerance_differs(self):
        other = copy.deepcopy(PROBE)
        other["format"]["duration"] = "3.100000"
        self.assertEqual(len(compare.compare_probe(PROBE, other)), 1)

    def test_compare_probe_relative_tolerance_on_bit_rate(self):
        other = copy.deepcopy(PROBE)
        other["format"]["bit_rate"] = "103000"
        self.assertEqual(compare.compare_probe(PROBE, other), [])
        other["format"]["bit_rate"] = "120000"
        self.assertEqual(len(compare.compare_probe(PROBE, other)), 1)

    def test_compare_probe_missing_and_extra_fields_are_reported(self):
        other = copy.deepcopy(PROBE)
        del other["format"]["tags"]["title"]
        other["format"]["tags"]["encoder"] = "x"
        paths = sorted(d.path for d in compare.compare_probe(PROBE, other))
        self.assertEqual(paths, ["format.tags.encoder", "format.tags.title"])

    def test_compare_probe_ignore_glob_skips_fields(self):
        other = copy.deepcopy(PROBE)
        other["format"]["tags"] = {}
        self.assertEqual(compare.compare_probe(PROBE, other, ignore=["format.tags*"]), [])

    def test_compare_probe_stream_count_differs(self):
        other = copy.deepcopy(PROBE)
        other["streams"].append({"index": 1})
        self.assertEqual(compare.compare_probe(PROBE, other)[0].path, "streams.length")

    def test_compare_probe_golden_reference_vs_itself_is_equal(self):
        files = sorted((GOLDEN / "probe").glob("*.json"))
        if not files:
            self.skipTest("corpus/golden/probe not present")
        for path in files:
            document = json.loads(path.read_text(encoding="utf-8"))
            self.assertEqual(compare.compare_probe(document, copy.deepcopy(document)), [], path.name)


class PacketTests(unittest.TestCase):
    def test_compare_packets_identical_is_equal(self):
        self.assertEqual(compare.compare_packets(PACKETS, copy.deepcopy(PACKETS)), [])

    def test_compare_packets_accepts_object_with_packets_key(self):
        self.assertEqual(compare.compare_packets({"packets": PACKETS}, PACKETS), [])

    def test_compare_packets_pts_off_by_one_needs_tolerance(self):
        other = copy.deepcopy(PACKETS)
        other[0]["pts"] = 1
        self.assertEqual([d.path for d in compare.compare_packets(PACKETS, other)], ["stream 0 packet 0.pts"])
        self.assertEqual(compare.compare_packets(PACKETS, other, ts_tolerance=1), [])

    def test_compare_packets_size_differs(self):
        other = copy.deepcopy(PACKETS)
        other[1]["size"] = "21"
        self.assertEqual(len(compare.compare_packets(PACKETS, other)), 1)
        self.assertEqual(compare.compare_packets(PACKETS, other, size_tolerance=1), [])

    def test_compare_packets_flags_keyframe_only(self):
        other = copy.deepcopy(PACKETS)
        other[2]["flags"] = "__D"
        self.assertEqual(len(compare.compare_packets(PACKETS, other)), 1)
        self.assertEqual(compare.compare_packets(PACKETS, other, keyframe_only=True), [])

    def test_compare_packets_count_differs_per_stream(self):
        self.assertEqual(compare.compare_packets(PACKETS, PACKETS[:2])[0].path, "stream 0: packet count")

    def test_compare_packets_interleaving_order_does_not_matter(self):
        self.assertEqual(compare.compare_packets(PACKETS, [PACKETS[1], PACKETS[0], PACKETS[2]]), [])

    def test_compare_packets_hash_compared_when_both_present(self):
        a = [dict(PACKETS[0], md5="aa")]
        b = [dict(PACKETS[0], md5="bb")]
        self.assertEqual(len(compare.compare_packets(a, b)), 1)
        self.assertEqual(compare.compare_packets(a, [PACKETS[0]]), [])

    def test_compare_packets_golden_reference_vs_itself_is_equal(self):
        files = sorted((GOLDEN / "hls").glob("*/packets.json"))
        if not files:
            self.skipTest("corpus/golden/hls not present")
        for path in files:
            document = json.loads(path.read_text(encoding="utf-8"))
            self.assertEqual(compare.compare_packets(document, copy.deepcopy(document)), [], str(path))


class CliTests(unittest.TestCase):
    def run_main(self, *args):
        out = io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
            return compare.main(list(args)), out.getvalue()

    def test_main_probe_equal_returns_0_and_difference_returns_1(self):
        with tempfile.TemporaryDirectory() as tmp:
            a, b = Path(tmp), copy.deepcopy(PROBE)
            b["streams"][0]["width"] = 1
            expected = write_json(a, "a.json", PROBE)
            self.assertEqual(self.run_main("probe", expected, write_json(a, "same.json", PROBE))[0], 0)
            code, out = self.run_main("probe", expected, write_json(a, "b.json", b))
            self.assertEqual(code, 1)
            self.assertIn("streams[0].width", out)

    def test_main_tolerance_option_applies(self):
        with tempfile.TemporaryDirectory() as tmp:
            other = copy.deepcopy(PROBE)
            other["streams"][0]["width"] = 321
            a, b = write_json(Path(tmp), "a.json", PROBE), write_json(Path(tmp), "b.json", other)
            self.assertEqual(self.run_main("probe", a, b)[0], 1)
            self.assertEqual(self.run_main("probe", a, b, "--tolerance", "width=1")[0], 0)

    def test_main_unreadable_input_returns_2(self):
        self.assertEqual(self.run_main("probe", "/nonexistent/a.json", "/nonexistent/b.json")[0], 2)

    def test_main_bad_usage_returns_2(self):
        self.assertEqual(self.run_main("bogus")[0], 2)


if __name__ == "__main__":
    unittest.main()
