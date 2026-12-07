#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
# Ported from Stratos scripts/ci/check-licenses.py
"""Licence gate (CI-01, DECISIONS.md E-01).

Checks the licence of every NuGet package (direct and transitive) of every project under
src/ and tests/, against the policy of the folder the project lives in:

  shipped (src/)   -> E-01 allow-list: MIT, BSD-2/3-Clause, ISC, Zlib, Unicode-3.0, MPL-2.0, LGPL-2.1+
                      (build tools allowed Apache-2.0 via license-overrides.json)
  tests   (tests/) -> also Apache-2.0

Needs a prior `dotnet restore` (it reads obj/project.assets.json via `dotnet list package`) and the NuGet
global-packages folder (it reads each package's .nuspec). Packages whose licence cannot be determined, or
that are not allowed, fail the gate unless scripts/ci/license-overrides.json lists them ("packages": verified
licence with evidence; "build_tools": build tools allowed Apache-2.0; "unreviewed": passes with a warning
until reviewed).

Usage: check-licenses.py [repo-root]
"""
import json
import os
import re
import subprocess
import sys
import xml.etree.ElementTree as ET
from pathlib import Path

CORE_ALLOWED = {
    "MIT",
    "BSD-2-Clause",
    "BSD-3-Clause",
    "ISC",
    "Zlib",
    "Unicode-3.0",
    "MPL-2.0",
    "LGPL-2.1",
    "LGPL-2.1-only",
    "LGPL-2.1-or-later",
    "LGPL-3.0-only",
    "LGPL-3.0-or-later",
}
TEST_ALLOWED = CORE_ALLOWED | {"Apache-2.0"}
BUILD_ALLOWED = CORE_ALLOWED | {"Apache-2.0"}

POLICY = {
    "src": ("shipped", CORE_ALLOWED),
    "tests": ("tests", TEST_ALLOWED),
}

# Old-style <licenseUrl> values that map to an SPDX id (lower-cased, scheme and trailing slash stripped).
URL_MAP = {
    "licenses.nuget.org/mit": "MIT",
    "opensource.org/licenses/mit": "MIT",
    "opensource.org/licenses/mit-license.php": "MIT",
    "licenses.nuget.org/apache-2.0": "Apache-2.0",
    "www.apache.org/licenses/license-2.0": "Apache-2.0",
    "www.apache.org/licenses/license-2.0.html": "Apache-2.0",
    "www.apache.org/licenses/license-2.0.txt": "Apache-2.0",
    "opensource.org/licenses/apache-2.0": "Apache-2.0",
    "opensource.org/licenses/bsd-3-clause": "BSD-3-Clause",
    "licenses.nuget.org/bsd-3-clause": "BSD-3-Clause",
    "opensource.org/licenses/bsd-2-clause": "BSD-2-Clause",
    "licenses.nuget.org/bsd-2-clause": "BSD-2-Clause",
    "licenses.nuget.org/isc": "ISC",
    "licenses.nuget.org/zlib": "Zlib",
    "licenses.nuget.org/mpl-2.0": "MPL-2.0",
    "licenses.nuget.org/lgpl-2.1-or-later": "LGPL-2.1-or-later",
    "licenses.nuget.org/lgpl-2.1-only": "LGPL-2.1-only",
    "licenses.nuget.org/unicode-3.0": "Unicode-3.0",
}


def nuget_root() -> Path:
    out = subprocess.run(["dotnet", "nuget", "locals", "global-packages", "-l"],
                         capture_output=True, text=True, check=True).stdout
    return Path(out.split("global-packages:", 1)[1].strip())


def load_overrides(path: Path) -> dict:
    if not path.exists():
        return {}
    content = path.read_text(encoding="utf-8")
    content = re.sub(r"^\s*//.*$", "", content, flags=re.MULTILINE)
    return json.loads(content)


def read_license(nuspec: Path) -> str | None:
    """Returns an SPDX expression, or None when it cannot be determined."""
    try:
        root = ET.parse(nuspec).getroot()
    except Exception:
        return None
    meta = next((e for e in root if e.tag.endswith("metadata")), None)
    if meta is None:
        return None
    for el in meta:
        tag = el.tag.split("}")[-1]
        if tag == "license" and el.get("type") == "expression" and el.text:
            return el.text.strip()
    for el in meta:
        tag = el.tag.split("}")[-1]
        if tag == "licenseUrl" and el.text:
            url = re.sub(r"^https?://", "", el.text.strip().lower()).rstrip("/")
            if url in URL_MAP:
                return URL_MAP[url]
    return None


