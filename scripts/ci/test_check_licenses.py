#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
# Ported from Stratos scripts/ci/check-licenses.py
"""Unit tests for check-licenses.py (CI-01)."""

import importlib.util
import tempfile
import unittest
from pathlib import Path

# Load check-licenses.py from the same directory
_SCRIPT = Path(__file__).resolve().parent / "check-licenses.py"
_SPEC = importlib.util.spec_from_file_location("check_licenses", _SCRIPT)
check_licenses = importlib.util.module_from_spec(_SPEC)
_SPEC.loader.exec_module(check_licenses)


class TestExpressionOk(unittest.TestCase):
    def test_core_allowed_single_licenses(self):
        for lic in ["MIT", "BSD-2-Clause", "BSD-3-Clause", "ISC", "Zlib", "Unicode-3.0", "MPL-2.0",
                    "LGPL-2.1", "LGPL-2.1-only", "LGPL-2.1-or-later", "LGPL-3.0-only", "LGPL-3.0-or-later"]:
            self.assertTrue(check_licenses.expression_ok(lic, check_licenses.CORE_ALLOWED),
                            f"{lic} should be allowed in CORE_ALLOWED")

    def test_apache_disallowed_in_core(self):
        self.assertFalse(check_licenses.expression_ok("Apache-2.0", check_licenses.CORE_ALLOWED),
                         "Apache-2.0 alone must not be allowed in CORE_ALLOWED")

    def test_apache_allowed_in_tests_and_build(self):
        self.assertTrue(check_licenses.expression_ok("Apache-2.0", check_licenses.TEST_ALLOWED),
                        "Apache-2.0 must be allowed in TEST_ALLOWED")
        self.assertTrue(check_licenses.expression_ok("Apache-2.0", check_licenses.BUILD_ALLOWED),
                        "Apache-2.0 must be allowed in BUILD_ALLOWED")

    def test_dual_license_mit_or_apache(self):
        self.assertTrue(check_licenses.expression_ok("MIT OR Apache-2.0", check_licenses.CORE_ALLOWED),
                        "MIT OR Apache-2.0 must be accepted in core (taken as MIT)")
        self.assertTrue(check_licenses.expression_ok("Apache-2.0 OR MIT", check_licenses.CORE_ALLOWED),
                        "Apache-2.0 OR MIT must be accepted in core (taken as MIT)")

    def test_combined_license_and(self):
        self.assertFalse(check_licenses.expression_ok("MIT AND Apache-2.0", check_licenses.CORE_ALLOWED),
                         "MIT AND Apache-2.0 requires both licenses, must be rejected in core")
        self.assertTrue(check_licenses.expression_ok("MIT AND BSD-3-Clause", check_licenses.CORE_ALLOWED),
                        "MIT AND BSD-3-Clause should be accepted in core")

    def test_gpl_disallowed(self):
        self.assertFalse(check_licenses.expression_ok("GPL-3.0-only", check_licenses.CORE_ALLOWED))
        self.assertFalse(check_licenses.expression_ok("GPL-3.0-only", check_licenses.TEST_ALLOWED))
        self.assertFalse(check_licenses.expression_ok("AGPL-3.0-only", check_licenses.CORE_ALLOWED))

    def test_with_exception_rejected(self):
        self.assertFalse(check_licenses.expression_ok("Apache-2.0 WITH LLVM-exception", check_licenses.TEST_ALLOWED),
                         "WITH exceptions must not be accepted")

    def test_nested_parentheses(self):
        self.assertTrue(check_licenses.expression_ok("(MIT OR Apache-2.0) AND (BSD-2-Clause OR GPL-3.0)",
                                                     check_licenses.CORE_ALLOWED))
        self.assertFalse(check_licenses.expression_ok("(MIT AND Apache-2.0) OR (GPL-3.0)",
                                                      check_licenses.CORE_ALLOWED))


class TestReadLicense(unittest.TestCase):
    def test_read_expression(self):
        with tempfile.NamedTemporaryFile("w", suffix=".nuspec") as f:
            f.write("""<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd">
  <metadata>
    <id>Example</id>
    <version>1.0.0</version>
    <license type="expression">MIT OR Apache-2.0</license>
  </metadata>
</package>""")
            f.flush()
            expr = check_licenses.read_license(Path(f.name))
            self.assertEqual(expr, "MIT OR Apache-2.0")

    def test_read_license_url(self):
        with tempfile.NamedTemporaryFile("w", suffix=".nuspec") as f:
            f.write("""<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd">
  <metadata>
    <id>Example</id>
    <version>1.0.0</version>
    <licenseUrl>https://licenses.nuget.org/Apache-2.0</licenseUrl>
  </metadata>
</package>""")
            f.flush()
            expr = check_licenses.read_license(Path(f.name))
            self.assertEqual(expr, "Apache-2.0")

    def test_read_missing_or_invalid(self):
        with tempfile.NamedTemporaryFile("w", suffix=".nuspec") as f:
            f.write("""<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd">
  <metadata>
    <id>Example</id>
    <version>1.0.0</version>
  </metadata>
</package>""")
            f.flush()
            self.assertIsNone(check_licenses.read_license(Path(f.name)))


