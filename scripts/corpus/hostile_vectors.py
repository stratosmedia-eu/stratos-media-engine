#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""The measured SPS vectors of the calibrations as small hostile MP4 files (CORPUS-03).

The calibration runs (against the reference) found inputs where two ports of FFmpeg's
H.264 and HEVC parameter-set readers disagree, and measured what the reference ffprobe does with each. This module turns
every such vector into a file of a few hundred bytes (an MP4 with one video track whose `avcC` or `hvcC` holds the
vector) so that the vectors are seeds for the fuzz targets and a test input for the probe, not rows in a TSV.

  hostile_vectors.py --out DIR [--ffprobe PATH]   write the files and DIR/manifest.json (reference verdict per file)
  hostile_vectors.py --check DIR [--ffprobe PATH] regenerate in a temporary folder and compare with DIR/manifest.json

Each manifest item: `file`, `sha256`, `size`, `set` (the spike folder), `codec` (h264 | hevc), `record` (what the vector
was: `avcC`, `hvcC`, or a bare `sps` NAL that the file wraps in a record), `reference` (the reference ffprobe's exit code,
`verdict` = `kept` when it reports a profile or pixel format for the stream, else `refused`, and the stream fields it
printed). The vectors are deduplicated by their bytes. Standard library only; processes run from argument lists.
Exit code: 0 ok, 1 a difference (--check), 2 bad usage or missing input.
"""
import argparse
import csv
import hashlib
import json
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_MANIFEST_DIR = REPO / "corpus" / "golden" / "hostile" / "vectors"
MAX_FILE = 64 * 1024  # the card's limit for a committed hostile file

PATH_AVCC = (b"moov", b"trak", b"mdia", b"minf", b"stbl", b"stsd", b"avc1", b"avcC")
SKIP = {b"stsd": 8, b"avc1": 78}


def find_box(buf: bytes, start: int, end: int, name: bytes):
    """(offset, size) of the first box `name` between start and end, or None; walks sibling boxes only."""
    i = start
    while i + 8 <= end:
        size = int.from_bytes(buf[i:i + 4], "big")
        if size < 8:
            return None
        if buf[i + 4:i + 8] == name:
            return i, size
        i += size
    return None


def avcc_chain(buf: bytes):
    """Offsets of moov ... avcC (the boxes on the way down to the first `avcC`), or None."""
    chain, start, end = [], 0, len(buf)
    for name in PATH_AVCC:
        hit = find_box(buf, start, end, name)
        if hit is None:
            return None
        chain.append(hit[0])
        start, end = hit[0] + 8 + SKIP.get(name, 0), hit[0] + hit[1]
    return chain


def shift_chunk_offsets(buf: bytearray, moov: int, delta: int) -> None:
    """After the avcC grew by `delta` bytes, chunk offsets that point behind the `moov` box move with the data."""
    moov_end = moov + int.from_bytes(buf[moov:moov + 4], "big")
    at = moov
    while True:
        at = buf.find(b"stco", at + 1, moov_end)
        if at < 0:
            return
        count = int.from_bytes(buf[at + 8:at + 12], "big")
        for k in range(min(count, (moov_end - at - 12) // 4)):
            pos = at + 12 + 4 * k
            offset = int.from_bytes(buf[pos:pos + 4], "big")
            if offset >= moov_end - delta:  # a chunk behind the old moov
                buf[pos:pos + 4] = (offset + delta).to_bytes(4, "big")


def with_avcc(data: bytes, payload: bytes) -> bytes | None:
    """`data` with its first avcC box's payload replaced; the sizes of the boxes above it follow. None without avcC."""
    chain = avcc_chain(data)
    if chain is None:
        return None
    at = chain[-1]
    size = int.from_bytes(data[at:at + 4], "big")
    delta = len(payload) - (size - 8)
    out = bytearray(data[:at + 8] + payload + data[at + size:])
    for i in chain:
        out[i:i + 4] = (int.from_bytes(out[i:i + 4], "big") + delta).to_bytes(4, "big")
    if delta and chain[0] < len(data) and data.find(b"mdat") > chain[0]:  # moov before mdat
        shift_chunk_offsets(out, chain[0], delta)
    return bytes(out)


