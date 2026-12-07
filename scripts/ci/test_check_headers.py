#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for check-headers.py. Run: python3 -I scripts/ci/test_check_headers.py"""
import importlib.util
import subprocess
import tempfile
import unittest
from pathlib import Path

_spec = importlib.util.spec_from_file_location("check_headers", Path(__file__).with_name("check-headers.py"))
check_headers = importlib.util.module_from_spec(_spec)
_spec.loader.exec_module(check_headers)

HEADER = "// SPDX-License-Identifier: {id}\n// Copyright (c) Stratos Contributors. See LICENSE in the project root.\n"
PIN = "0123456789abcdef0123456789abcdef01234567"
README = f"| Folder | Source | Commit | License |\n|---|---|---|---|\n| `ffmpeg` | x | `{PIN}` | LGPL |\n" \
         f"| `jellyfin` | x | `{PIN}` | GPL |\n"
UPSTREAM_EMPTY = "| Our file | Upstream | Source path | Commit | License |\n|---|---|---|---|---|\n"


class CheckHeadersTests(unittest.TestCase):
    def repo(self, files: dict[str, str], upstream_md: str = UPSTREAM_EMPTY) -> Path:
        root = Path(tempfile.mkdtemp())
        files = {"upstream/README.md": "<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->\n"
                                       "<!-- Copyright (c) Stratos Contributors. -->\n" + README,
                 "UPSTREAM.md": "<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->\n"
                                "<!-- Copyright (c) Stratos Contributors. -->\n" + upstream_md, **files}
        for rel, text in files.items():
            (root / rel).parent.mkdir(parents=True, exist_ok=True)
            (root / rel).write_text(text, encoding="utf-8")
        subprocess.run(["git", "init", "-q"], cwd=root, check=True)
        subprocess.run(["git", "add", "-A"], cwd=root, check=True)
        return root

    def test_lgpl_file_passes(self):
        self.assertEqual(check_headers.check(self.repo({"crates/a/src/lib.rs": HEADER.format(id="LGPL-2.1-or-later")})), [])

    def test_shebang_then_header_passes(self):
        text = "#!/usr/bin/env bash\n# SPDX-License-Identifier: LGPL-2.1-or-later\n# Copyright (c) Stratos.\n"
        self.assertEqual(check_headers.check(self.repo({"scripts/x.sh": text})), [])

    def test_missing_header_fails(self):
        errors = check_headers.check(self.repo({"src/A.cs": "namespace A;\n"}))
        self.assertTrue(any("not an SPDX" in e for e in errors), errors)

    def test_gpl_outside_gpl_build_fails(self):
        errors = check_headers.check(self.repo({"crates/a/src/lib.rs": HEADER.format(id="GPL-2.0-or-later")}))
        self.assertTrue(any("outside the GPL build" in e for e in errors), errors)

    def test_gpl_inside_gpl_build_passes(self):
        self.assertEqual(check_headers.check(self.repo({"crates/gpl/x/src/lib.rs": HEADER.format(id="GPL-3.0-or-later")})), [])

    def test_derived_with_row_passes(self):
        text = HEADER.format(id="LGPL-2.1-or-later") + f"// Derived from: ffmpeg/libavformat/matroska.c @ {PIN[:12]}\n"
        row = UPSTREAM_EMPTY + f"| `crates/a/src/mkv.rs` | ffmpeg | `libavformat/matroska.c` | `{PIN[:12]}` | LGPL |\n"
        self.assertEqual(check_headers.check(self.repo({"crates/a/src/mkv.rs": text}, row)), [])

    def test_derived_without_row_fails(self):
        text = HEADER.format(id="LGPL-2.1-or-later") + f"// Derived from: ffmpeg/libavformat/matroska.c @ {PIN[:12]}\n"
        errors = check_headers.check(self.repo({"crates/a/src/mkv.rs": text}))
        self.assertTrue(any("no row in UPSTREAM.md" in e for e in errors), errors)

    def test_derived_from_jellyfin_fails(self):
        text = HEADER.format(id="LGPL-2.1-or-later") + f"// Derived from: jellyfin/EncodingHelper.cs @ {PIN[:12]}\n"
        row = UPSTREAM_EMPTY + f"| `src/E.cs` | jellyfin | `jellyfin/EncodingHelper.cs` | `{PIN[:12]}` | GPL |\n"
        errors = check_headers.check(self.repo({"src/E.cs": text}, row))
        self.assertTrue(any("never copied" in e for e in errors), errors)

    def test_permissive_id_without_derived_fails(self):
        errors = check_headers.check(self.repo({"src/A.cs": HEADER.format(id="MIT")}))
        self.assertTrue(any("only for files derived" in e for e in errors), errors)


if __name__ == "__main__":
    unittest.main()
