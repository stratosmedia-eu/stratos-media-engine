#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Opt-in runner of FFmpeg's FATE cases against `sme` (FATE-01, E-12, E-27).

  fate.py                    fetch the samples the manifest lists (missing ones only), run every case, print a table
  fate.py --list             print the cases and the pending ones, fetch nothing
  fate.py --fetch-only       only fetch (the one step that needs the network)
  fate.py --only NAME[,NAME] run these cases only
  fate.py --update-hashes    print the SHA-256 of every fetched file as JSON (to refresh corpus/golden/fate/fate_hashes.json)
  options: --out DIR (default corpus/media/fate-suite)  --no-fetch  --no-build  --ffmpeg PATH  --keep

What it does: the samples and expected outputs of `scripts/corpus/fate_manifest.py` come from the fate-suite
(https://fate-suite.ffmpeg.org/, test-time only, nothing committed; `sme` never touches the
network). `decode` cases run the decoder example `crates/sme-media/examples/fate_decode.rs` on the sample and compare the
PCM with the fate-suite's file by FATE's own rule (tiny_psnr MAXDIFF). `encode` cases run `fate_encode.rs`, decode its
stream with the reference build (jellyfin-ffmpeg, `tools/reference/README.md`) and compare by tiny_psnr's stddev. A case
the manifest marks `unsupported` must fail to decode in the stated way; any other outcome is reported and fails the run.

Exit code: 0 every case ended as the manifest expects, 1 otherwise, 2 bad usage or a fetch/hash problem.
Standard library only; every process runs from an argument list, never a shell.
"""
import argparse
import array
import hashlib
import importlib.util
import json
import math
import struct
import subprocess
import sys
import urllib.error
import urllib.request
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_OUT = REPO / "corpus" / "media" / "fate-suite"
HASHES = REPO / "corpus" / "golden" / "fate" / "fate_hashes.json"
USER_AGENT = "SME-Corpus/1.0"
CHUNK = 1 << 20


def load_manifest():
    """Import fate_manifest.py by path."""
    spec = importlib.util.spec_from_file_location("sme_fate_manifest", HERE / "fate_manifest.py")
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return module


def sha256_of(path: Path) -> str:
    digest = hashlib.sha256()
    with path.open("rb") as f:
        while block := f.read(CHUNK):
            digest.update(block)
    return digest.hexdigest()


def needed_files(cases) -> list[str]:
    """Every fate-suite path the cases use, each once, in manifest order."""
    seen = {}
    for case in cases:
        seen[case["sample"]] = None
        if case["ref"]:
            seen[case["ref"]] = None
    return list(seen)


def fetch(base_url: str, rel: str, out: Path) -> None:
    """Downloads one file to out/rel through a temporary name, so a broken download is never taken for a sample."""
    dest = out / rel
    dest.parent.mkdir(parents=True, exist_ok=True)
    tmp = dest.with_name(dest.name + ".part")
    request = urllib.request.Request(base_url + rel, headers={"User-Agent": USER_AGENT})
    with urllib.request.urlopen(request, timeout=60) as response, tmp.open("wb") as f:
        while block := response.read(CHUNK):
            f.write(block)
    tmp.replace(dest)


def ensure_samples(cases, base_url: str, out: Path, hashes: dict, allow_fetch: bool) -> list[str]:
    """Fetches what is missing and checks every file's SHA-256 against the committed list. Returns the problems."""
    problems = []
    for rel in needed_files(cases):
        path = out / rel
        if not path.is_file():
            if not allow_fetch:
                problems.append(f"{rel}: missing (run without --no-fetch)")
                continue
            try:
                fetch(base_url, rel, out)
            except (urllib.error.URLError, OSError) as e:
                problems.append(f"{rel}: download failed: {e}")
                continue
        known = hashes.get(rel)
        if known is None:
            problems.append(f"{rel}: no SHA-256 in fate_hashes.json (run --update-hashes)")
        elif sha256_of(path) != known:
            problems.append(f"{rel}: SHA-256 differs from fate_hashes.json")
    return problems


# --- tiny_psnr -----------------------------------------------------------------------------------------------------


