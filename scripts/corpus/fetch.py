#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Fetch script for downloadable test media samples (CORPUS-01).

Downloads the curated real-world media set into the git-ignored corpus/media/downloads/
from the URLs cataloged in scripts/corpus/downloads.py.
Resumes partial downloads, checks size and SHA-256, and supports verifying properties with ffprobe.

  fetch.py                        download all items that are not yet downloaded and verified
  fetch.py --verify               compare ffprobe output of downloaded files with expected properties
  fetch.py --list                 print cataloged items and details
  options: --out DIR  --ffprobe PATH  --only ID[,ID...]  --max-total-size BYTES

Standard library only. All processes executed via argument lists, never a shell.
Exit code: 0 ok, 1 download failure or verify mismatch, 2 bad usage or invalid manifest.
"""
import argparse
import hashlib
import importlib.util
import json
import shutil
import subprocess
import sys
import time
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_OUT = REPO / "corpus" / "media" / "downloads"
DURATION_TOLERANCE = 0.1
USER_AGENT = "SME-Corpus/1.0"
STREAM_FIELDS = {"codec_type", "codec_name", "width", "height", "pix_fmt", "channels", "channel_layout",
                 "sample_rate", "color_primaries", "color_transfer", "color_space", "color_range", "profile"}
EXPECT_FIELDS = {"container", "duration", "streams"}
ITEM_FIELDS = {"id", "file", "url", "license", "redistribution", "size", "sha256", "expect"}


def load_manifest(path: Path = HERE / "downloads.py") -> list[dict]:
    """Import downloads.py by path."""
    spec = importlib.util.spec_from_file_location("sme_corpus_downloads", path)
    if spec is None or spec.loader is None:
        raise ImportError(f"Cannot load manifest from {path}")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return getattr(module, "ITEMS", [])


def validate_manifest(items) -> list[str]:
    """Schema check; returns one message per problem (empty list = valid)."""
    errors: list[str] = []
    if not isinstance(items, list) or not items:
        return ["manifest: ITEMS must be a non-empty list"]
    ids, files = set(), set()
    for n, item in enumerate(items):
        name = item.get("id", f"#{n}") if isinstance(item, dict) else f"#{n}"
        if not isinstance(item, dict):
            errors.append(f"{name}: item is not a dict")
            continue
        for key in ITEM_FIELDS:
            if key not in item:
                errors.append(f"{name}: missing field '{key}'")
        for key in set(item) - ITEM_FIELDS:
            errors.append(f"{name}: unknown field '{key}'")
        if item.get("id") in ids:
            errors.append(f"{name}: duplicate id")
        ids.add(item.get("id"))
        f = item.get("file")
        if not isinstance(f, str) or not f or "/" in f or "\\" in f or f.startswith("."):
            errors.append(f"{name}: 'file' must be a plain file name")
        elif f in files:
            errors.append(f"{name}: duplicate file '{f}'")
        files.add(f)
        url = item.get("url")
        if not isinstance(url, str) or not (url.startswith("http://") or url.startswith("https://")):
            errors.append(f"{name}: 'url' must be an http or https URL")
        size = item.get("size")
        if not isinstance(size, int) or size <= 0:
            errors.append(f"{name}: 'size' must be a positive integer")
        sha = item.get("sha256")
        if not isinstance(sha, str) or len(sha) != 64 or not all(c in "0123456789abcdefABCDEF" for c in sha):
            errors.append(f"{name}: 'sha256' must be a 64-character hex string")
        redist = item.get("redistribution")
        if redist not in {"mirror allowed", "test-time download only"}:
            errors.append(f"{name}: 'redistribution' must be 'mirror allowed' or 'test-time download only'")
        errors += validate_expect(name, item.get("expect"))
    return errors


def validate_expect(name: str, expect) -> list[str]:
    if not isinstance(expect, dict):
        return [f"{name}: 'expect' must be a dict"]
    errors = [f"{name}: expect has unknown field '{k}'" for k in set(expect) - EXPECT_FIELDS]
    if not isinstance(expect.get("container"), str):
        errors.append(f"{name}: expect.container must be a string")
    dur = expect.get("duration")
    if dur is not None and (isinstance(dur, bool) or not isinstance(dur, (int, float)) or dur <= 0):
        errors.append(f"{name}: expect.duration must be a positive number or None")
    streams = expect.get("streams")
    if not isinstance(streams, list) or not streams:
        errors.append(f"{name}: expect.streams must be a non-empty list")
        return errors
    for i, s in enumerate(streams):
        if not isinstance(s, dict):
            errors.append(f"{name}: expect.streams[{i}] is not a dict")
            continue
        errors += [f"{name}: expect.streams[{i}] has unknown field '{k}'" for k in set(s) - STREAM_FIELDS]
    return errors


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest().lower()


def _values_equal(expected, actual) -> bool:
    if actual is None:
        return False
    if isinstance(expected, (int, float)) and not isinstance(expected, bool):
        try:
            return float(actual) == float(expected)
        except (TypeError, ValueError):
            return False
    return str(actual) == str(expected)


def compare(item: dict, probe: dict) -> list[str]:
    """Compare ffprobe JSON with item['expect']; returns list of problem descriptions."""
    name, expect = item["id"], item["expect"]
    problems: list[str] = []
    fmt = probe.get("format") or {}
    names = str(fmt.get("format_name", "")).split(",")
    if expect["container"] not in names:
        problems.append(f"{name}: container is '{fmt.get('format_name')}', expected '{expect['container']}'")
    if expect.get("duration") is not None:
        try:
            duration = float(fmt.get("duration"))
            if abs(duration - expect["duration"]) > DURATION_TOLERANCE:
                problems.append(f"{name}: duration {duration:.3f} s, expected {expect['duration']} s "
                                f"+- {DURATION_TOLERANCE} s")
        except (TypeError, ValueError):
            problems.append(f"{name}: no duration in ffprobe output")
    streams = probe.get("streams") or []
    want = expect["streams"]
    if len(streams) != len(want):
        problems.append(f"{name}: {len(streams)} stream(s), expected {len(want)}")
    for i, exp in enumerate(want):
        if i >= len(streams):
            problems.append(f"{name}: stream {i} is missing")
            continue
        for key, value in exp.items():
            actual = streams[i].get(key)
            if not _values_equal(value, actual):
                problems.append(f"{name}: stream {i} {key} is {actual!r}, expected {value!r}")
    return problems


def build_probe_command(ffprobe: str, path: Path) -> list[str]:
    return [ffprobe, "-v", "error", "-show_format", "-show_streams", "-of", "json", str(path)]


def select(items: list[dict], only: str | None) -> list[dict]:
    if not only:
        return items
    wanted = {s.strip() for s in only.split(",") if s.strip()}
    unknown = wanted - {i["id"] for i in items}
    if unknown:
        raise SystemExit(f"unknown item id(s): {', '.join(sorted(unknown))}")
    return [i for i in items if i["id"] in wanted]


def download_file(url: str, target: Path, expected_size: int, expected_sha256: str) -> tuple[bool, str]:
    """Download or resume file to target.part, verify size and sha256, rename to target."""
    if target.is_file():
        if target.stat().st_size == expected_size and sha256_file(target) == expected_sha256.lower():
            return True, "already verified"
        # Existing file is corrupt or wrong size; remove and fetch again
        target.unlink()

    part = target.with_name(target.name + ".part")
    existing = part.stat().st_size if part.is_file() else 0
    if existing > expected_size:
        part.unlink()
        existing = 0

    headers = {"User-Agent": USER_AGENT}
    if existing > 0:
        headers["Range"] = f"bytes={existing}-"

    req = urllib.request.Request(url, headers=headers)
    try:
        with urllib.request.urlopen(req) as resp:
            status = getattr(resp, "status", 200)
            if status == 206 and existing > 0:
                mode = "ab"
            else:
                mode = "wb"
                existing = 0
            with open(part, mode) as f:
                while True:
                    chunk = resp.read(64 * 1024)
                    if not chunk:
                        break
                    f.write(chunk)
    except urllib.error.HTTPError as e:
        if e.code == 416 and existing > 0:
            # Range not satisfiable, restart from scratch
            part.unlink(missing_ok=True)
            return download_file(url, target, expected_size, expected_sha256)
        return False, f"HTTP error {e.code}: {e.reason}"
    except Exception as e:
        return False, f"network error: {e}"

    actual_size = part.stat().st_size
    if actual_size != expected_size:
        return False, f"size mismatch: got {actual_size}, expected {expected_size}"

    actual_sha = sha256_file(part)
    if actual_sha != expected_sha256.lower():
        part.unlink(missing_ok=True)
        return False, f"SHA-256 mismatch: got {actual_sha}, expected {expected_sha256}"

    part.replace(target)
    return True, "downloaded and verified"


def fetch_all(items: list[dict], out_dir: Path, max_total_size: int | None = None) -> tuple[int, int, int]:
    """Downloads items. Returns (ok, skipped, failed)."""
    out_dir.mkdir(parents=True, exist_ok=True)
    ok = skipped = failed = 0
    downloaded_bytes = 0

    for item in items:
        target = out_dir / item["file"]
        if target.is_file() and target.stat().st_size == item["size"] and sha256_file(target) == item["sha256"].lower():
            print(f"ok   {item['id']}: {item['file']} ({item['size']} bytes, verified)")
            ok += 1
            continue

        if max_total_size is not None and downloaded_bytes + item["size"] > max_total_size:
            print(f"SKIP {item['id']}: total download size would exceed limit ({max_total_size} bytes)")
            skipped += 1
            continue

        print(f"fetching {item['id']} ({item['size'] / 1e6:.2f} MB) from {item['url']}...")
        success, msg = download_file(item["url"], target, item["size"], item["sha256"])
        if success:
            downloaded_bytes += item["size"]
            print(f"ok   {item['id']}: {item['file']} ({msg})")
            ok += 1
        else:
            print(f"FAIL {item['id']}: {msg}")
            failed += 1

    return ok, skipped, failed


def verify_all(items: list[dict], out_dir: Path, ffprobe: str) -> tuple[int, int, int]:
    """Verify downloaded items with ffprobe against expect. Returns (ok, skipped, bad)."""
    ok = skipped = bad = 0
    for item in items:
        target = out_dir / item["file"]
        if not target.is_file():
            print(f"SKIP {item['id']}: file {item['file']} does not exist in {out_dir}")
            skipped += 1
            continue
        actual_sha = sha256_file(target)
        if actual_sha != item["sha256"].lower():
            print(f"FAIL {item['id']}: SHA-256 mismatch (file changed or corrupted)")
            bad += 1
            continue
        result = subprocess.run(build_probe_command(ffprobe, target), capture_output=True, text=True)
        if result.returncode != 0:
            print(f"FAIL {item['id']}: ffprobe failed: {result.stderr.strip()[-200:]}")
            bad += 1
            continue
        try:
            probe = json.loads(result.stdout)
        except json.JSONDecodeError as e:
            print(f"FAIL {item['id']}: ffprobe output is not JSON: {e}")
            bad += 1
            continue
        problems = compare(item, probe)
        for p in problems:
            print(p)
        if problems:
            bad += 1
        else:
            print(f"ok   {item['id']}: {item['file']} verified against expect")
            ok += 1
    return ok, skipped, bad


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Fetch or verify downloaded test media samples.")
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT, help="output folder (default: corpus/media/downloads)")
    ap.add_argument("--ffprobe", default="ffprobe", help="path to ffprobe binary")
    ap.add_argument("--verify", action="store_true", help="verify existing files with ffprobe instead of fetching")
    ap.add_argument("--list", action="store_true", help="print item details and exit")
    ap.add_argument("--only", help="comma-separated item ids")
    ap.add_argument("--max-total-size", type=int, default=None, help="maximum total bytes to download in this run")
    args = ap.parse_args(argv)

    items = load_manifest()
    errors = validate_manifest(items)
    if errors:
        for e in errors:
            print(f"manifest: {e}", file=sys.stderr)
        return 2

    items = select(items, args.only)
    if args.list:
        for item in items:
            print(f"{item['id']:<20} {item['file']:<35} {item['size']:>10} B  [{item['redistribution']}] {item['license']}")
        return 0

    if args.verify:
        if shutil.which(args.ffprobe) is None:
            print(f"error: '{args.ffprobe}' not found (use --ffprobe)", file=sys.stderr)
            return 2
        start = time.monotonic()
        ok, skipped, bad = verify_all(items, args.out, args.ffprobe)
        print(f"verify: {ok} ok, {skipped} skipped, {bad} with mismatches ({time.monotonic() - start:.1f} s)")
        return 1 if bad or ok == 0 else 0

    start = time.monotonic()
    ok, skipped, failed = fetch_all(items, args.out, args.max_total_size)
    print(f"fetch: {ok} ok, {skipped} skipped, {failed} failed ({time.monotonic() - start:.1f} s)")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
