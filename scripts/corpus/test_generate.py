#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for generate.py that need no FFmpeg. Run: python3 -I scripts/corpus/test_generate.py"""
import copy
import importlib.util
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("sme_corpus_generate", HERE / "generate.py")
gen = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(gen)

ITEM = {
    "id": "t", "file": "t.mp4", "encoders": ["libx264", "aac"],
    "args": ["-f", "lavfi", "-i", "testsrc2=size=320x180:rate=25:duration=3", "-c:v", "libx264"],
    "expect": {"container": "mp4", "duration": 3.0, "streams": [
        {"codec_type": "video", "codec_name": "h264", "width": 320, "height": 180, "pix_fmt": "yuv420p"},
        {"codec_type": "audio", "codec_name": "aac", "channels": 2, "sample_rate": 48000}]},
}


def probe(**over):
    """Fake ffprobe JSON that matches ITEM; keyword overrides replace top-level parts."""
    data = {
        "format": {"format_name": "mov,mp4,m4a,3gp,3g2,mj2", "duration": "3.012000"},
        "streams": [
            {"codec_type": "video", "codec_name": "h264", "width": 320, "height": 180, "pix_fmt": "yuv420p"},
            {"codec_type": "audio", "codec_name": "aac", "channels": 2, "sample_rate": "48000"}],
    }
    data.update(over)
    return data


class ManifestTests(unittest.TestCase):
    def test_shipped_manifest_is_valid(self):
        items = gen.load_manifest()
        self.assertEqual(gen.validate_manifest(items), [])
        self.assertGreaterEqual(len(items), 15)

    def test_valid_item(self):
        self.assertEqual(gen.validate_manifest([ITEM]), [])

    def test_missing_field(self):
        bad = copy.deepcopy(ITEM)
        del bad["expect"]
        self.assertTrue(any("missing field 'expect'" in e for e in gen.validate_manifest([bad])))

    def test_duplicate_id_and_file(self):
        errs = gen.validate_manifest([ITEM, copy.deepcopy(ITEM)])
        self.assertTrue(any("duplicate id" in e for e in errs))
        self.assertTrue(any("duplicate file" in e for e in errs))

    def test_args_must_be_a_list_not_a_shell_string(self):
        bad = copy.deepcopy(ITEM)
        bad["args"] = "-f lavfi -i testsrc2 -c:v libx264"
        self.assertTrue(any("'args' must be a list" in e for e in gen.validate_manifest([bad])))

    def test_file_must_be_plain_name(self):
        bad = copy.deepcopy(ITEM)
        bad["file"] = "../evil.mp4"
        self.assertTrue(any("plain file name" in e for e in gen.validate_manifest([bad])))

    def test_unknown_stream_field(self):
        bad = copy.deepcopy(ITEM)
        bad["expect"]["streams"][0]["bogus"] = 1
        self.assertTrue(any("unknown field 'bogus'" in e for e in gen.validate_manifest([bad])))

    def test_side_file_must_exist(self):
        bad = copy.deepcopy(ITEM)
        bad["args"] = bad["args"] + ["-i", "{work}/sub.srt"]
        self.assertTrue(any("side file" in e for e in gen.validate_manifest([bad])))

    def test_empty_manifest(self):
        self.assertTrue(gen.validate_manifest([]))