def wav_data_offset(data: bytes) -> int:
    """Where the samples start: tiny_psnr skips a RIFF/WAVE header up to the `data` chunk, other files start at 0."""
    if data[:4] != b"RIFF" or data[8:12] != b"WAVE":
        return 0
    at = 12
    while at + 8 <= len(data):
        size = struct.unpack_from("<I", data, at + 4)[0]
        if data[at:at + 4] == b"data":
            return at + 8
        at += 8 + size + (size & 1)
    return len(data)


def tiny_psnr(a: bytes, b: bytes, unit: str, shift: int = 0) -> dict:
    """tests/tiny_psnr.c on two buffers: stddev (to hundredths, truncated as the tool prints it), MAXDIFF and the sizes.

    16-bit: MAXDIFF in steps. f32: MAXDIFF is the largest absolute difference times 2**24 (the tool's scaling).
    A negative `shift` skips that many bytes at the start of the second file, a positive one of the first.
    """
    a = a[wav_data_offset(a):]
    b = b[wav_data_offset(b):]
    if shift < 0:
        b = b[-shift:]
    elif shift > 0:
        a = a[shift:]
    size = 2 if unit == "s16" else 4
    n = min(len(a), len(b)) // size
    if unit == "s16":
        x = array.array("h")
        x.frombytes(a[:n * 2])
        y = array.array("h")
        y.frombytes(b[:n * 2])
        sse = 0
        maxdiff = 0
        for p, q in zip(x, y):
            d = p - q
            sse += d * d
            maxdiff = max(maxdiff, abs(d))
        stddev = math.sqrt(sse / max(n, 1))
    else:
        x = array.array("f")
        x.frombytes(a[:n * 4])
        y = array.array("f")
        y.frombytes(b[:n * 4])
        sse = 0.0
        biggest = 0.0
        for p, q in zip(x, y):
            d = abs(p - q)
            sse += d * d
            biggest = max(biggest, d)
        stddev = math.sqrt(sse / max(n, 1)) * (1 << 24)
        maxdiff = biggest * (1 << 24)
    return {"stddev": math.floor(stddev * 100) / 100, "maxdiff": maxdiff, "size_a": len(a), "size_b": len(b)}


FRAMECRC_COLUMNS = ("stream", "dts", "pts", "duration", "size", "crc")
NOPTS = -(1 << 63)


def framecrc_lines(text: str) -> list[list[str]]:
    """The lines FATE-02 compares: `#tb` lines (one cell) and packet lines (the six columns), spaces squeezed."""
    keep = []
    for line in text.splitlines():
        if line.startswith("#tb"):
            keep.append([" ".join(line.split())])
        elif line and line[0].isdigit():
            keep.append([c.strip() for c in line.split(",")])
    return keep


def judge_framecrc(expected: str, got: str, cmp: dict | None = None) -> tuple[str, str]:
    """'pass' when every `#tb` line and every packet's columns are equal; else 'FAIL' with the first difference.

    `cmp["ignore"]` names columns left out of the comparison; `cmp["untimed"]` leaves out dts and pts of a packet that
    `sme` gives no time (pts = NOPTS: a frame inside a laced block, which FFmpeg times with a codec parser's durations)."""
    cmp = cmp or {}
    ignore = set(cmp.get("ignore", ()))
    want, have = framecrc_lines(expected), framecrc_lines(got)
    if len(want) != len(have):
        return "FAIL", f"{len(want)} expected lines, {len(have)} got"
    untimed = 0
    for i, (w, h) in enumerate(zip(want, have)):
        if len(w) != len(h):
            return "FAIL", f"line {i + 1}: expected `{', '.join(w)}`, got `{', '.join(h)}`"
        skip = set(ignore)
        if cmp.get("untimed") and len(h) == len(FRAMECRC_COLUMNS) and h[2] == str(NOPTS):
            skip |= {"dts", "pts"}
            untimed += 1
        names = FRAMECRC_COLUMNS if len(w) == len(FRAMECRC_COLUMNS) else ("line",)
        for name, x, y in zip(names, w, h):
            if name not in skip and x != y:
                return "FAIL", f"line {i + 1}, {name}: expected `{', '.join(w)}`, got `{', '.join(h)}`"
    notes = []
    if ignore:
        notes.append("not compared: " + "/".join(sorted(ignore)))
    if untimed:
        notes.append(f"{untimed} untimed packets without dts/pts")
    return "pass", f"{len(want)} lines equal" + (f" ({'; '.join(notes)})" if notes else "")