def first_avcc_sps(data: bytes):
    chain = avcc_chain(data)
    if chain is None:
        return None
    rec = data[chain[-1] + 8:chain[-1] + int.from_bytes(data[chain[-1]:chain[-1] + 4], "big")]
    length = int.from_bytes(rec[6:8], "big")
    return rec, rec[8:8 + length]


def hvcc_records(data: bytes):
    """Every hvcC payload of the file."""
    at = data.find(b"hvcC")
    while at >= 4:
        size = int.from_bytes(data[at - 4:at], "big")
        if size >= 8 and at - 4 + size <= len(data):
            yield data[at + 4:at - 4 + size]
        at = data.find(b"hvcC", at + 4)


def hevc_sps(record: bytes):
    """The first SPS NAL (type 33) of an hvcC payload, or None."""
    try:
        p = 23
        for _ in range(record[22]):
            kind = record[p] & 0x3F
            n = int.from_bytes(record[p + 1:p + 3], "big")
            p += 3
            for _ in range(n):
                length = int.from_bytes(record[p:p + 2], "big")
                p += 2
                if kind == 33:
                    return record[p:p + length]
                p += length
    except IndexError:
        return None
    return None


def bit_distance(a: bytes, b: bytes) -> int:
    return sum(bin(x ^ y).count("1") for x, y in zip(a, b))


def hevc_pool(root: Path):
    pool = []
    for path in sorted((root / "crates" / "sme-media" / "tests" / "fixtures").rglob("*.mp4")):
        data = path.read_bytes()
        for rec in hvcc_records(data):
            pool.append((path, data, rec, hevc_sps(rec)))
    return pool


def read_tsv(path: Path):
    with path.open(newline="", encoding="utf-8") as f:
        yield from csv.DictReader(f, delimiter="\t")


def vectors(root: Path):
    """Yields (set, codec, record, bytes, fixture path or None) for every vector of the spike folders, in file order.

    H.264 vectors of ACAL, ACAL2, OCAL and XCAL are SPS NALs for the fixture the spike measured them in; HYCAL's are `avcC`
    records (sets `cuts`, `bytes`) or SPS NALs (`flips`) for any fixture with an `avcC`; HEVC vectors are `hvcC` records (set
    `bytes`) or SPS NALs (`flips`), put into the closest fixture of the same length as the calibration `measure.py` does."""
    for name in ("ACAL-cmp", "ACAL2-cmp", "OCAL-cmp", "XCAL-cmp"):
        for row in read_tsv(root / "spikes" / name / "vectors.tsv"):
            yield name, "h264", "sps", bytes.fromhex(row["nal_hex"]), root / row["fixture"]
    for row in read_tsv(root / "spikes" / "HYCAL-cmp" / "measured.tsv"):
        raw = bytes.fromhex(row["input_hex"])
        yield "HYCAL-cmp", "h264", ("sps" if row["set"] == "flips" else "avcC"), raw, \
            root / "crates" / "sme-media" / "tests" / "fixtures" / "h264_aac_gop.mp4"
    for row in read_tsv(root / "spikes" / "ACAL3-cmp" / "vectors.tsv"):
        yield "ACAL3-cmp", "hevc", ("sps" if row["set"] == "flips" else "hvcC"), bytes.fromhex(row["hex"]), None


def build_file(root: Path, pool, codec: str, record: str, raw: bytes, fixture: Path | None) -> bytes | None:
    """The fixture with the vector in place of its SPS or parameter-set record; None when no fixture fits."""
    if codec == "h264":
        data = fixture.read_bytes()
        found = first_avcc_sps(data)
        if found is None:
            return None
        rec, sps = found
        if record == "avcC":
            return with_avcc(data, raw)
        return with_avcc(data, rec[:6] + len(raw).to_bytes(2, "big") + raw + rec[8 + len(sps):])
    best = None
    for path, data, rec, nal in pool:
        orig = nal if record == "sps" else rec
        if orig is None or len(orig) != len(raw):
            continue
        d = bit_distance(orig, raw)
        if best is None or d < best[0]:
            best = (d, data, orig)
    return None if best is None else best[1].replace(best[2], raw)


