#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Hostile media file generator (CORPUS-03a).

Derives deterministic, broken media files from the synthetic corpus into corpus/media/hostile/
to test parser safety, bounds checking, and error handling against hostile inputs:
- Truncation at header, structural boundaries (moov/Cluster), and mid-stream
- Box / EBML length fields set to 0, huge values, and past EOF
- Box and EBML nesting deepened beyond sane limits (150 levels deep)
- Duplicated and missing required top-level elements (ftyp, EBML header, moov, Info)
- Seeded pseudo-random byte flips

Generates corpus/media/hostile/manifest.json cataloging each mutation, SHA-256, and expected outcome
(malformed vs playable-with-errors) evaluated against the reference ffprobe.

  hostile.py                      generate hostile files and manifest.json
  hostile.py --verify             verify that existing hostile files match manifest SHA-256 and outcomes
  hostile.py --list               list generated hostile files and outcomes
  hostile.py --write-expectations regenerate corpus/golden/hostile/expectations.json (reference ffprobe exit code and
                                  first error line per file; small text, committed)
  hostile.py --check-expectations compare a fresh run with the committed expectations (exit 1 on a difference)
  options: --expectations FILE --synthetic-dir DIR  --out DIR  --ffprobe PATH  --seed INT

Standard library only. All processes executed via argument lists, never a shell.
Exit code: 0 ok, 1 failure or verification mismatch, 2 bad usage or missing input.
"""
import argparse
import hashlib
import json
import random
import re
import shutil
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_SYNTHETIC = REPO / "corpus" / "media" / "synthetic"
DEFAULT_OUT = REPO / "corpus" / "media" / "hostile"
DEFAULT_SEED = 42
DEFAULT_EXPECTATIONS = REPO / "corpus" / "golden" / "hostile" / "expectations.json"
REFERENCE_SUBPATH = Path("tools") / "reference" / "jellyfin-ffmpeg-8.1.3-2"
ADDRESS = re.compile(r"@ 0x[0-9a-f]+")


def find_reference_ffprobe() -> str:
    """The reference ffprobe of this checkout or of the repository's main checkout (worktrees do not have it), else
    the ffprobe on PATH."""
    candidates = [REPO / REFERENCE_SUBPATH / "ffprobe"]
    try:
        common = subprocess.run(["git", "-C", str(REPO), "rev-parse", "--path-format=absolute", "--git-common-dir"],
                                capture_output=True, text=True, check=True).stdout.strip()
        candidates.append(Path(common).parent / REFERENCE_SUBPATH / "ffprobe")
    except (OSError, subprocess.CalledProcessError):
        pass
    for candidate in candidates:
        if candidate.is_file():
            return str(candidate)
    return "ffprobe"


def normalize_error(line: str, path: Path) -> str:
    """Stable form of an ffprobe error line: the file path becomes {input}, memory addresses become {addr}."""
    return ADDRESS.sub("@ {addr}", line.replace(str(path), "{input}"))


def ffprobe_version(ffprobe: str) -> str:
    out = subprocess.run([ffprobe, "-version"], capture_output=True, text=True).stdout.splitlines()
    return out[0] if out else ""


def build_expectations(synthetic_dir: Path, ffprobe: str, seed: int = DEFAULT_SEED) -> dict:
    """Expected reference results for every hostile file, made in a temporary folder (nothing is left behind)."""
    with tempfile.TemporaryDirectory(prefix="sme-hostile-") as tmp:
        manifest = generate_hostile_set(Path(tmp), synthetic_dir, ffprobe, seed, quiet=True)
        items = {}
        for item in manifest["items"]:
            rc, err = probe_file(ffprobe, Path(tmp) / item["file"])
            items[item["file"]] = {"mutation": item["mutation"], "sha256": item["sha256"], "exit_code": rc,
                                   "first_error": normalize_error(err, Path(tmp) / item["file"])}
    return {"generator": "scripts/corpus/hostile.py --write-expectations", "reference": ffprobe_version(ffprobe),
            "command": "ffprobe -v error -show_format -show_streams <file>", "seed": seed, "items": items}


def diff_expectations(expected: dict, actual: dict) -> list[str]:
    """One message per file whose exit code, first error or hash differs (or that is missing on one side)."""
    problems = []
    for name in sorted(set(expected["items"]) | set(actual["items"])):
        e, a = expected["items"].get(name), actual["items"].get(name)
        if e is None or a is None:
            problems.append(f"{name}: {'missing from the committed file' if e is None else 'not generated'}")
            continue
        for field in ("exit_code", "first_error", "sha256"):
            if e[field] != a[field]:
                problems.append(f"{name}: {field} expected {e[field]!r}, got {a[field]!r}")
    return problems


def sha256_bytes(data: bytes) -> str:
    return hashlib.sha256(data).hexdigest().lower()


def sha256_file(path: Path) -> str:
    h = hashlib.sha256()
    with path.open("rb") as f:
        for block in iter(lambda: f.read(1 << 20), b""):
            h.update(block)
    return h.hexdigest().lower()


# --- Mutation Functions (Offline / Pure Bytes) ---

def mutate_truncate(data: bytes, offset: int) -> bytes:
    """Truncate data at a specific byte offset."""
    if offset < 0 or offset >= len(data):
        raise ValueError(f"Invalid truncation offset {offset} for data of length {len(data)}")
    return data[:offset]


def mutate_mp4_box_length(data: bytes, box_type: bytes, new_length: int) -> bytes:
    """Set the 32-bit length field of the first occurrence of box_type."""
    pos = data.find(box_type)
    if pos < 4:
        raise ValueError(f"Box {box_type!r} not found in MP4 data")
    b = bytearray(data)
    b[pos - 4:pos] = new_length.to_bytes(4, "big")
    return bytes(b)


def mutate_mkv_ebml_length_zero(data: bytes) -> bytes:
    """Set the EBML header's length vint to 0."""
    ebml_id = b"\x1a\x45\xdf\xa3"
    pos = data.find(ebml_id)
    if pos < 0 or pos + 4 >= len(data):
        raise ValueError("EBML header ID not found")
    b = bytearray(data)
    # Byte pos+4 is the 1-byte vint for header length; 0x80 encodes a length of 0
    b[pos + 4] = 0x80
    return bytes(b)