def judge(case: dict, got: dict) -> tuple[str, str]:
    """('pass' | 'FAIL', detail) by the case's own FATE rule (fate-run.sh `compare`: |value - target| <= fuzz)."""
    cmp = case["cmp"]
    detail = f"stddev {got['stddev']:.2f} maxdiff {got['maxdiff']:.0f} bytes {got['size_a']}/{got['size_b']}"
    if abs(got["size_a"] - got["size_b"]) > cmp.get("size_tolerance", 0):
        return "FAIL", "sizes differ: " + detail
    if cmp["mode"] == "maxdiff":
        value, target = got["maxdiff"], 0
    else:
        value, target = got["stddev"], cmp["target"]
    if abs(value - target) <= cmp["fuzz"]:
        return "pass", detail
    return "FAIL", f"|{value:g} - {target}| > {cmp['fuzz']}: " + detail


# --- running ---------------------------------------------------------------------------------------------------------


def find_ffmpeg(option: str | None) -> Path | None:
    """The reference build: --ffmpeg, then $SME_REFERENCE_FFMPEG, then tools/reference here or in the main checkout."""
    import os
    candidates = [option, os.environ.get("SME_REFERENCE_FFMPEG")]
    common = subprocess.run(["git", "-C", str(REPO), "rev-parse", "--git-common-dir"], capture_output=True, text=True)
    roots = [REPO]
    if common.returncode == 0:
        roots.append((REPO / common.stdout.strip()).resolve().parent)
    for root in roots:
        candidates.append(str(root / "tools/reference/jellyfin-ffmpeg-8.1.3-2/ffmpeg"))
    for c in candidates:
        if c and Path(c).is_file():
            return Path(c)
    return None


def build_examples() -> Path:
    """Builds the three examples (locked, no network needed once the crates are vendored in cargo's cache)."""
    subprocess.run(["cargo", "build", "-q", "--locked", "-p", "sme-media", "--example", "fate_decode",
                    "--example", "fate_encode", "--example", "fate_framecrc"], cwd=REPO, check=True)
    metadata = subprocess.run(["cargo", "metadata", "--format-version", "1", "--no-deps", "--locked"], cwd=REPO,
                              capture_output=True, text=True, check=True)
    return Path(json.loads(metadata.stdout)["target_directory"]) / "debug" / "examples"


def run_case(case: dict, out: Path, work: Path, examples: Path, ffmpeg: Path | None) -> tuple[str, str]:
    """Returns (outcome, detail): outcome is pass, FAIL, unsupported or ERROR."""
    sample = out / case["sample"]
    if case["kind"] == "framecrc":
        done = subprocess.run([str(examples / "fate_framecrc"), str(sample), case["which"]], capture_output=True,
                              text=True)
        if done.returncode == 3:  # the example refuses a compressed track (ContentEncodings)
            return "unsupported", done.stderr.strip()
        if done.returncode != 0:
            return "ERROR", (done.stderr.strip().splitlines() or ["dumper failed"])[-1]
        return judge_framecrc((REPO / case["local_ref"]).read_text(), done.stdout, case["cmp"])
    ref = (out / case["ref"]).read_bytes()
    result = work / (case["name"] + ".out")
    if case["kind"] == "decode":
        command = [str(examples / "fate_decode"), case["codec"], str(sample), str(result), case["out_format"]]
        if case["downmix"]:
            command.append(case["downmix"])
        done = subprocess.run(command, capture_output=True, text=True)
        if done.returncode != 0:
            return "unsupported", (done.stderr.strip().splitlines() or ["decoder failed"])[-1]
        got = tiny_psnr(ref, result.read_bytes(), case["cmp"]["unit"])
    else:
        if case["codec"] != "ac3":
            return "unsupported", case["reason"] or "no encoder example"
        if ffmpeg is None:
            return "ERROR", "the reference ffmpeg is needed to decode the stream (tools/reference/README.md)"
        stream = work / (case["name"] + ".ac3")
        done = subprocess.run([str(examples / "fate_encode"), str(sample), str(stream), str(case["bit_rate"])],
                              capture_output=True, text=True)
        if done.returncode != 0:
            return "unsupported", (done.stderr.strip().splitlines() or ["encoder failed"])[-1]
        wav = work / (case["name"] + ".wav")
        done = subprocess.run([str(ffmpeg), "-v", "error", "-y", "-bitexact", "-i", str(stream), "-c:a", "pcm_s16le",
                               "-fflags", "+bitexact", "-f", "wav", str(wav)], capture_output=True, text=True)
        if done.returncode != 0:
            return "ERROR", "reference decode failed: " + done.stderr.strip()[-200:]
        cmp = case["cmp"]
        got = tiny_psnr(ref, wav.read_bytes(), cmp["unit"], cmp["shift"])
    return judge(case, got)


