#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for progress.py (E-05 progress table). Run: python3 -I scripts/ci/test_progress.py"""
import importlib.util
from pathlib import Path
import tempfile
import unittest

_spec = importlib.util.spec_from_file_location("progress", Path(__file__).with_name("progress.py"))
progress = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(progress)

COVERAGE = """# SME coverage matrix

## Containers

| Item | Used by | Status | Notes |
|------|---------|--------|-------|
| Matroska | J | `served` | probe |
| MPEG-TS | J | built | demux |
| x264 | J | called | gpl |
| AVI | J | planned | |
| VP9 | J | later | |
| TTML | J | no | not FFmpeg's job |

## Notes without a table

Text only.
"""

UPSTREAM = """# Upstream provenance

| Our file | Upstream | Source path(s) | Commit | Licence |
|---|---|---|---|---|
| a.rs | ffmpeg | `x.c` | 1 | LGPL |
| b.rs | ffmpeg | `y.c` | 1 | LGPL |
"""


class ProgressTests(unittest.TestCase):
    def test_coverage_counts_counts_statuses_per_section(self):
        sections = progress.coverage_counts(COVERAGE)
        self.assertEqual(
            dict(sections["Containers"]),
            {"served": 1, "built": 1, "called": 1, "planned": 1, "later": 1, "no": 1},
        )
        self.assertNotIn("Notes without a table", sections)

    def test_rejects_non_e19_status(self):
        bad = "## X\n\n| Item | Status |\n|------|--------|\n| A | own |\n"
        with self.assertRaises(ValueError):
            progress.coverage_counts(bad)

    def test_score_leaves_out_no_and_scores_only_served(self):
        total, pct = progress.score(progress.coverage_counts(COVERAGE)["Containers"])
        self.assertEqual(total, 5)
        self.assertAlmostEqual(pct, 20.0)

    def test_ported_files_counts_rows_without_header(self):
        self.assertEqual(progress.ported_files(UPSTREAM), 2)

    def test_check_fails_when_stale_and_passes_after_write(self):
        with tempfile.TemporaryDirectory() as tmp:
            root = Path(tmp)
            (root / "docs").mkdir()
            (root / "docs/COVERAGE.md").write_text(COVERAGE, encoding="utf-8")
            (root / "UPSTREAM.md").write_text(UPSTREAM, encoding="utf-8")
            self.assertEqual(progress.main(["--check", tmp]), 1)
            self.assertEqual(progress.main([tmp]), 0)
            self.assertEqual(progress.main(["--check", tmp]), 0)
            written = (root / "docs/PROGRESS.md").read_text(encoding="utf-8")
            self.assertIn("| Area | Rows | served | built | called | planned | later | no | Score |", written)
            self.assertIn("**20.0 %**", written)


if __name__ == "__main__":
    unittest.main()
