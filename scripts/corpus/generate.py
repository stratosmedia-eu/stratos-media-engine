#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Synthetic test media generator (CORPUS-01a).

Builds the set described in scripts/corpus/manifest.py with the installed FFmpeg (lavfi sources only, no inputs
from the network or the disk) into the git-ignored corpus/media/synthetic/, and checks it with ffprobe.

  generate.py                     generate every item whose encoders the local FFmpeg has
  generate.py --verify            compare ffprobe output of the existing files with the expected properties
  generate.py --list              print the item ids
  options: --out DIR  --ffmpeg PATH  --ffprobe PATH  --only ID[,ID...]

Standard library only. FFmpeg is always started with an argument list, never through a shell.
Exit code: 0 ok, 1 a generation failure or a verify mismatch, 2 bad usage or an invalid manifest.
"""
import argparse
import hashlib
import importlib.util
import json
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_OUT = REPO / "corpus" / "media" / "synthetic"
DURATION_TOLERANCE = 0.1
GLOBAL_OPTIONS = ["-hide_banner", "-loglevel", "error", "-nostdin", "-y",
                  "-fflags", "+bitexact", "-flags:v", "+bitexact", "-flags:a", "+bitexact"]
STREAM_FIELDS = {"codec_type", "codec_name", "width", "height", "pix_fmt", "channels", "channel_layout",
                 "sample_rate", "color_primaries", "color_transfer", "color_space", "color_range", "profile"}
EXPECT_FIELDS = {"container", "duration", "fragmented", "streams"}
ITEM_FIELDS = {"id", "file", "encoders", "side", "args", "expect"}


def load_manifest(path: Path = HERE / "manifest.py") -> list[dict]:
    """Import manifest.py by path (the script is also run with `python3 -I`, which drops its own folder from sys.path)."""
    spec = importlib.util.spec_from_file_location("sme_corpus_manifest", path)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module.ITEMS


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
        for key in ITEM_FIELDS - {"side"}:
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
        enc = item.get("encoders")
        if not isinstance(enc, list) or not enc or not all(isinstance(e, str) and e for e in enc):
            errors.append(f"{name}: 'encoders' must be a non-empty list of names")
        args = item.get("args")
        if not isinstance(args, list) or not args or not all(isinstance(a, str) for a in args):
            errors.append(f"{name}: 'args' must be a list of strings (one element per argument, no shell strings)")
        elif any(a == "-i" for a in args) is False:
            errors.append(f"{name}: 'args' has no input (-i)")
        side = item.get("side", {})
        if not isinstance(side, dict) or not all(
                isinstance(k, str) and "/" not in k and isinstance(v, str) for k, v in side.items()):
            errors.append(f"{name}: 'side' must map plain file names to text")
        elif isinstance(args, list):
            for a in args:
                if isinstance(a, str) and "{work}/" in a and a.split("{work}/", 1)[1] not in side:
                    errors.append(f"{name}: arg '{a}' names a side file that is not in 'side'")
        errors += validate_expect(name, item.get("expect"))
    return errors


def validate_expect(name: str, expect) -> list[str]:
    if not isinstance(expect, dict):
        return [f"{name}: 'expect' must be a dict"]
    errors = [f"{name}: expect has unknown field '{k}'" for k in set(expect) - EXPECT_FIELDS]
    if not isinstance(expect.get("container"), str):
        errors.append(f"{name}: expect.container must be a string")
    dur = expect.get("duration")
    if isinstance(dur, bool) or not isinstance(dur, (int, float)) or dur <= 0:
        errors.append(f"{name}: expect.duration must be a positive number")
    if "fragmented" in expect and not isinstance(expect["fragmented"], bool):
        errors.append(f"{name}: expect.fragmented must be true or false")
    streams = expect.get("streams")
    if not isinstance(streams, list) or not streams:
        errors.append(f"{name}: expect.streams must be a non-empty list")
        return errors
    for i, s in enumerate(streams):
        if not isinstance(s, dict):
            errors.append(f"{name}: expect.streams[{i}] is not a dict")
            continue
        errors += [f"{name}: expect.streams[{i}] has unknown field '{k}'" for k in set(s) - STREAM_FIELDS]
        for key in ("codec_type", "codec_name"):
            if not isinstance(s.get(key), str):
                errors.append(f"{name}: expect.streams[{i}].{key} must be a string")
    return errors


def build_command(item: dict, ffmpeg: str, out_file: Path, work_dir: Path) -> list[str]:
    """The FFmpeg argument list for one item (list of strings, never a shell command line)."""
    args = [a.replace("{work}", str(work_dir)) for a in item["args"]]
    return [ffmpeg, *GLOBAL_OPTIONS, *args, str(out_file)]


def build_probe_command(ffprobe: str, path: Path) -> list[str]:
    return [ffprobe, "-v", "error", "-show_format", "-show_streams", "-of", "json", str(path)]


def _values_equal(expected, actual) -> bool:
    if actual is None:
        return False
    if isinstance(expected, (int, float)) and not isinstance(expected, bool):
        try:
            return float(actual) == float(expected)
        except (TypeError, ValueError):
            return False
    return str(actual) == str(expected)


def compare(item: dict, probe: dict, fragmented: bool | None = None) -> list[str]:
    """Compare ffprobe JSON with item['expect']; returns one 'id: what differs' line per mismatch."""
    name, expect = item["id"], item["expect"]
    problems: list[str] = []
    fmt = probe.get("format") or {}
    names = str(fmt.get("format_name", "")).split(",")
    if expect["container"] not in names:
        problems.append(f"{name}: container is '{fmt.get('format_name')}', expected '{expect['container']}'")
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
            problems.append(f"{name}: stream {i} ({exp['codec_type']}/{exp['codec_name']}) is missing")
            continue
        for key, value in exp.items():
            actual = streams[i].get(key)
            if not _values_equal(value, actual):
                problems.append(f"{name}: stream {i} {key} is {actual!r}, expected {value!r}")
    if "fragmented" in expect and fragmented is not None and fragmented != expect["fragmented"]:
        problems.append(f"{name}: fragmented is {fragmented}, expected {expect['fragmented']}")
    return problems


def has_moof(path: Path) -> bool:
    """True when the MP4 holds a movie-fragment box (a top-level scan of box headers)."""
    with path.open("rb") as f:
        while True:
            head = f.read(8)
            if len(head) < 8:
                return False
            size, kind = int.from_bytes(head[:4], "big"), head[4:8]
            if kind == b"moof":
                return True
            if size == 1:
                size = int.from_bytes(f.read(8), "big")
                skip = size - 16
            else:
                skip = size - 8
            if size == 0 or skip < 0:
                return False
            f.seek(skip, 1)


def local_encoders(ffmpeg: str) -> set[str]:
    out = subprocess.run([ffmpeg, "-hide_banner", "-encoders"], capture_output=True, text=True, check=True).stdout
    names = set()
    for line in out.splitlines():
        parts = line.split()
        if len(parts) >= 2 and len(parts[0]) == 6 and parts[0][0] in "VAS":
            names.add(parts[1])
    return names


def ffmpeg_version(ffmpeg: str) -> str:
    out = subprocess.run([ffmpeg, "-version"], capture_output=True, text=True, check=True).stdout
    return out.splitlines()[0] if out else "unknown"


def sha256(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest()


def select(items: list[dict], only: str | None) -> list[dict]:
    if not only:
        return items
    wanted = {s for s in only.split(",") if s}
    unknown = wanted - {i["id"] for i in items}
    if unknown:
        raise SystemExit(f"unknown item id(s): {', '.join(sorted(unknown))}")
    return [i for i in items if i["id"] in wanted]


def missing_encoders(item: dict, available: set[str]) -> list[str]:
    return [e for e in item["encoders"] if e not in available]


def generate(items, out_dir: Path, ffmpeg: str, ffprobe: str) -> dict:
    out_dir.mkdir(parents=True, exist_ok=True)
    available = local_encoders(ffmpeg)
    done, skipped, failed = {}, [], []
    with tempfile.TemporaryDirectory(prefix="sme-corpus-") as tmp:
        work = Path(tmp)
        for item in items:
            lacking = missing_encoders(item, available)
            if lacking:
                print(f"SKIP {item['id']}: this FFmpeg has no encoder {', '.join(lacking)}")
                skipped.append(item["id"])
                continue
            for fname, text in item.get("side", {}).items():
                (work / fname).write_text(text, encoding="utf-8")
            target = out_dir / item["file"]
            cmd = build_command(item, ffmpeg, target, work)
            result = subprocess.run(cmd, capture_output=True, text=True)
            if result.returncode != 0 or not target.is_file():
                print(f"FAIL {item['id']}: ffmpeg exit {result.returncode}: {result.stderr.strip()[-300:]}")
                target.unlink(missing_ok=True)
                failed.append(item["id"])
                continue
            done[item["id"]] = {"file": item["file"], "bytes": target.stat().st_size, "sha256": sha256(target)}
            print(f"ok   {item['id']}: {item['file']} ({target.stat().st_size} bytes)")
    record = {"ffmpeg": ffmpeg_version(ffmpeg), "items": done, "skipped": skipped, "failed": failed}
    (out_dir / "generated.json").write_text(json.dumps(record, indent=2) + "\n", encoding="utf-8")
    return record


def verify(items, out_dir: Path, ffmpeg: str, ffprobe: str) -> tuple[int, int, int]:
    """Returns (ok, skipped, mismatching items); prints one line per mismatch."""
    available = local_encoders(ffmpeg)
    ok = skipped = bad = 0
    for item in items:
        target = out_dir / item["file"]
        if not target.is_file():
            if missing_encoders(item, available):
                print(f"SKIP {item['id']}: no file and this FFmpeg lacks the encoder")
                skipped += 1
            else:
                print(f"{item['id']}: file {item['file']} does not exist")
                bad += 1
            continue
        result = subprocess.run(build_probe_command(ffprobe, target), capture_output=True, text=True)
        if result.returncode != 0:
            print(f"{item['id']}: ffprobe failed: {result.stderr.strip()[-200:]}")
            bad += 1
            continue
        try:
            probe = json.loads(result.stdout)
        except json.JSONDecodeError as e:
            print(f"{item['id']}: ffprobe output is not JSON: {e}")
            bad += 1
            continue
        frag = has_moof(target) if "fragmented" in item["expect"] else None
        problems = compare(item, probe, frag)
        for p in problems:
            print(p)
        if problems:
            bad += 1
        else:
            ok += 1
    return ok, skipped, bad


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Generate or verify the synthetic test media set.")
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT, help="output folder (default: corpus/media/synthetic)")
    ap.add_argument("--ffmpeg", default="ffmpeg")
    ap.add_argument("--ffprobe", default="ffprobe")
    ap.add_argument("--verify", action="store_true", help="check existing files with ffprobe instead of generating")
    ap.add_argument("--list", action="store_true", help="print the item ids and exit")
    ap.add_argument("--only", help="comma-separated item ids")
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
            print(item["id"])
        return 0
    for tool in (args.ffmpeg, args.ffprobe):
        if shutil.which(tool) is None:
            print(f"error: '{tool}' not found (use --ffmpeg/--ffprobe)", file=sys.stderr)
            return 2

    start = time.monotonic()
    if args.verify:
        ok, skipped, bad = verify(items, args.out, args.ffmpeg, args.ffprobe)
        print(f"verify: {ok} ok, {skipped} skipped, {bad} with mismatches ({time.monotonic() - start:.1f} s)")
        return 1 if bad else 0
    record = generate(items, args.out, args.ffmpeg, args.ffprobe)
    total = sum(v["bytes"] for v in record["items"].values())
    print(f"generate: {len(record['items'])} generated, {len(record['skipped'])} skipped, "
          f"{len(record['failed'])} failed, {total / 1e6:.2f} MB, {time.monotonic() - start:.1f} s")
    return 1 if record["failed"] else 0


if __name__ == "__main__":
    sys.exit(main())
