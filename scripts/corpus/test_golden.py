#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for golden.py that need no reference build (a fake one is written to a temp folder).
Run: python3 -I scripts/corpus/test_golden.py"""
import contextlib
import importlib.util
import io
import stat
import sys
import tempfile
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("sme_corpus_golden", HERE / "golden.py")
golden = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(golden)

FAKE_TOOL = f"#!{sys.executable}\nimport sys\nprint('fake', ' '.join(sys.argv[1:]))\n"


def make_fake_reference(folder: Path) -> Path:
    folder.mkdir(parents=True, exist_ok=True)
    for name in ("ffmpeg", "ffprobe"):
        tool = folder / name
        tool.write_text(FAKE_TOOL, encoding="utf-8")
        tool.chmod(tool.stat().st_mode | stat.S_IXUSR)
    return folder


def run_main(*args: str) -> tuple[int, str]:
    out = io.StringIO()
    with contextlib.redirect_stdout(out), contextlib.redirect_stderr(out):
        code = golden.main(list(args))
    return code, out.getvalue()


class ParseTests(unittest.TestCase):
    def test_parse_keyframes_video_returns_keyframe_times_and_counts(self):
        text = "stream,3.021000\npacket,0.000000,K__\npacket,0.040000,___\npacket,1.000000,K__\nformat,3.021000\n"
        result = golden.parse_keyframes(text, "a.mkv")
        self.assertEqual(result, {"file": "a.mkv", "format_duration": "3.021000", "stream_duration": "3.021000",
                                  "video_packets": 3, "keyframe_pts_time": ["0.000000", "1.000000"]})

    def test_parse_keyframes_audio_only_has_null_stream_duration(self):
        result = golden.parse_keyframes("format,3.008000\n", "a.mka")
        self.assertIsNone(result["stream_duration"])
        self.assertEqual(result["video_packets"], 0)

    def test_playlist_names_fmp4_returns_init_and_segments(self):
        playlist = '#EXTM3U\n#EXT-X-MAP:URI="init.mp4"\n#EXTINF:3.0,\nseg0.mp4\n#EXT-X-ENDLIST\n'
        self.assertEqual(golden.playlist_names(playlist, False), (["init.mp4"], ["seg0.mp4"]))

    def test_playlist_names_ts_has_no_init(self):
        self.assertEqual(golden.playlist_names("#EXTM3U\n#EXTINF:3.0,\nseg0.ts\n", True), ([], ["seg0.ts"]))


class FolderTests(unittest.TestCase):
    def test_diff_files_missing_and_changed_are_reported(self):
        with tempfile.TemporaryDirectory() as tmp:
            folder = Path(tmp)
            (folder / "same.txt").write_text("a", encoding="utf-8")
            (folder / "changed.txt").write_text("old", encoding="utf-8")
            problems = golden.diff_files({"same.txt": "a", "changed.txt": "new", "gone.txt": "x"}, folder)
            self.assertEqual(len(problems), 2)
            self.assertTrue(any("changed.txt: differs" in p for p in problems))
            self.assertTrue(any("gone.txt: missing" in p for p in problems))

    def test_write_files_creates_subfolders(self):
        with tempfile.TemporaryDirectory() as tmp:
            golden.write_files({"id/index.m3u8": "x"}, Path(tmp))
            self.assertEqual((Path(tmp) / "id" / "index.m3u8").read_text(encoding="utf-8"), "x")

    def test_require_missing_media_raises(self):
        with tempfile.TemporaryDirectory() as tmp:
            with self.assertRaises(golden.MissingInputs):
                golden.require(Path(tmp), {"a": "a.mp4"}, ["a"])


class MainTests(unittest.TestCase):
    def test_main_unknown_kind_returns_2(self):
        self.assertEqual(run_main("--check", "--kind", "nope")[0], 2)

    def test_main_write_then_check_capabilities_roundtrip(self):
        with tempfile.TemporaryDirectory() as tmp:
            ref = make_fake_reference(Path(tmp) / "ref")
            gold = Path(tmp) / "golden"
            args = ("--reference", str(ref), "--golden", str(gold), "--kind", "capabilities")
            self.assertEqual(run_main("--write", *args)[0], 0)
            self.assertEqual((gold / "capabilities" / "hwaccels.txt").read_text(encoding="utf-8"),
                             "fake -hide_banner -hwaccels\n")
            self.assertEqual(run_main("--check", *args)[0], 0)
            (gold / "capabilities" / "hwaccels.txt").write_text("other\n", encoding="utf-8")
            code, out = run_main("--check", *args)
            self.assertEqual(code, 1)
            self.assertIn("hwaccels.txt: differs", out)

    def test_main_check_missing_inputs_skips_unless_strict(self):
        with tempfile.TemporaryDirectory() as tmp:
            ref = make_fake_reference(Path(tmp) / "ref")
            args = ("--check", "--reference", str(ref), "--golden", tmp, "--kind", "keyframes", "--media",
                    str(Path(tmp) / "none"))
            code, out = run_main(*args)
            self.assertEqual(code, 0)
            self.assertIn("skip keyframes", out)
            self.assertEqual(run_main(*args, "--strict")[0], 1)


if __name__ == "__main__":
    unittest.main()