class CompareTests(unittest.TestCase):
    def test_match(self):
        self.assertEqual(gen.compare(ITEM, probe()), [])

    def test_wrong_codec(self):
        data = probe()
        data["streams"][0]["codec_name"] = "hevc"
        out = gen.compare(ITEM, data)
        self.assertEqual(len(out), 1)
        self.assertIn("stream 0 codec_name is 'hevc', expected 'h264'", out[0])

    def test_duration_out_of_tolerance(self):
        out = gen.compare(ITEM, probe(format={"format_name": "mov,mp4", "duration": "3.25"}))
        self.assertEqual(len(out), 1)
        self.assertIn("duration 3.250", out[0])

    def test_duration_inside_tolerance(self):
        self.assertEqual(gen.compare(ITEM, probe(format={"format_name": "mov,mp4", "duration": "3.09"})), [])

    def test_missing_stream(self):
        data = probe()
        data["streams"].pop()
        out = gen.compare(ITEM, data)
        self.assertTrue(any("1 stream(s), expected 2" in m for m in out))
        self.assertTrue(any("stream 1 (audio/aac) is missing" in m for m in out))

    def test_wrong_container(self):
        out = gen.compare(ITEM, probe(format={"format_name": "matroska,webm", "duration": "3.0"}))
        self.assertTrue(any("container is 'matroska,webm'" in m for m in out))

    def test_numbers_compare_as_numbers(self):
        # ffprobe reports sample_rate as the text "48000"; the manifest holds the number.
        self.assertEqual(gen.compare(ITEM, probe()), [])
        data = probe()
        data["streams"][1]["sample_rate"] = "44100"
        self.assertTrue(any("sample_rate" in m for m in gen.compare(ITEM, data)))

    def test_missing_property(self):
        data = probe()
        del data["streams"][0]["pix_fmt"]
        self.assertTrue(any("pix_fmt is None" in m for m in gen.compare(ITEM, data)))

    def test_fragmented_flag(self):
        item = copy.deepcopy(ITEM)
        item["expect"]["fragmented"] = True
        self.assertEqual(gen.compare(item, probe(), True), [])
        self.assertTrue(any("fragmented is False" in m for m in gen.compare(item, probe(), False)))


class CommandTests(unittest.TestCase):
    def test_command_is_an_argument_list(self):
        cmd = gen.build_command(ITEM, "/usr/bin/ffmpeg", Path("/o/t.mp4"), Path("/w"))
        self.assertIsInstance(cmd, list)
        self.assertTrue(all(isinstance(a, str) for a in cmd))
        self.assertEqual(cmd[0], "/usr/bin/ffmpeg")
        self.assertEqual(cmd[-1], "/o/t.mp4")
        self.assertIn("-y", cmd)
        self.assertIn("testsrc2=size=320x180:rate=25:duration=3", cmd)

    def test_work_placeholder_is_replaced(self):
        item = copy.deepcopy(ITEM)
        item["args"] = ["-i", "{work}/sub.srt"]
        cmd = gen.build_command(item, "ffmpeg", Path("o.mkv"), Path("/w"))
        self.assertIn("/w/sub.srt", cmd)

    def test_path_with_spaces_stays_one_argument(self):
        cmd = gen.build_command(ITEM, "ffmpeg", Path("/my dir/t.mp4"), Path("/w"))
        self.assertEqual(cmd[-1], "/my dir/t.mp4")

    def test_probe_command(self):
        cmd = gen.build_probe_command("ffprobe", Path("/a b/x.mkv"))
        self.assertEqual(cmd[0], "ffprobe")
        self.assertEqual(cmd[-1], "/a b/x.mkv")
        self.assertIn("json", cmd)

    def test_missing_encoders(self):
        self.assertEqual(gen.missing_encoders(ITEM, {"aac"}), ["libx264"])
        self.assertEqual(gen.missing_encoders(ITEM, {"aac", "libx264"}), [])


class MoofTests(unittest.TestCase):
    @staticmethod
    def box(kind: bytes, payload: bytes = b"") -> bytes:
        return (8 + len(payload)).to_bytes(4, "big") + kind + payload

    def scan(self, data: bytes) -> bool:
        with tempfile.TemporaryDirectory() as d:
            p = Path(d) / "x.mp4"
            p.write_bytes(data)
            return gen.has_moof(p)

    def test_fragmented(self):
        self.assertTrue(self.scan(self.box(b"ftyp", b"isom") + self.box(b"moov", b"x" * 20) + self.box(b"moof", b"y")))

    def test_not_fragmented(self):
        self.assertFalse(self.scan(self.box(b"ftyp", b"isom") + self.box(b"moov", b"x" * 20) + self.box(b"mdat", b"z")))


if __name__ == "__main__":
    unittest.main()
