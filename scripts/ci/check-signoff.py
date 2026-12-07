#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
# Ported from Stratos scripts/ci/check-signoff.py
"""Sign-off (DCO) gate (CONTRIBUTING.md).

Fails when a non-merge commit in `<base>..<head>` has no `Signed-off-by:` line in its message.
Merge commits (more than one parent) are skipped. Needs only git and Python 3.

Usage: check-signoff.py <base-ref-or-sha> <head-ref-or-sha> [repo-root]
"""
import re
import subprocess
import sys
from pathlib import Path

SIGNOFF_RE = re.compile(r"^Signed-off-by:\s+\S.*<[^<>\s]+@[^<>\s]+>\s*$", re.MULTILINE)


def unsigned_commits(root: Path, base: str, head: str) -> list[str]:
    """Returns `<short sha> <subject>` for each non-merge commit in base..head without a sign-off."""
    shas = subprocess.run(["git", "rev-list", "--no-merges", f"{base}..{head}"], cwd=root,
                          capture_output=True, text=True, check=True).stdout.split()
    bad = []
    for sha in shas:
        message = subprocess.run(["git", "log", "-1", "--format=%B", sha], cwd=root,
                                 capture_output=True, text=True, check=True).stdout
        if not SIGNOFF_RE.search(message):
            subject = message.strip().splitlines()[0] if message.strip() else ""
            bad.append(f"{sha[:10]} {subject}")
    return bad


def main() -> int:
    if len(sys.argv) < 3:
        print(__doc__)
        return 2
    root = Path(sys.argv[3] if len(sys.argv) > 3 else ".").resolve()
    bad = unsigned_commits(root, sys.argv[1], sys.argv[2])
    for line in bad:
        print(f"ERROR: no Signed-off-by line: {line}")
    if bad:
        print("Sign off with `git commit -s` (or `git rebase --signoff` for existing commits). See CONTRIBUTING.md.")
        return 1
    print("OK: every commit is signed off.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
