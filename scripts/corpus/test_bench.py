#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for bench.py that require no FFmpeg. Run: python3 -I scripts/corpus/test_bench.py"""
import contextlib
import importlib.util
import io
import os
import stat
import tempfile
import unittest
from unittest import mock
from pathlib import Path

HERE = Path(__file__).resolve().parent
_spec = importlib.util.spec_from_file_location("sme_corpus_bench", HERE / "bench.py")
bench = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(bench)


class EngineCommandTests(unittest.TestCase):
    def setUp(self):
        self.engine = bench.ReferenceFFmpegEngine("/usr/bin/ffmpeg", "/usr/bin/ffprobe")

    def test_probe_command_format(self):
        cmd = self.engine.build_probe_cmd(Path("sample.mp4"))
        self.assertEqual(cmd[0], "/usr/bin/ffprobe")
        self.assertIn("-print_format", cmd)
        self.assertIn("json", cmd)
        self.assertIn("-show_streams", cmd)
        self.assertIn("-show_chapters", cmd)
        self.assertIn("-show_format", cmd)
        self.assertEqual(cmd[-1], "sample.mp4")

    def test_remux_command_format(self):
        cmd = self.engine.build_remux_cmd(Path("sample.mkv"), Path("/tmp/hls_out"))
        self.assertEqual(cmd[0], "/usr/bin/ffmpeg")
        self.assertIn("-f", cmd)
        self.assertIn("hls", cmd)
        self.assertIn("-hls_segment_type", cmd)
        self.assertIn("fmp4", cmd)
        self.assertIn("/tmp/hls_out/master.m3u8", cmd)

    def test_restart_command_format(self):
        cmd = self.engine.build_restart_cmd(Path("sample.mkv"), Path("/tmp/hls_out"), 2.5)
        self.assertEqual(cmd[0], "/usr/bin/ffmpeg")
        self.assertIn("-ss", cmd)
        self.assertIn("2.5", cmd)
        self.assertIn("-start_number", cmd)
        self.assertIn("1", cmd)


class MarkdownFormattingTests(unittest.TestCase):
    def test_format_markdown_report(self):
        fake_results = {
            "engine": "reference-ffmpeg-8.1.3-2",
            "engine_version": "ffmpeg version 8.1.3-Jellyfin",
            "load_average_before": "load average: 0.50, 0.60, 0.70",
            "load_average_after": "load average: 0.55, 0.62, 0.71",
            "measured_runs": 10,
            "cases": {
                "matroska": {
                    "probe": {"time_median_ms": 12.5, "time_min_ms": 10.0, "time_max_ms": 15.0, "peak_rss_kb": 12000},
                    "remux": {"ttfs_median_ms": 18.0, "ttfs_min_ms": 15.0, "ttfs_max_ms": 22.0,
                              "total_median_ms": 30.0, "total_min_ms": 25.0, "total_max_ms": 35.0, "peak_rss_kb": 18000},
                    "restart_at_offset": {"ttfs_median_ms": 16.0, "ttfs_min_ms": 14.0, "ttfs_max_ms": 20.0,
                                          "total_median_ms": 28.0, "total_min_ms": 24.0, "total_max_ms": 32.0, "peak_rss_kb": 18000},
                }
            }
        }
        md = bench.format_markdown_report(fake_results)
        self.assertIn("### Baseline Benchmark: reference-ffmpeg-8.1.3-2", md)
        self.assertIn("| **matroska** | Probe | 12.5 | 10.0 | 15.0 | 12000 |", md)
        self.assertIn("| **matroska** | HLS fMP4 Remux (TTFS) | 18.0 | 15.0 | 22.0 | 18000 |", md)

    def test_high_load_annotation(self):
        fake_results = {
            "engine": "reference-ffmpeg-8.1.3-2",
            "engine_version": "ffmpeg version 8.1.3-Jellyfin",
            "load_average_before": "load average: 15.20, 10.50, 8.20",
            "load_average_after": "load average: 14.80, 10.30, 8.10",
            "measured_runs": 10,
            "cases": {
                "mp4": {
                    "probe": {"time_median_ms": 20.0, "time_min_ms": 18.0, "time_max_ms": 25.0, "peak_rss_kb": 15000},
                    "remux": {"ttfs_median_ms": 30.0, "ttfs_min_ms": 25.0, "ttfs_max_ms": 40.0,
                              "total_median_ms": 50.0, "total_min_ms": 45.0, "total_max_ms": 60.0, "peak_rss_kb": 20000},
                    "restart_at_offset": {"ttfs_median_ms": 28.0, "ttfs_min_ms": 24.0, "ttfs_max_ms": 35.0,
                                          "total_median_ms": 48.0, "total_min_ms": 42.0, "total_max_ms": 55.0, "peak_rss_kb": 20000},
                }
            }
        }
        md = bench.format_markdown_report(fake_results)
        self.assertIn("System load average was > 1.0 during measurements", md)