class TestLoadOverrides(unittest.TestCase):
    def test_load_overrides_with_comments(self):
        with tempfile.NamedTemporaryFile("w", suffix=".json") as f:
            f.write("""// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright comment
{
  "packages": {
    "Foo": {"license": "MIT"}
  },
  "build_tools": {
    "MinVer": {"license": "Apache-2.0"}
  },
  "unreviewed": {
    "Bar": "Reason"
  }
}""")
            f.flush()
            data = check_licenses.load_overrides(Path(f.name))
            self.assertIn("Foo", data.get("packages", {}))
            self.assertIn("MinVer", data.get("build_tools", {}))
            self.assertIn("Bar", data.get("unreviewed", {}))


class TestCheckRepositoryPolicy(unittest.TestCase):
    def setUp(self):
        self.temp_dir = tempfile.TemporaryDirectory()
        self.root = Path(self.temp_dir.name)
        self.src_dir = self.root / "src" / "Demo"
        self.src_dir.mkdir(parents=True)
        self.shipped_csproj = self.src_dir / "Demo.csproj"
        self.shipped_csproj.touch()

        self.tests_dir = self.root / "tests" / "Demo.Tests"
        self.tests_dir.mkdir(parents=True)
        self.test_csproj = self.tests_dir / "Demo.Tests.csproj"
        self.test_csproj.touch()

        self.ci_dir = self.root / "scripts" / "ci"
        self.ci_dir.mkdir(parents=True)
        self.overrides_file = self.ci_dir / "license-overrides.json"
        self.overrides_file.write_text("""{
  "packages": {},
  "build_tools": {
    "MinVer": {"license": "Apache-2.0"}
  },
  "unreviewed": {}
}""")

        self.cache = self.root / "nuget-cache"
        self.cache.mkdir()

    def tearDown(self):
        self.temp_dir.cleanup()

    def _create_package_nuspec(self, pkg_id: str, version: str, license_expr: str):
        pkg_dir = self.cache / pkg_id.lower() / version.lower()
        pkg_dir.mkdir(parents=True, exist_ok=True)
        nuspec = pkg_dir / f"{pkg_id.lower()}.nuspec"
        nuspec.write_text(f"""<?xml version="1.0" encoding="utf-8"?>
<package xmlns="http://schemas.microsoft.com/packaging/2013/05/nuspec.xsd">
  <metadata>
    <id>{pkg_id}</id>
    <version>{version}</version>
    <license type="expression">{license_expr}</license>
  </metadata>
</package>""")

    def test_shipped_project_fails_on_apache_only_package(self):
        """Acceptance test: an Apache-2.0-only package in the shipped project fails."""
        self._create_package_nuspec("ApachePackage", "1.0.0", "Apache-2.0")

        def mock_packages(project: Path):
            if project == self.shipped_csproj:
                return {("ApachePackage", "1.0.0")}
            return set()

        checked, warnings, failures = check_licenses.check_repository(
            self.root, cache=self.cache, packages_provider=mock_packages)

        self.assertEqual(checked, 1)
        self.assertEqual(len(failures), 1)
        self.assertIn("Apache-2.0", failures[0])
        self.assertIn("not allowed for shipped projects", failures[0])

    def test_test_project_allows_apache_only_package(self):
        """Tests allow Apache-2.0 packages."""
        self._create_package_nuspec("ApacheTestPkg", "2.0.0", "Apache-2.0")

        def mock_packages(project: Path):
            if project == self.test_csproj:
                return {("ApacheTestPkg", "2.0.0")}
            return set()

        checked, warnings, failures = check_licenses.check_repository(
            self.root, cache=self.cache, packages_provider=mock_packages)

        self.assertEqual(checked, 1)
        self.assertEqual(len(failures), 0)

    def test_build_tool_allows_apache_in_shipped_project(self):
        """Build tools listed in license-overrides.json allow Apache-2.0 in shipped project."""
        def mock_packages(project: Path):
            if project == self.shipped_csproj:
                return {("MinVer", "8.0.0")}
            return set()

        checked, warnings, failures = check_licenses.check_repository(
            self.root, cache=self.cache, packages_provider=mock_packages)

        self.assertEqual(checked, 1)
        self.assertEqual(len(failures), 0)


if __name__ == "__main__":
    unittest.main()
