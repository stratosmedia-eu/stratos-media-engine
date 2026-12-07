#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Writes RELEASE.md for a release archive to stdout.

Usage: release_notes.py <repo-root> <version> <rid> <commit> <date>

What `sme` serves itself is read from the source, not typed here: the command families are the variants of
`Family` in crates/sme-cli/src/route.rs (with their doc comments), and the format and codec rows by status are counted
from docs/COVERAGE.md.
"""
import re
import sys
from collections import Counter
from pathlib import Path


def families(route: str) -> list[tuple[str, str]]:
    body = re.search(r"pub enum Family \{(.*?)\n\}", route, re.S)
    if not body:
        raise SystemExit("route.rs: no `enum Family`")
    out, doc = [], []
    for line in body.group(1).splitlines():
        line = line.strip()
        if line.startswith("///"):
            doc.append(line[3:].strip())
        elif re.fullmatch(r"\w+,", line):
            out.append((line[:-1], " ".join(doc)))
            doc = []
    return out


STATUS_ORDER = ("served", "built", "called", "planned", "later", "no")


def coverage(text: str) -> Counter:
    """Rows per status word, for every table that has a `Status` column."""
    counts: Counter = Counter()
    status_at = None
    for line in text.splitlines():
        if not line.startswith("|"):
            status_at = None
            continue
        cells = [c.strip() for c in re.split(r"(?<!\\)\|", line.strip().strip("|"))]
        if "Status" in cells:
            status_at = cells.index("Status")
        elif (
            status_at is not None
            and status_at < len(cells)
            and not all(c and set(c) <= set("-: ") for c in cells)
        ):
            word = re.sub(r"\s*\(.*\)", "", cells[status_at]).strip("*` ").lower()
            counts[word] += 1
    return counts


def _status_sort_key(item: tuple[str, int]) -> tuple[int, str]:
    status = item[0]
    rank = STATUS_ORDER.index(status) if status in STATUS_ORDER else len(STATUS_ORDER)
    return (rank, status)


def notes(root: Path, version: str, rid: str, commit: str, date: str) -> str:
    fams = families((root / "crates/sme-cli/src/route.rs").read_text(encoding="utf-8"))
    counts = coverage((root / "docs/COVERAGE.md").read_text(encoding="utf-8"))
    lines = [
        "<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->",
        "<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->",
        "",
        f"# Stratos Media Engine {version} ({rid})",
        "",
        f"- Version: {version}",
        f"- Commit: {commit}",
        f"- Date: {date}",
        "",
        "## Programs in this archive",
        "",
        "- `sme`: main program (`sme …`, or `sme probe …` for probe commands).",
        "- `sme-probe`: second copy of the same program that starts directly in probe mode.",
        "",
        "## What `sme` serves itself",
        "",
        "Command families `sme` answers with its own code; every other command is passed to a real FFmpeg (the fallback):",
        "",
    ]
    lines += [f"- `{name}`: {doc}" for name, doc in fams]
    served = root / "docs/SERVED.md"
    if served.is_file():
        # The measured scope, kept by hand: the families above say what `sme` recognises, this says what it serves.
        body = served.read_text(encoding="utf-8").split("\n")
        body = [line for line in body if not line.startswith("<!--")]
        lines += ["", *[("#" + line) if line.startswith("# ") else line for line in body]]
    lines += [
        "",
        "`docs/COVERAGE.md` rows by status in this version: "
        + ", ".join(f"{n} {status}" for status, n in sorted(counts.items(), key=_status_sort_key))
        + ".",
        "",
        "## Environment",
        "",
        "- `SME_FFMPEG_PATH`: the FFmpeg `sme` hands commands to that it does not serve itself (required for those).",
        "- `SME_FFPROBE_PATH`: the ffprobe for probe commands `sme` does not serve itself.",
        "- `SME_REPORT`: a file that gets one JSON line per run saying whether `sme` served the command or fell back "
        "(no paths or arguments in clear text).",
        "",
        "## What `sme` prints when it serves",
        "",
        "When `sme` serves a command itself it prints nothing on stderr and stdout (the direct-stream HLS command writes its "
        "files; a probe prints its JSON). FFmpeg would print its banner, the stream mapping and `frame=...` progress lines "
        "on stderr unless `-hide_banner`, `-nostats` or `-loglevel` say otherwise. A server that reads progress from "
        "stderr must treat a silent run that exits 0 and has written its playlist as finished. The options "
        "`-hide_banner`, `-nostats`, `-v`/`-loglevel` (quiet to info) and, before `-i`, `-analyzeduration`, `-probesize` "
        "and `-fflags +genpts` do not stop `sme` from serving; `-progress`, `-stats` and other `-fflags` values hand the "
        "command to FFmpeg.",
        "",
        "`sme` never contacts the network and never searches `PATH` for a program named like itself.",
        "",
    ]
    return "\n".join(lines)


def main() -> None:
    if len(sys.argv) != 6:
        raise SystemExit(__doc__)
    root, version, rid, commit, date = sys.argv[1:]
    sys.stdout.write(notes(Path(root), version, rid, commit, date))


if __name__ == "__main__":
    main()