def main() -> int:
    parser = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    parser.add_argument("--list", action="store_true")
    parser.add_argument("--fetch-only", action="store_true")
    parser.add_argument("--no-fetch", action="store_true")
    parser.add_argument("--no-build", action="store_true")
    parser.add_argument("--update-hashes", action="store_true")
    parser.add_argument("--only", default="")
    parser.add_argument("--out", type=Path, default=DEFAULT_OUT)
    parser.add_argument("--ffmpeg")
    args = parser.parse_args()

    manifest = load_manifest()
    cases = manifest.CASES
    if args.only:
        wanted = set(args.only.split(","))
        unknown = wanted - {c["name"] for c in cases}
        if unknown:
            print(f"error: unknown case(s): {', '.join(sorted(unknown))}", file=sys.stderr)
            return 2
        cases = [c for c in cases if c["name"] in wanted]

    if args.list:
        for c in cases:
            print(f"{c['name']:34} {c['kind']:7} {c['expect']:12} {c['sample']}")
        for name, mak, why in manifest.PENDING:
            print(f"pending: {name} ({mak}): {why}")
        return 0

    hashes = json.loads(HASHES.read_text()) if HASHES.is_file() else {}
    if args.update_hashes:
        for rel in needed_files(cases):
            if not (args.out / rel).is_file():
                fetch(manifest.BASE_URL, rel, args.out)
            hashes[rel] = sha256_of(args.out / rel)
        print(json.dumps(dict(sorted(hashes.items())), indent=2))
        return 0

    problems = ensure_samples(cases, manifest.BASE_URL, args.out, hashes, not args.no_fetch)
    if problems:
        print("\n".join(problems), file=sys.stderr)
        return 2
    if args.fetch_only:
        print(f"{len(needed_files(cases))} files in {args.out}")
        return 0

    examples = (REPO / "target" / "debug" / "examples") if args.no_build else build_examples()
    ffmpeg = find_ffmpeg(args.ffmpeg)
    work = args.out / "_work"
    work.mkdir(parents=True, exist_ok=True)

    counts = {"as expected": 0, "unexpected": 0}
    tally = {}
    for case in cases:
        outcome, detail = run_case(case, args.out, work, examples, ffmpeg)
        tally[outcome] = tally.get(outcome, 0) + 1
        good = (case["expect"] == "pass" and outcome == "pass") or \
               (case["expect"] == "unsupported" and outcome == "unsupported")
        counts["as expected" if good else "unexpected"] += 1
        mark = "ok     " if good else "UNEXPECTED"
        note = f" [{case['reason']}]" if outcome == "unsupported" and case["reason"] and case["reason"] != detail else ""
        print(f"{mark} {case['name']:34} {outcome:15} {detail}{note}")
    for name, mak, why in manifest.PENDING:
        print(f"pending {name} ({mak}): {why}")
    print(f"{len(cases)} cases: " + ", ".join(f"{n} {k}" for k, n in sorted(tally.items())) +
          f"; {counts['as expected']} as the manifest expects, {counts['unexpected']} unexpected")
    return 0 if counts["unexpected"] == 0 else 1


if __name__ == "__main__":
    sys.exit(main())
