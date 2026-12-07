#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Header and provenance gate (E-01, code-style.md "Licence headers", the project rules on upstream code).

Adapted from Stratos's scripts/ci/check-headers.py. Checks every git-tracked text file:

  1. The SPDX line comes first (after a `#!` line or an `<?xml` declaration), and a `Copyright (c)` line follows
     within the first few lines.
  2. The SPDX id is LGPL-2.1-or-later. GPL-2.0-or-later and GPL-3.0-or-later are allowed only in the GPL build
     (GPL_BUILD_PREFIXES). A file derived from upstream code may keep a permissive upstream id (MIT, BSD, ISC).
  3. Every `Derived from: <upstream folder>/<path> @ <commit>` line has a row in UPSTREAM.md for that file naming
     the same source paths and commit, the commit matches the pin in upstream/README.md, and the folder is one we may
     copy from (never `jellyfin`: its command lines are studied, its GPL code is not copied).
  4. Every UPSTREAM.md row points at an existing file that carries a matching `Derived from:` header.

Needs nothing but git and Python 3; no build.

Usage: check-headers.py [repo-root]
"""
import re
import subprocess
import sys
from pathlib import Path

LGPL = "LGPL-2.1-or-later"
GPL_IDS = {"GPL-2.0-or-later", "GPL-3.0-or-later"}
PERMISSIVE_DERIVED_IDS = {"MIT", "BSD-2-Clause", "BSD-3-Clause", "ISC"}
# The GPL build (E-01): code that is only compiled when GPL parts are enabled lives under these folders.
GPL_BUILD_PREFIXES = ("crates/gpl/",)
# Upstream folders that may be read but never copied from (upstream/README.md, "Use" column).
NO_COPY_SOURCES = {"jellyfin"}

# Extensions and file names that must carry a header.
CHECKED_SUFFIXES = {
    ".cs", ".rs", ".h", ".c", ".py", ".sh", ".toml", ".yml", ".yaml", ".json", ".md",
    ".csproj", ".props", ".targets", ".slnx", ".xml",
}
CHECKED_NAMES = {".gitignore", ".backupignore", ".editorconfig", ".gitattributes"}
# Files that cannot or must not carry our header.
SKIP_FILES = {"LICENSE", "Cargo.lock"}
# corpus/golden/ holds generated test data (JSON, playlists, stderr captures) that cannot carry a comment; its
# README.md states the licence (LGPL-2.1-or-later, generated from our synthetic media and the reference FFmpeg).
SKIP_PREFIXES = ("LICENSES/", "corpus/golden/")

COMMENT = r"(?://|--|#|<!--)"
END = r"(?:\s*-->)?\s*$"
SPDX_RE = re.compile(rf"^{COMMENT}\s*SPDX-License-Identifier:\s*(\S+?){END}")
COPYRIGHT_RE = re.compile(rf"^{COMMENT}\s*Copyright \(c\)\s+\S")
DERIVED_RE = re.compile(rf"^{COMMENT}\s*Derived from:\s*(\S+?)/(\S+)\s+@\s+([0-9a-f]{{7,40}}){END}")
DERIVED_START_RE = re.compile(rf"^{COMMENT}\s*Derived from:")
HEADER_LINES = 24  # lines scanned for copyright / Derived from (a port keeps every upstream copyright line and names
#                    each source file, e.g. crates/sme-media/src/h264_sps.rs: 8 sources, 18 header lines)


def tracked_files(root: Path) -> list[str]:
    out = subprocess.run(["git", "ls-files", "-z"], cwd=root, capture_output=True, text=True, check=True).stdout
    return [p for p in out.split("\0") if p]


def is_checked(rel: str) -> bool:
    name = rel.rsplit("/", 1)[-1]
    if (name in SKIP_FILES or rel.startswith(SKIP_PREFIXES)) and rel != "corpus/golden/README.md":
        return False
    return name in CHECKED_NAMES or Path(name).suffix in CHECKED_SUFFIXES


def first_spdx_index(lines: list[str]) -> int:
    """Index of the line that must hold SPDX: 0, or 1 after a shebang or an XML declaration."""
    return 1 if lines and (lines[0].startswith("#!") or lines[0].startswith("<?xml")) else 0


def expand_braces(text: str) -> list[str]:
    """`a/{B,C}.rs` -> ['a/B.rs', 'a/C.rs'] (one level)."""
    m = re.search(r"\{([^{}]*)\}", text)
    if not m:
        return [text]
    return [r for alt in m.group(1).split(",") for r in expand_braces(text[:m.start()] + alt.strip() + text[m.end():])]


def parse_pins(readme: Path) -> dict[str, str]:
    """upstream/README.md table: folder -> pinned commit."""
    pins = {}
    for line in readme.read_text(encoding="utf-8").splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if len(cells) >= 3 and re.fullmatch(r"`[^`]+`", cells[0]) and re.fullmatch(r"`[0-9a-f]{7,40}`", cells[2]):
            pins[cells[0].strip("`")] = cells[2].strip("`")
    return pins


def parse_upstream_md(path: Path) -> tuple[dict[str, dict], list[str]]:
    """UPSTREAM.md rows: our path -> {folder, paths, commit}. Second value: malformed rows."""
    rows, problems = {}, []
    for line in path.read_text(encoding="utf-8").splitlines():
        cells = [c.strip() for c in line.strip().strip("|").split("|")]
        if not line.startswith("|") or len(cells) < 4 or not cells[0].startswith("`"):
            continue
        ours = cells[0].strip("`")
        commit = re.fullmatch(r"`([0-9a-f]{7,40})`", cells[3])
        if not commit:
            problems.append(f"UPSTREAM.md row for {ours}: commit column is not a `hash`")
            continue
        sources = [t for t in re.findall(r"`([^`]+)`", cells[2]) if "/" in t]
        paths = {p for t in sources for p in expand_braces(t)}
        if ours in rows:
            problems.append(f"UPSTREAM.md lists {ours} twice")
        rows[ours] = {"folder": cells[1].split("/")[-1], "paths": paths, "commit": commit.group(1)}
    return rows, problems


def commits_match(a: str, b: str) -> bool:
    return a.startswith(b) or b.startswith(a)


def check(root: Path) -> list[str]:
    errors: list[str] = []
    pins = parse_pins(root / "upstream" / "README.md")
    rows, problems = parse_upstream_md(root / "UPSTREAM.md")
    errors += problems
    derived_files: dict[str, dict] = {}

    for rel in tracked_files(root):
        if not is_checked(rel):
            continue
        path = root / rel
        if not path.is_file():
            continue
        lines = path.read_text(encoding="utf-8-sig", errors="replace").splitlines()[:HEADER_LINES]
        start = first_spdx_index(lines)
        in_gpl_build = rel.startswith(GPL_BUILD_PREFIXES)

        derived = [m.groups() for m in map(DERIVED_RE.match, lines) if m]
        for line in lines:
            if DERIVED_START_RE.match(line) and not DERIVED_RE.match(line):
                errors.append(f"{rel}: malformed 'Derived from:' line (one source per line: "
                              "'Derived from: <folder>/<path> @ <commit>')")
        spdx = SPDX_RE.match(lines[start]) if len(lines) > start else None
        if not spdx:
            errors.append(f"{rel}: line {start + 1} is not an SPDX-License-Identifier comment")
        else:
            spdx_id = spdx.group(1)
            if spdx_id in GPL_IDS and not in_gpl_build:
                errors.append(f"{rel}: {spdx_id} outside the GPL build ({', '.join(GPL_BUILD_PREFIXES)}); "
                              f"the core is {LGPL}")
            elif spdx_id in PERMISSIVE_DERIVED_IDS and not derived:
                errors.append(f"{rel}: {spdx_id} is only for files derived from upstream code; ours are {LGPL}")
            elif spdx_id != LGPL and spdx_id not in GPL_IDS | PERMISSIVE_DERIVED_IDS:
                errors.append(f"{rel}: SPDX id '{spdx_id}' is not allowed ({LGPL}; GPL ids only in the GPL build)")
        if not any(COPYRIGHT_RE.match(line) for line in lines[start + 1:]):
            errors.append(f"{rel}: no 'Copyright (c)' line after the SPDX line")

        if derived:
            derived_files[rel] = {"sources": {(f, p) for f, p, _ in derived}, "commits": {c for _, _, c in derived}}
            for folder, _, commit in derived:
                pin = pins.get(folder)
                if folder in NO_COPY_SOURCES:
                    errors.append(f"{rel}: 'Derived from: {folder}/...': {folder} may be read, never copied")
                elif pin is None:
                    errors.append(f"{rel}: 'Derived from: {folder}/...' names a folder not in upstream/README.md")
                elif not commits_match(pin, commit):
                    errors.append(f"{rel}: derived commit {commit} differs from the pin {pin} for {folder}")

    for rel, info in derived_files.items():
        row = rows.get(rel)
        if row is None:
            errors.append(f"{rel}: has 'Derived from:' but no row in UPSTREAM.md")
            continue
        header_paths = {p for _, p in info["sources"]}
        if {f for f, _ in info["sources"]} != {row["folder"]}:
            errors.append(f"{rel}: header names a different upstream repo than UPSTREAM.md ({row['folder']})")
        if header_paths != row["paths"]:
            diff = sorted(header_paths ^ row["paths"])
            errors.append(f"{rel}: source paths differ between header and UPSTREAM.md: {', '.join(diff)}")
        if not all(commits_match(row["commit"], c) for c in info["commits"]):
            errors.append(f"{rel}: commit in header differs from UPSTREAM.md ({row['commit']})")

    for ours in rows:
        if ours not in derived_files:
            exists = (root / ours).is_file()
            errors.append(f"UPSTREAM.md row {ours}: " + ("file has no 'Derived from:' header" if exists
                                                          else "file does not exist"))
    return errors


def main() -> int:
    root = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    errors = check(root)
    for e in errors:
        print(f"ERROR: {e}")
    print(f"check-headers: {'FAILED, ' + str(len(errors)) + ' problem(s)' if errors else 'OK'}")
    return 1 if errors else 0


if __name__ == "__main__":
    sys.exit(main())