def mutate_mkv_ebml_length_huge(data: bytes) -> bytes:
    """Set the EBML header's length vint to an 8-byte huge vint."""
    ebml_id = b"\x1a\x45\xdf\xa3"
    pos = data.find(ebml_id)
    if pos < 0 or pos + 5 >= len(data):
        raise ValueError("EBML header ID not found")
    # Replace 1-byte vint with 8-byte vint carrying huge length (0x01 followed by 7 bytes of 0xFF)
    return data[:pos + 4] + b"\x01\x7f\xff\xff\xff\xff\xff\xff" + data[pos + 5:]


def mutate_deep_nesting_mp4(depth: int = 150) -> bytes:
    """Create a chain of nested MP4 boxes exceeding typical recursion/nesting limits."""
    buf = bytearray()
    for i in range(depth):
        sz = 8 * (depth - i)
        buf += sz.to_bytes(4, "big") + b"udta"
    return bytes(buf)


def mutate_deep_nesting_mkv(depth: int = 150) -> bytes:
    """Create a chain of nested EBML master elements exceeding nesting limits."""
    buf = bytearray()
    # Segment ID: 0x18538067 followed by 8-byte length vint
    for i in range(depth):
        sz = 12 * (depth - i)
        buf += b"\x18\x53\x80\x67\x01" + sz.to_bytes(7, "big")
    return bytes(buf)


def mutate_missing_element(data: bytes, start: int, length: int) -> bytes:
    """Remove a slice of bytes from data."""
    if start < 0 or start + length > len(data):
        raise ValueError("Invalid element bounds")
    return data[:start] + data[start + length:]


def mutate_duplicate_element(data: bytes, insert_pos: int, element: bytes) -> bytes:
    """Insert a duplicate element into data at insert_pos."""
    return data[:insert_pos] + element + data[insert_pos:]