def reference_verdict(ffprobe: str, path: Path) -> dict:
    run = subprocess.run([ffprobe, "-v", "error", "-show_streams", "-of", "json", str(path)], capture_output=True, text=True)
    streams = json.loads(run.stdout or "{}").get("streams", []) if run.returncode == 0 else []
    s = streams[0] if streams else {}
    kept = bool(s.get("profile") or s.get("pix_fmt"))
    return {"exit_code": run.returncode, "verdict": "kept" if kept else "refused", "streams": len(streams),
            "profile": s.get("profile"), "width": s.get("width"), "height": s.get("height"), "pix_fmt": s.get("pix_fmt")}


def generate(out: Path, ffprobe: str, root: Path = REPO) -> dict:
    out.mkdir(parents=True, exist_ok=True)
    seen: dict[tuple, str] = {}
    items = []
    counters: dict[str, int] = {}
    pool = hevc_pool(root)
    skipped = 0
    for vec_set, codec, record, raw, fixture in vectors(root):
        key = (codec, record, raw, str(fixture))
        if key in seen:
            continue
        data = build_file(root, pool, codec, record, raw, fixture)
        if data is None:
            skipped += 1
            continue
        counters[vec_set] = counters.get(vec_set, 0) + 1
        name = f"{vec_set.lower().replace('-cmp', '')}_{counters[vec_set]:03d}_{codec}_{record.lower()}.mp4"
        seen[key] = name
        if len(data) > MAX_FILE:
            raise ValueError(f"{name}: {len(data)} bytes, over the {MAX_FILE} byte limit")
        (out / name).write_bytes(data)
        items.append({"file": name, "set": vec_set, "codec": codec, "record": record, "size": len(data),
                      "sha256": hashlib.sha256(data).hexdigest(), "vector_hex": raw.hex(),
                      "reference": reference_verdict(ffprobe, out / name)})
    ver = subprocess.run([ffprobe, "-version"], capture_output=True, text=True).stdout.splitlines()[:1]
    manifest = {"generator": "scripts/corpus/hostile_vectors.py", "reference": ver[0] if ver else "",
                "command": "ffprobe -v error -show_streams -of json <file>", "count": len(items), "vectors_without_fixture": skipped,
                "items": items}
    (out / "manifest.json").write_text(json.dumps(manifest, indent=1) + "\n", encoding="utf-8")
    return manifest


def diff(expected: dict, actual: dict) -> list[str]:
    exp = {i["file"]: i for i in expected["items"]}
    act = {i["file"]: i for i in actual["items"]}
    problems = [f"{n}: {'not generated' if n not in act else 'not in the committed manifest'}" for n in sorted(set(exp) ^ set(act))]
    for name in sorted(set(exp) & set(act)):
        for field in ("sha256", "reference"):
            if exp[name][field] != act[name][field]:
                problems.append(f"{name}: {field} expected {exp[name][field]!r}, got {act[name][field]!r}")
    return problems


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--out", type=Path, help="write the files and the manifest here")
    ap.add_argument("--check", type=Path, nargs="?", const=DEFAULT_MANIFEST_DIR, help="compare with this folder's manifest")
    ap.add_argument("--ffprobe", default="ffprobe")
    args = ap.parse_args(argv)
    if args.out:
        m = generate(args.out, args.ffprobe)
        kept = sum(1 for i in m["items"] if i["reference"]["verdict"] == "kept")
        print(f"hostile vectors: {m['count']} files into {args.out} ({kept} kept, {m['count'] - kept} refused by the reference)")
        return 0
    if args.check:
        committed = args.check / "manifest.json"
        if not committed.is_file():
            print(f"error: {committed} not found", file=sys.stderr)
            return 2
        with tempfile.TemporaryDirectory(prefix="sme-hostile-vec-") as tmp:
            actual = generate(Path(tmp), args.ffprobe)
        problems = diff(json.loads(committed.read_text(encoding="utf-8")), actual)
        for p in problems:
            print(f"DIFF {p}")
        print("vectors: " + ("equal" if not problems else f"{len(problems)} difference(s)"))
        return 1 if problems else 0
    ap.print_usage(sys.stderr)
    return 2


if __name__ == "__main__":
    sys.exit(main())