def expression_ok(expr: str, allowed: set[str]) -> bool:
    """Evaluates an SPDX expression: OR = any branch allowed, AND = all, WITH exceptions are not accepted."""
    tokens = re.findall(r"\(|\)|[^\s()]+", expr)
    pos = 0

    def parse_or() -> bool:
        nonlocal pos
        result = parse_and()
        while pos < len(tokens) and tokens[pos].upper() == "OR":
            pos += 1
            result = parse_and() or result
        return result

    def parse_and() -> bool:
        nonlocal pos
        result = parse_atom()
        while pos < len(tokens) and tokens[pos].upper() == "AND":
            pos += 1
            result = parse_atom() and result
        return result

    def parse_atom() -> bool:
        nonlocal pos
        tok = tokens[pos]
        pos += 1
        if tok == "(":
            result = parse_or()
            pos += 1  # ')'
            return result
        if pos < len(tokens) and tokens[pos].upper() == "WITH":
            pos += 2
            return False
        return (
            tok.rstrip("+") in allowed
            or (tok.endswith("+") and tok.rstrip("+") in allowed)
            or (tok + "-or-later" in allowed)
        )

    try:
        return parse_or()
    except IndexError:
        return False


def packages_of(project: Path) -> set[tuple[str, str]]:
    out = subprocess.run(
        ["dotnet", "list", str(project), "package", "--include-transitive", "--format", "json"],
        capture_output=True, text=True)
    if out.returncode != 0:
        sys.exit(f"dotnet list package failed for {project}:\n{out.stdout}\n{out.stderr}")
    found: set[tuple[str, str]] = set()
    for proj in json.loads(out.stdout).get("projects", []):
        for fw in proj.get("frameworks", []):
            for key in ("topLevelPackages", "transitivePackages"):
                for pkg in fw.get(key, []):
                    found.add((pkg["id"], pkg["resolvedVersion"]))
    return found


def check_repository(repo: Path, cache: Path | None = None,
                     packages_provider=packages_of) -> tuple[int, set[str], list[str]]:
    overrides_file = repo / "scripts" / "ci" / "license-overrides.json"
    config = load_overrides(overrides_file)
    overrides = config.get("packages", {})
    build_tools = config.get("build_tools", {})
    unreviewed = config.get("unreviewed", {})
    warnings: set[str] = set()
    failures: list[str] = []
    if cache is None:
        cache = nuget_root()
    checked = 0

    for folder, (policy, allowed_set) in POLICY.items():
        base_dir = repo / folder
        if not base_dir.exists():
            continue
        for project in sorted(base_dir.rglob("*.csproj")):
            rel = project.relative_to(repo).as_posix()
            for pkg_id, version in sorted(packages_provider(project)):
                checked += 1
                is_build = pkg_id in build_tools
                policy_name, allowed = ("build tool", BUILD_ALLOWED) if is_build else (policy, allowed_set)

                nuspec = cache / pkg_id.lower() / version.lower() / f"{pkg_id.lower()}.nuspec"
                if pkg_id in overrides:
                    entry = overrides[pkg_id]
                    expr = entry["license"] if isinstance(entry, dict) else str(entry)
                elif is_build and isinstance(build_tools[pkg_id], dict) and "license" in build_tools[pkg_id]:
                    expr = build_tools[pkg_id]["license"]
                elif nuspec.exists():
                    expr = read_license(nuspec)
                elif is_build:
                    # Build tool registered in overrides but nuspec not cached
                    expr = build_tools[pkg_id] if isinstance(build_tools[pkg_id], str) else None
                else:
                    failures.append(f"{rel}: {pkg_id} {version}: not in the NuGet cache (restore first)")
                    continue

                if expr is None and pkg_id in unreviewed:
                    warnings.add(f"{rel}: {pkg_id} {version}: unreviewed licence: {unreviewed[pkg_id]}")
                elif expr is None:
                    failures.append(f"{rel}: {pkg_id} {version}: licence unknown "
                                    f"(add it to scripts/ci/license-overrides.json with a reason)")
                elif not expression_ok(expr, allowed):
                    failures.append(f"{rel}: {pkg_id} {version}: '{expr}' is not allowed for {policy_name} projects")

    return checked, warnings, failures


def main() -> int:
    repo = Path(sys.argv[1] if len(sys.argv) > 1 else ".").resolve()
    checked, warnings, failures = check_repository(repo)
    print(f"Checked {checked} package references across projects.")
    for line in sorted(warnings):
        print(f"::warning::{line}" if os.environ.get("GITHUB_ACTIONS") else f"WARN {line}")
    for line in sorted(set(failures)):
        print(f"::error::{line}" if os.environ.get("GITHUB_ACTIONS") else f"FAIL {line}")
    return 1 if failures else 0


if __name__ == "__main__":
    sys.exit(main())
