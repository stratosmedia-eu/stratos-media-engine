#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Comparison harness skeleton (PREP-S02): engine-agnostic comparison of probe JSON and packet lists.

  compare.py probe EXPECTED.json ACTUAL.json [--ignore PATH_GLOB ...] [--tolerance FIELD=VALUE ...]
  compare.py packets EXPECTED.json ACTUAL.json [--ts-tolerance N] [--size-tolerance N] [--keyframe-only]

Probe files are ffprobe `-print_format json` documents; fields are compared by dotted path (`streams[0].width`,
`format.tags.title`). A tolerance is a field name (last path part) with an absolute allowance for numbers, also when
they are printed as strings ("3.008000"); a value ending in `%` is relative (`bit_rate=5%`). Packet files are either a
list or an object with a "packets" list (corpus/golden/hls/<id>/packets.json): per stream the packets are compared in
order on pts, dts, duration, size, flags and, when both sides have one, hash/md5/sha256.

Standard library only. Exit code: 0 equal, 1 differences (printed one per line), 2 bad usage or unreadable input.
"""
import argparse
import fnmatch
import json
import sys
from dataclasses import dataclass
from pathlib import Path

# Defaults chosen from the golden probe files: timestamps and durations are printed with microsecond precision,
# the bit rate of a muxer differs by its overhead. Everything else is exact.
DEFAULT_TOLERANCES = {"start_time": 0.001, "duration": 0.001, "bit_rate": "5%", "size": "1%"}
PACKET_NUMERIC_FIELDS = ("pts", "dts", "duration")
PACKET_HASH_FIELDS = ("hash", "md5", "sha256")


@dataclass(frozen=True)
class Difference:
    """One mismatch: where, what was expected, what was found."""
    path: str
    expected: object
    actual: object

    def __str__(self) -> str:
        return f"{self.path}: expected {self.expected!r}, got {self.actual!r}"


def parse_tolerance(value) -> tuple[float, bool]:
    """(amount, relative) from 0.001 or '5%'."""
    if isinstance(value, str) and value.endswith("%"):
        return float(value[:-1]) / 100.0, True
    return float(value), False


def as_number(value):
    """A float for numbers and numeric strings (not bool), else None."""
    if isinstance(value, bool):
        return None
    if isinstance(value, (int, float)):
        return float(value)
    if isinstance(value, str):
        try:
            return float(value)
        except ValueError:
            return None
    return None


def within(expected, actual, tolerance) -> bool:
    """True when two numbers (or numeric strings) are equal within a tolerance (amount, relative)."""
    a, b = as_number(expected), as_number(actual)
    if a is None or b is None:
        return False
    amount, relative = tolerance
    allowed = abs(a) * amount if relative else amount
    return abs(a - b) <= allowed


def compare_values(path: str, expected, actual, tolerances: dict, ignore: list, out: list) -> None:
    """Recursive comparison; objects by key, lists by position."""
    if any(fnmatch.fnmatchcase(path, pattern) for pattern in ignore):
        return
    if isinstance(expected, dict) and isinstance(actual, dict):
        for key in expected:
            sub = f"{path}.{key}" if path else key
            if key not in actual:
                if not any(fnmatch.fnmatchcase(sub, pattern) for pattern in ignore):
                    out.append(Difference(sub, expected[key], "<missing>"))
            else:
                compare_values(sub, expected[key], actual[key], tolerances, ignore, out)
        for key in actual:
            sub = f"{path}.{key}" if path else key
            if key not in expected and not any(fnmatch.fnmatchcase(sub, pattern) for pattern in ignore):
                out.append(Difference(sub, "<missing>", actual[key]))
    elif isinstance(expected, list) and isinstance(actual, list):
        if len(expected) != len(actual):
            out.append(Difference(f"{path}.length", len(expected), len(actual)))
        for n, (e, a) in enumerate(zip(expected, actual)):
            compare_values(f"{path}[{n}]", e, a, tolerances, ignore, out)
    elif expected != actual:
        field = path.rsplit(".", 1)[-1]
        if field in tolerances and within(expected, actual, tolerances[field]):
            return
        out.append(Difference(path, expected, actual))


def compare_probe(expected: dict, actual: dict, ignore=(), tolerances=None) -> list[Difference]:
    """Field-by-field comparison of two ffprobe JSON documents."""
    merged = {k: parse_tolerance(v) for k, v in {**DEFAULT_TOLERANCES, **(tolerances or {})}.items()}
    out: list[Difference] = []
    compare_values("", expected, actual, merged, list(ignore), out)
    return out


def packet_list(document) -> list[dict]:
    """The packets of a list or of an object with a "packets" list."""
    packets = document.get("packets") if isinstance(document, dict) else document
    if not isinstance(packets, list):
        raise ValueError("no packet list")
    return packets


def by_stream(packets: list[dict]) -> dict:
    streams: dict = {}
    for packet in packets:
        streams.setdefault(packet.get("stream_index", 0), []).append(packet)
    return streams


def compare_packets(expected, actual, ts_tolerance: int = 0, size_tolerance: int = 0,
                    keyframe_only: bool = False) -> list[Difference]:
    """Compare two packet lists per stream, in order: pts/dts/duration within ts_tolerance (ticks), size within
    size_tolerance (bytes), flags exact (or only the keyframe flag), hash fields when both sides have them."""
    out: list[Difference] = []
    exp_streams, act_streams = by_stream(packet_list(expected)), by_stream(packet_list(actual))
    for index in sorted(set(exp_streams) | set(act_streams)):
        e_list, a_list = exp_streams.get(index, []), act_streams.get(index, [])
        if len(e_list) != len(a_list):
            out.append(Difference(f"stream {index}: packet count", len(e_list), len(a_list)))
        for n, (e, a) in enumerate(zip(e_list, a_list)):
            where = f"stream {index} packet {n}"
            for field in PACKET_NUMERIC_FIELDS:
                if field in e or field in a:
                    if not within(e.get(field), a.get(field), (ts_tolerance, False)) and e.get(field) != a.get(field):
                        out.append(Difference(f"{where}.{field}", e.get(field), a.get(field)))
            if not within(e.get("size"), a.get("size"), (size_tolerance, False)):
                out.append(Difference(f"{where}.size", e.get("size"), a.get("size")))
            e_flags, a_flags = e.get("flags"), a.get("flags")
            if keyframe_only:
                e_flags = e_flags[:1] if e_flags else e_flags
                a_flags = a_flags[:1] if a_flags else a_flags
            if e_flags != a_flags:
                out.append(Difference(f"{where}.flags", e.get("flags"), a.get("flags")))
            for field in PACKET_HASH_FIELDS:
                if field in e and field in a and e[field] != a[field]:
                    out.append(Difference(f"{where}.{field}", e[field], a[field]))
    return out


def load_json(path: str):
    try:
        return json.loads(Path(path).read_text(encoding="utf-8"))
    except (OSError, ValueError) as err:
        raise SystemExit(f"compare: cannot read {path}: {err}") from err


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Compare probe JSON or packet lists (engine-agnostic).")
    sub = ap.add_subparsers(dest="command", required=True)
    probe = sub.add_parser("probe", help="two ffprobe JSON documents")
    probe.add_argument("expected")
    probe.add_argument("actual")
    probe.add_argument("--ignore", action="append", default=[], metavar="GLOB", help="dotted path glob to skip")
    probe.add_argument("--tolerance", action="append", default=[], metavar="FIELD=VALUE",
                       help="allowance for a field, absolute or N%%")
    packets = sub.add_parser("packets", help="two packet lists")
    packets.add_argument("expected")
    packets.add_argument("actual")
    packets.add_argument("--ts-tolerance", type=int, default=0, help="ticks allowed on pts, dts and duration")
    packets.add_argument("--size-tolerance", type=int, default=0, help="bytes allowed on size")
    packets.add_argument("--keyframe-only", action="store_true", help="compare only the keyframe flag")
    try:
        args = ap.parse_args(argv)
    except SystemExit as err:
        return 2 if err.code else 0
    try:
        expected, actual = load_json(args.expected), load_json(args.actual)
        if args.command == "probe":
            tolerances = dict(item.split("=", 1) for item in args.tolerance)
            diffs = compare_probe(expected, actual, args.ignore, tolerances)
        else:
            diffs = compare_packets(expected, actual, args.ts_tolerance, args.size_tolerance, args.keyframe_only)
    except (ValueError, SystemExit) as err:
        print(err if isinstance(err, ValueError) else err.code, file=sys.stderr)
        return 2
    for diff in diffs:
        print(diff)
    print(f"{'equal' if not diffs else str(len(diffs)) + ' difference(s)'}")
    return 1 if diffs else 0


if __name__ == "__main__":
    sys.exit(main())
