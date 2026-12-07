#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests of scripts/ci/fuzz-run.py (CI-04): the time split, the refusal rules, the log parsing and the summary."""
import importlib.util
import os
import unittest
from pathlib import Path

HERE = Path(__file__).resolve().parent
spec = importlib.util.spec_from_file_location("fuzz_run", HERE / "fuzz-run.py")
fuzz_run = importlib.util.module_from_spec(spec)
spec.loader.exec_module(fuzz_run)


class PlanTests(unittest.TestCase):
    def test_targets_lists_every_bin_of_fuzz_cargo_toml(self):
        names = fuzz_run.targets()
        self.assertGreaterEqual(len(names), 100)
        self.assertEqual(len(names), len(set(names)))
        self.assertIn("mp4_boxes", names)
        for name in names:
            self.assertTrue((fuzz_run.FUZZ / "fuzz_targets" / f"{name}.rs").is_file(), name)

    def test_seconds_per_target_splits_the_budget(self):
        self.assertEqual(fuzz_run.seconds_per_target(100, None, 8.0), 288)
        self.assertEqual(fuzz_run.seconds_per_target(100, 30, 8.0), 30)

    def test_seconds_per_target_never_goes_below_the_minimum(self):
        self.assertEqual(fuzz_run.seconds_per_target(100000, None, 8.0), fuzz_run.MIN_SECONDS)


class RefusalTests(unittest.TestCase):
    def test_refusal_on_high_load(self):
        self.assertIn("load", fuzz_run.refusal(4.0, 9.5, []))

    def test_refusal_on_another_build(self):
        self.assertIn("another build", fuzz_run.refusal(4.0, 0.5, ["cargo (123)"]))

    def test_no_refusal_when_quiet(self):
        self.assertIsNone(fuzz_run.refusal(4.0, 0.5, []))

    def test_busy_processes_never_lists_the_caller(self):
        self.assertFalse([p for p in fuzz_run.busy_processes(os.getpid()) if p.endswith(f"({os.getpid()})")])


class OutputTests(unittest.TestCase):
    def test_parse_runs_reads_the_last_done_line(self):
        log = "#2\tINITED\nDone 1500 runs in 3 second(s)\nDone 4096 runs in 10 second(s)\n"
        self.assertEqual(fuzz_run.parse_runs(log), 4096)

    def test_parse_runs_without_a_done_line_is_none(self):
        self.assertIsNone(fuzz_run.parse_runs("==1==ERROR: libFuzzer: deadly signal"))

    def test_summary_names_crashing_targets(self):
        rows = [{"target": "a", "seconds": 10, "runs": 5, "new_corpus": 2, "crashes": [], "exit": 0},
                {"target": "b", "seconds": 10, "runs": None, "new_corpus": 0, "crashes": ["crash-1.min"], "exit": 77}]
        text = fuzz_run.summary(rows, 10, "2026-11-19T2000Z")
        self.assertIn("| a | 5 | 2 | 0 | 10 | 0 |", text)
        self.assertIn("| b | - | 0 | crash-1.min | 10 | 77 |", text)
        self.assertIn("Crashes, hangs or failed runs: b.", text)

    def test_main_list_runs_nothing_and_exits_zero(self):
        self.assertEqual(fuzz_run.main(["--list", "--only", "mp4_boxes"]), 0)

    def test_main_unknown_target_is_refused(self):
        self.assertEqual(fuzz_run.main(["--list", "--only", "no_such_target"]), 2)


if __name__ == "__main__":
    unittest.main()