def mutate_byte_flips(data: bytes, count: int = 50, seed: int = DEFAULT_SEED) -> bytes:
    """Flip random bits/bytes deterministically using a fixed PRNG seed."""
    rng = random.Random(seed)
    b = bytearray(data)
    for _ in range(count):
        idx = rng.randrange(len(b))
        b[idx] ^= rng.randrange(1, 256)
    return bytes(b)


# --- Suite Generation ---

def build_hostile_suite(synthetic_dir: Path, seed: int = DEFAULT_SEED) -> dict[str, dict]:
    """Derives all hostile files from synthetic MP4 and MKV masters. Returns dict of item dicts."""
    mp4_path = synthetic_dir / "h264_aac_stereo.mp4"
    mkv_path = synthetic_dir / "h264_aac_stereo.mkv"

    if not mp4_path.is_file() or not mkv_path.is_file():
        raise FileNotFoundError(
            f"Synthetic masters not found in {synthetic_dir}. Run scripts/corpus/generate.py first."
        )

    mp4 = mp4_path.read_bytes()
    mkv = mkv_path.read_bytes()

    # Structural landmark search
    mp4_moov_pos = mp4.find(b"moov") - 4
    if mp4_moov_pos < 0:
        raise ValueError("moov box not found in synthetic MP4")
    mp4_moov_size = int.from_bytes(mp4[mp4_moov_pos:mp4_moov_pos + 4], "big")
    mp4_moov_box = mp4[mp4_moov_pos:mp4_moov_pos + mp4_moov_size]

    mkv_cluster_pos = mkv.find(b"\x1f\x43\xb6\x75")
    if mkv_cluster_pos < 0:
        raise ValueError("Cluster element not found in synthetic MKV")

    mkv_info_pos = mkv.find(b"\x15\x49\xa9\x66")
    mkv_tracks_pos = mkv.find(b"\x16\x54\xae\x6b")
    if mkv_info_pos < 0 or mkv_tracks_pos <= mkv_info_pos:
        raise ValueError("Info element not found in synthetic MKV")
    mkv_info_element = mkv[mkv_info_pos:mkv_tracks_pos]

    suite: dict[str, dict] = {}

    def add(filename: str, source: str, category: str, desc: str, payload: bytes):
        suite[filename] = {
            "file": filename,
            "source": source,
            "category": category,
            "mutation": desc,
            "bytes": payload,
            "size": len(payload),
            "sha256": sha256_bytes(payload),
        }

    # 1. Truncation
    add("mp4_trunc_header.mp4", "h264_aac_stereo.mp4", "truncation",
        "Truncated at 16 bytes (mid-ftyp header)", mutate_truncate(mp4, 16))
    add("mkv_trunc_header.mkv", "h264_aac_stereo.mkv", "truncation",
        "Truncated at 16 bytes (mid-EBML header)", mutate_truncate(mkv, 16))
    add("mp4_trunc_moov.mp4", "h264_aac_stereo.mp4", "truncation",
        "Truncated right before moov box", mutate_truncate(mp4, mp4_moov_pos))
    add("mkv_trunc_cluster.mkv", "h264_aac_stereo.mkv", "truncation",
        "Truncated right before first Cluster element", mutate_truncate(mkv, mkv_cluster_pos))
    add("mp4_trunc_mid.mp4", "h264_aac_stereo.mp4", "truncation",
        "Truncated at 50% length", mutate_truncate(mp4, len(mp4) // 2))
    add("mkv_trunc_mid.mkv", "h264_aac_stereo.mkv", "truncation",
        "Truncated at 50% length", mutate_truncate(mkv, len(mkv) // 2))

    # 2. Box / EBML length fields
    add("mp4_box_len_zero.mp4", "h264_aac_stereo.mp4", "length_fields",
        "ftyp box length set to 0 (extends to EOF)", mutate_mp4_box_length(mp4, b"ftyp", 0))
    add("mp4_box_len_huge.mp4", "h264_aac_stereo.mp4", "length_fields",
        "ftyp box length set to 0x7FFFFFFF (exceeds file)", mutate_mp4_box_length(mp4, b"ftyp", 0x7FFFFFFF))
    add("mkv_ebml_len_zero.mkv", "h264_aac_stereo.mkv", "length_fields",
        "EBML header element length vint set to 0", mutate_mkv_ebml_length_zero(mkv))
    add("mkv_ebml_len_huge.mkv", "h264_aac_stereo.mkv", "length_fields",
        "EBML header element length vint set to huge 64-bit value", mutate_mkv_ebml_length_huge(mkv))

    # 3. Deep nesting
    add("mp4_deep_nesting.mp4", "synthetic", "nesting",
        "150 levels of nested MP4 boxes", mutate_deep_nesting_mp4(150))
    add("mkv_deep_nesting.mkv", "synthetic", "nesting",
        "150 levels of nested EBML master elements", mutate_deep_nesting_mkv(150))

    # 4. Missing / duplicate elements
    add("mp4_missing_ftyp.mp4", "h264_aac_stereo.mp4", "elements",
        "Missing required ftyp box (starts at moov)", mutate_missing_element(mp4, 0, mp4_moov_pos))
    add("mkv_missing_ebml.mkv", "h264_aac_stereo.mkv", "elements",
        "Missing required EBML header (starts at Segment)", mutate_missing_element(mkv, 0, 40))
    add("mp4_dup_moov.mp4", "h264_aac_stereo.mp4", "elements",
        "Duplicated consecutive moov boxes",
        mutate_duplicate_element(mp4, mp4_moov_pos + mp4_moov_size, mp4_moov_box))
    add("mkv_dup_info.mkv", "h264_aac_stereo.mkv", "elements",
        "Duplicated Info element in Segment",
        mutate_duplicate_element(mkv, mkv_tracks_pos, mkv_info_element))

    # 5. Random byte flips (seeded)
    add("mp4_byte_flips.mp4", "h264_aac_stereo.mp4", "byte_flips",
        f"50 pseudo-random byte flips (seed={seed})", mutate_byte_flips(mp4, 50, seed))
    add("mkv_byte_flips.mkv", "h264_aac_stereo.mkv", "byte_flips",
        f"50 pseudo-random byte flips (seed={seed})", mutate_byte_flips(mkv, 50, seed))

    return suite


def probe_file(ffprobe: str, path: Path) -> tuple[int, str]:
    """Runs ffprobe on the file and returns (exit_code, first_line_of_error_or_warning)."""
    cmd = [ffprobe, "-v", "error", "-show_format", "-show_streams", str(path)]
    res = subprocess.run(cmd, capture_output=True, text=True)
    err = res.stderr.strip()
    first_err = err.splitlines()[0] if err else ""
    return res.returncode, first_err


def generate_hostile_set(out_dir: Path, synthetic_dir: Path, ffprobe: str, seed: int = DEFAULT_SEED,
                         quiet: bool = False) -> dict:
    """Generates all hostile files into out_dir and writes manifest.json."""
    out_dir.mkdir(parents=True, exist_ok=True)
    suite = build_hostile_suite(synthetic_dir, seed)
    records = []

    for filename, item in sorted(suite.items()):
        target = out_dir / filename
        target.write_bytes(item["bytes"])
        rc, err = probe_file(ffprobe, target)
        outcome = "malformed" if rc != 0 else "playable-with-errors"

        record = {
            "file": filename,
            "source": item["source"],
            "category": item["category"],
            "mutation": item["mutation"],
            "size": item["size"],
            "sha256": item["sha256"],
            "expected_outcome": outcome,
            "probe_rc": rc,
            "probe_error": err,
        }
        records.append(record)
        if not quiet:
            print(f"ok   {filename:<24} [{outcome:<20}] size={item['size']:<8} rc={rc}")

    manifest_data = {
        "generator": "scripts/corpus/hostile.py",
        "seed": seed,
        "count": len(records),
        "items": records,
    }
    manifest_path = out_dir / "manifest.json"
    manifest_path.write_text(json.dumps(manifest_data, indent=2) + "\n", encoding="utf-8")
    return manifest_data


def verify_hostile_set(out_dir: Path, synthetic_dir: Path, ffprobe: str, seed: int = DEFAULT_SEED) -> tuple[int, int]:
    """Verifies that hostile files exist, match SHA-256, and produce expected probe outcomes."""
    manifest_path = out_dir / "manifest.json"
    if not manifest_path.is_file():
        print(f"error: manifest not found at {manifest_path}", file=sys.stderr)
        return 0, 1

    manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
    ok = bad = 0

    for item in manifest.get("items", []):
        target = out_dir / item["file"]
        if not target.is_file():
            print(f"FAIL {item['file']}: file does not exist")
            bad += 1
            continue

        actual_sha = sha256_file(target)
        if actual_sha != item["sha256"].lower():
            print(f"FAIL {item['file']}: SHA-256 mismatch (expected {item['sha256']}, got {actual_sha})")
            bad += 1
            continue

        rc, err = probe_file(ffprobe, target)
        actual_outcome = "malformed" if rc != 0 else "playable-with-errors"
        if actual_outcome != item["expected_outcome"] or rc != item["probe_rc"]:
            print(f"FAIL {item['file']}: outcome mismatch (expected {item['expected_outcome']} rc={item['probe_rc']}, got {actual_outcome} rc={rc})")
            bad += 1
            continue

        print(f"ok   {item['file']:<24} verified ({actual_outcome})")
        ok += 1

    return ok, bad


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Generate or verify the hostile test media set.")
    ap.add_argument("--synthetic-dir", type=Path, default=DEFAULT_SYNTHETIC, help="synthetic media folder")
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT, help="hostile media folder")
    ap.add_argument("--ffprobe", default=find_reference_ffprobe())
    ap.add_argument("--expectations", type=Path, default=DEFAULT_EXPECTATIONS, help="expectations file")
    ap.add_argument("--write-expectations", action="store_true", help="regenerate the expectations file")
    ap.add_argument("--check-expectations", action="store_true", help="compare a fresh run with the file")
    ap.add_argument("--seed", type=int, default=DEFAULT_SEED, help="PRNG seed for deterministic byte flips")
    ap.add_argument("--verify", action="store_true", help="verify existing hostile files against manifest")
    ap.add_argument("--list", action="store_true", help="list hostile files from manifest")
    args = ap.parse_args(argv)

    if shutil.which(args.ffprobe) is None and not Path(args.ffprobe).is_file():
        print(f"error: ffprobe not found at '{args.ffprobe}'", file=sys.stderr)
        return 2

    start = time.monotonic()
    if args.write_expectations or args.check_expectations:
        actual = build_expectations(args.synthetic_dir, args.ffprobe, args.seed)
        if args.write_expectations:
            args.expectations.parent.mkdir(parents=True, exist_ok=True)
            args.expectations.write_text(json.dumps(actual, indent=2) + "\n", encoding="utf-8")
            print(f"wrote {args.expectations}: {len(actual['items'])} files")
            return 0
        if not args.expectations.is_file():
            print(f"error: {args.expectations} not found", file=sys.stderr)
            return 2
        problems = diff_expectations(json.loads(args.expectations.read_text(encoding="utf-8")), actual)
        for problem in problems:
            print(f"DIFF {problem}")
        print("expectations: " + ("equal" if not problems else f"{len(problems)} difference(s)"))
        return 1 if problems else 0

    if args.list:
        manifest_path = args.out / "manifest.json"
        if not manifest_path.is_file():
            print(f"error: manifest not found at {manifest_path}", file=sys.stderr)
            return 2
        manifest = json.loads(manifest_path.read_text(encoding="utf-8"))
        for item in manifest.get("items", []):
            print(f"{item['file']:<26} [{item['expected_outcome']:<20}] {item['mutation']}")
        return 0

    if args.verify:
        ok, bad = verify_hostile_set(args.out, args.synthetic_dir, args.ffprobe, args.seed)
        print(f"verify: {ok} ok, {bad} mismatches ({time.monotonic() - start:.1f} s)")
        return 1 if bad or ok == 0 else 0

    manifest = generate_hostile_set(args.out, args.synthetic_dir, args.ffprobe, args.seed)
    print(f"hostile: {len(manifest['items'])} generated into {args.out} ({time.monotonic() - start:.1f} s)")
    return 0


if __name__ == "__main__":
    sys.exit(main())