class EngineTableTests(unittest.TestCase):
    def run_main(self, *args):
        out, err = io.StringIO(), io.StringIO()
        with contextlib.redirect_stdout(out), contextlib.redirect_stderr(err):
            code = bench.main(list(args))
        return code, out.getvalue(), err.getvalue()

    def test_engines_table_has_reference_and_sme_with_result_files(self):
        self.assertEqual(set(bench.ENGINES), {"reference", "sme"})
        self.assertEqual(bench.ENGINES["sme"]["result_file"], "baseline_sme.json")
        self.assertNotEqual(bench.ENGINES["reference"]["result_file"], bench.ENGINES["sme"]["result_file"])

    def test_sme_engine_starts_every_command_through_sme(self):
        engine = bench.SmeEngine("/opt/sme")
        self.assertEqual(engine.name, "sme")
        for cmd in (engine.build_probe_cmd(Path("a.mkv")), engine.build_remux_cmd(Path("a.mkv"), Path("/o")),
                    engine.build_restart_cmd(Path("a.mkv"), Path("/o"), 1.5)):
            self.assertEqual(cmd[0], "/opt/sme")

    def test_find_sme_explicit_executable_is_found_and_missing_is_none(self):
        with tempfile.TemporaryDirectory() as tmp:
            binary = Path(tmp) / "sme"
            binary.write_text("#!/bin/sh\n", encoding="utf-8")
            binary.chmod(binary.stat().st_mode | stat.S_IXUSR)
            self.assertEqual(bench.find_sme(str(binary)), str(binary))
            with mock.patch.object(bench, "REPO", Path(tmp)), mock.patch.dict(os.environ, {}, clear=False):
                os.environ.pop("SME_BIN", None)
                self.assertIsNone(bench.find_sme(str(Path(tmp) / "none")))

    def test_main_engine_sme_missing_is_skipped_with_exit_0(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(bench, "REPO", Path(tmp)), \
                mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("SME_BIN", None)
            code, out, _ = self.run_main("--engine", "sme", "--out", str(Path(tmp) / "out"))
            self.assertEqual(code, 0)
            self.assertIn("skipped: engine 'sme' not found", out)
            self.assertFalse((Path(tmp) / "out").exists())

    def test_main_engine_all_with_nothing_present_skips_both(self):
        with tempfile.TemporaryDirectory() as tmp, mock.patch.object(bench, "REPO", Path(tmp)), \
                mock.patch.dict(os.environ, {}, clear=False):
            os.environ.pop("SME_BIN", None)
            code, out, _ = self.run_main("--engine", "all", "--ffmpeg", "/nonexistent/ffmpeg")
            self.assertEqual(code, 0)
            self.assertIn("skipped: engine 'reference' not found", out)
            self.assertIn("skipped: engine 'sme' not found", out)
            self.assertIn("nothing benchmarked", out)

    def test_main_engine_reference_missing_ffmpeg_is_an_error(self):
        code, _, err = self.run_main("--ffmpeg", "/nonexistent/ffmpeg")
        self.assertEqual(code, 2)
        self.assertIn("ffmpeg not found", err)


if __name__ == "__main__":
    unittest.main()
