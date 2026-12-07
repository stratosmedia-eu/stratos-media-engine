#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
# Ported from Stratos scripts/ci/test_check_signoff.py
"""Tests for check-signoff.py. Run: python3 -I scripts/ci/test_check_signoff.py"""
import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

spec = importlib.util.spec_from_file_location("check_signoff", Path(__file__).with_name("check-signoff.py"))
cs = importlib.util.module_from_spec(spec)
spec.loader.exec_module(cs)

ENV = ["-c", "user.name=T", "-c", "user.email=t@example.com", "-c", "commit.gpgsign=false"]


def git(root: Path, *args: str) -> str:
    return subprocess.run(["git", *ENV, *args], cwd=root, check=True, capture_output=True, text=True).stdout.strip()


class CheckSignoffTests(unittest.TestCase):
    def setUp(self):
        self._tmp = tempfile.TemporaryDirectory()
        self.root = Path(self._tmp.name)
        git(self.root, "init", "-q", "-b", "main")
        self.commit("base", "base")
        self.base = git(self.root, "rev-parse", "HEAD")

    def tearDown(self):
        self._tmp.cleanup()

    def commit(self, name: str, message: str) -> None:
        (self.root / name).write_text(name, encoding="utf-8")
        git(self.root, "add", "-A")
        git(self.root, "commit", "-q", "-m", message)

    def test_signed_commit_passes(self):
        self.commit("a", "A: signed\n\nSigned-off-by: Test Person <t@example.com>")
        self.assertEqual(cs.unsigned_commits(self.root, self.base, "HEAD"), [])

    def test_unsigned_commit_fails(self):
        self.commit("a", "A: unsigned")
        bad = cs.unsigned_commits(self.root, self.base, "HEAD")
        self.assertEqual(len(bad), 1)
        self.assertIn("A: unsigned", bad[0])

    def test_only_unsigned_commits_are_reported(self):
        self.commit("a", "A: signed\n\nSigned-off-by: Test Person <t@example.com>")
        self.commit("b", "B: unsigned")
        bad = cs.unsigned_commits(self.root, self.base, "HEAD")
        self.assertEqual(len(bad), 1)
        self.assertIn("B: unsigned", bad[0])

    def test_merge_commit_is_skipped(self):
        git(self.root, "checkout", "-q", "-b", "side")
        self.commit("s", "S: side\n\nSigned-off-by: Test Person <t@example.com>")
        git(self.root, "checkout", "-q", "main")
        self.commit("m", "M: main\n\nSigned-off-by: Test Person <t@example.com>")
        git(self.root, "merge", "-q", "--no-ff", "-m", "Merge side (no sign-off)", "side")
        self.assertEqual(cs.unsigned_commits(self.root, self.base, "HEAD"), [])


if __name__ == "__main__":
    unittest.main()
