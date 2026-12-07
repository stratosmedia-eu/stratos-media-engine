#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Tests for build-archive.sh, pack_archive.py and release_notes.py. Run: python3 -I scripts/release/test_release.py"""
import hashlib
import platform
import subprocess
import tarfile
import tempfile
import unittest
import zipfile
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]
HERE = Path(__file__).resolve().parent


def load():
    import importlib.util

    spec = importlib.util.spec_from_file_location("release_notes", HERE / "release_notes.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


class Notes(unittest.TestCase):
    def test_families_come_from_the_route_enum(self):
        notes = load()
        found = notes.families((ROOT / "crates/sme-cli/src/route.rs").read_text(encoding="utf-8"))
        self.assertIn("Probe", [name for name, _ in found])
        self.assertTrue(all(doc for _, doc in found))

    def test_coverage_counts_rows_by_status(self):
        notes = load()
        text = "| Item | a | b | c | d | Status | Notes | Done on |\n|---|---|---|---|---|---|---|---|\n" \
               "| X | yes | yes | J | 1 | planned (slice 1) | n | — |\n| Y | yes | yes | J | 1 | done | n | linux-x64 |\n"
        self.assertEqual(dict(notes.coverage(text)), {"planned": 1, "done": 1})

    def test_release_notes_name_version_commit_and_environment(self):
        notes = load()
        text = notes.notes(ROOT, "1.2.3", "linux-x64", "abc123", "2026-10-23")
        for needle in (
            "1.2.3",
            "abc123",
            "SME_FFMPEG_PATH",
            "SME_FFPROBE_PATH",
            "SME_REPORT",
            "linux-x64",
            "`sme`",
            "`sme-probe`",
        ):
            self.assertIn(needle, text)


class Pack(unittest.TestCase):
    def _pack(self, fmt: str, out: Path) -> Path:
        with tempfile.TemporaryDirectory() as stage:
            folder = Path(stage) / "sme-0.0.0-x"
            folder.mkdir()
            (folder / "sme.exe").write_bytes(b"MZ program")
            (folder / "LICENSE").write_text("licence\n")
            run = subprocess.run(
                ["python3", "-I", str(HERE / "pack_archive.py"), stage, "sme-0.0.0-x", str(out), fmt, "1700000000"],
                capture_output=True,
                text=True,
            )
            self.assertEqual(run.returncode, 0, run.stderr)
            return Path(run.stdout.strip())

    def test_pack_zip_and_tar_reproducible_with_digest(self):
        for fmt in ("zip", "tar.gz"):
            with self.subTest(fmt=fmt), tempfile.TemporaryDirectory() as a, tempfile.TemporaryDirectory() as b:
                first, second = self._pack(fmt, Path(a)), self._pack(fmt, Path(b))
                self.assertEqual(first.read_bytes(), second.read_bytes())
                digest, name = Path(f"{first}.sha256").read_text().split()
                self.assertEqual(digest, hashlib.sha256(first.read_bytes()).hexdigest())
                self.assertEqual(name, first.name)

    def test_pack_zip_marks_programs_executable(self):
        with tempfile.TemporaryDirectory() as out:
            with zipfile.ZipFile(self._pack("zip", Path(out))) as archive:
                modes = {i.filename: (i.external_attr >> 16) & 0o777 for i in archive.infolist()}
        self.assertEqual(modes, {"sme-0.0.0-x/LICENSE": 0o644, "sme-0.0.0-x/sme.exe": 0o755})


@unittest.skipUnless(platform.system() == "Linux" and platform.machine() == "x86_64", "linux-x64 only")
class Archive(unittest.TestCase):
    def _build(self, out_dir: Path) -> tuple[Path, list[str]]:
        env = {**__import__("os").environ, "SME_RELEASE_OUT": str(out_dir)}
        run = subprocess.run(["bash", str(HERE / "build-archive.sh")], env=env, capture_output=True, text=True)
        self.assertEqual(run.returncode, 0, run.stderr)
        lines = run.stdout.strip().splitlines()
        self.assertGreaterEqual(len(lines), 2, run.stdout)
        return Path(lines[0]), lines

    def test_archive_holds_exactly_the_files_and_the_binary_runs(self):
        with tempfile.TemporaryDirectory() as first, tempfile.TemporaryDirectory() as second:
            archive, lines = self._build(Path(first))
            archive_two, _ = self._build(Path(second))
            with tarfile.open(archive) as tar:
                names = sorted(m.name for m in tar.getmembers() if m.isfile())
                top = names[0].split("/")[0]
                self.assertEqual(
                    names,
                    sorted(f"{top}/{f}" for f in ("LICENSE", "RELEASE.md", "UPSTREAM.md", "sme", "sme-probe")),
                )
                tar.extractall(Path(first) / "x", filter="data")

            digest = Path(str(archive) + ".sha256").read_text().split()[0]
            digest_two = Path(str(archive_two) + ".sha256").read_text().split()[0]
            self.assertEqual(digest, hashlib.sha256(archive.read_bytes()).hexdigest())
            self.assertEqual(digest, digest_two)
            self.assertEqual(archive.read_bytes(), archive_two.read_bytes())

            joined_names = " ".join(names).lower()
            self.assertNotIn("ffmpeg", joined_names)
            self.assertNotIn("ffprobe", joined_names)

            head_short = subprocess.run(
                ["git", "-C", str(ROOT), "rev-parse", "--short=12", "HEAD"],
                capture_output=True,
                text=True,
            ).stdout.strip()
            self.assertRegex(lines[-1], r"^git tag v\d+\.\d+\.\d+ [0-9a-f]{12}$")
            if head_short:
                self.assertTrue(lines[-1].endswith(f" {head_short}"), lines[-1])

            unpacked = Path(first) / "x" / top
            release_md = (unpacked / "RELEASE.md").read_text(encoding="utf-8")
            self.assertIn("`sme`", release_md)
            self.assertIn("`sme-probe`", release_md)

            version = subprocess.run([str(unpacked / "sme"), "-version"], capture_output=True, text=True)
            self.assertIn("Stratos Media Engine", version.stdout)

            for rel in (
                "crates/sme-media/tests/fixtures/h264_aac.mp4",
                "crates/sme-media/tests/fixtures/audio_flac.flac",
                "crates/sme-media/tests/fixtures/audio_mp3.mp3",
            ):
                fixture = ROOT / rel
                via_sme = subprocess.run(
                    [str(unpacked / "sme"), "probe", "-print_format", "json", "-show_format", "-i", str(fixture)],
                    capture_output=True,
                    text=True,
                )
                via_probe = subprocess.run(
                    [str(unpacked / "sme-probe"), "-print_format", "json", "-show_format", "-i", str(fixture)],
                    capture_output=True,
                    text=True,
                )
                self.assertEqual(via_sme.returncode, 0, via_sme.stderr)
                self.assertEqual(via_probe.returncode, 0, via_probe.stderr)
                self.assertEqual(via_probe.stdout, via_sme.stdout)
                self.assertIn('"format"', via_probe.stdout)


if __name__ == "__main__":
    unittest.main()
