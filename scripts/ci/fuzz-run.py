#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Runs every fuzz target of fuzz/ for a fixed time, one at a time, and writes a summary (CI-04, E-27).

  fuzz-run.py [--seconds N | --budget-hours H] [--only a,b] [--out DIR] [--max-load L] [--force] [--list] [--dry-run]

Meant for the weekly local night run: one session, nothing else building. Without `--seconds` the time per target is
the budget (default 8 hours) divided by the number of targets, at least 10 seconds. Each target runs as
`cargo +nightly fuzz run <target> -- -max_total_time=<N>` inside fuzz/ (`cargo fuzz` needs the nightly toolchain and
libFuzzer, fuzz/README.md), its log goes to `<out>/logs/<target>.log`.

Refuses to start (exit 2, `--force` overrides) when the 1-minute load average is above `--max-load` (default 4.0) or
another cargo, rustc or rust-analyzer process is running: the machine is shared, and a fuzz run on a loaded one finds
nothing and slows the others.

Per target the summary has the runs (libFuzzer's `Done N runs`), the new corpus files, and the crashes, hangs and
out-of-memory inputs: a file `crash-*`, `timeout-*` or `oom-*` that appeared in `fuzz/artifacts/<target>/` is copied to
`<out>/crashes/<target>/` and minimised with `cargo fuzz tmin` (best effort, 60 s). A crash is a failing exit code of this
script (1). The fix card adds the minimised input as a regression test (security.md "Fuzzing").

Output: `<out>/summary.md` (default `fuzz/runs/<UTC date>/`, git-ignored with the rest of fuzz run output) and the same table on
stdout. Standard library only; every process runs from an argument list, never a shell.
Exit code: 0 run finished without a crash, 1 at least one crash, hang or out-of-memory input, 2 refused or bad usage.
"""
import argparse
import datetime
import os
import re
import shutil
import subprocess
import sys
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
FUZZ = REPO / "fuzz"
DEFAULT_BUDGET_HOURS = 8.0
MIN_SECONDS = 10
DEFAULT_MAX_LOAD = 4.0
TMIN_SECONDS = 60
BUSY_PROGRAMS = ("cargo", "rustc", "rust-analyzer", "clang", "cc1plus", "ld")
CRASH_PREFIXES = ("crash-", "timeout-", "oom-", "leak-")
DONE_RUNS = re.compile(r"Done (\d+) runs in (\d+) second")


def targets() -> list[str]:
    """The fuzz targets: the `[[bin]]` names of fuzz/Cargo.toml, in file order."""
    text = (FUZZ / "Cargo.toml").read_text(encoding="utf-8")
    return re.findall(r'^\[\[bin\]\]\s*\nname\s*=\s*"([^"]+)"', text, flags=re.M)


def seconds_per_target(count: int, seconds: int | None, budget_hours: float) -> int:
    """`seconds` as given, else the budget split over `count` targets (at least `MIN_SECONDS`)."""
    if seconds is not None:
        return max(1, seconds)
    return max(MIN_SECONDS, int(budget_hours * 3600 / max(count, 1)))


def load_average() -> float:
    """The 1-minute load average."""
    return os.getloadavg()[0]


def busy_processes(own_pid: int) -> list[str]:
    """Names of running build programs other than this process and its children (read from /proc, no `ps`)."""
    found = []
    for entry in Path("/proc").iterdir():
        if not entry.name.isdigit() or int(entry.name) == own_pid:
            continue
        try:
            name = (entry / "comm").read_text(encoding="utf-8").strip()
            parent = int((entry / "stat").read_text(encoding="utf-8").rsplit(")", 1)[1].split()[1])
        except (OSError, ValueError, IndexError):
            continue
        if name in BUSY_PROGRAMS and parent != own_pid:
            found.append(f"{name} ({entry.name})")
    return found


def refusal(max_load: float, load: float, busy: list[str]) -> str | None:
    """Why the run must not start, or None."""
    if load > max_load:
        return f"the 1-minute load is {load:.1f}, above {max_load:.1f}: the machine is busy"
    if busy:
        return "another build runs: " + ", ".join(busy[:5])
    return None


def parse_runs(log: str) -> int | None:
    """libFuzzer's final `Done N runs in S second(s)` line, or None when the run ended another way."""
    found = DONE_RUNS.findall(log)
    return int(found[-1][0]) if found else None


def corpus_files(target: str) -> int:
    path = FUZZ / "corpus" / target
    return sum(1 for p in path.iterdir() if p.is_file()) if path.is_dir() else 0


def crash_files(target: str) -> list[Path]:
    path = FUZZ / "artifacts" / target
    if not path.is_dir():
        return []
    return sorted(p for p in path.iterdir() if p.is_file() and p.name.startswith(CRASH_PREFIXES))


def run_target(target: str, seconds: int, out: Path) -> dict:
    """Runs one target for `seconds`; returns its row for the summary."""
    before_corpus, before_crashes = corpus_files(target), set(crash_files(target))
    log = out / "logs" / f"{target}.log"
    log.parent.mkdir(parents=True, exist_ok=True)
    started = time.monotonic()
    command = ["cargo", "+nightly", "fuzz", "run", target, "--", f"-max_total_time={seconds}"]
    with log.open("w", encoding="utf-8") as sink:
        done = subprocess.run(command, cwd=FUZZ, stdout=sink, stderr=subprocess.STDOUT, text=True)
    text = log.read_text(encoding="utf-8", errors="replace")
    new = [p for p in crash_files(target) if p not in before_crashes]
    kept = []
    for crash in new:
        dest = out / "crashes" / target
        dest.mkdir(parents=True, exist_ok=True)
        shutil.copy2(crash, dest / crash.name)
        small = dest / (crash.name + ".min")
        tmin = subprocess.run(["cargo", "+nightly", "fuzz", "tmin", target, str(crash), f"-max_total_time={TMIN_SECONDS}",
                               f"-exact_artifact_path={small}"], cwd=FUZZ, capture_output=True, text=True)
        kept.append(small.name if tmin.returncode == 0 and small.is_file() else crash.name)
    return {"target": target, "seconds": round(time.monotonic() - started), "runs": parse_runs(text),
            "new_corpus": max(0, corpus_files(target) - before_corpus), "crashes": kept,
            "exit": done.returncode}


def summary(rows: list[dict], seconds: int, started: str) -> str:
    """The Markdown table."""
    lines = [f"# Fuzz run {started}", "",
             f"{len(rows)} targets, {seconds} s each. A crash row names the minimised input under `crashes/<target>/`.", "",
             "| target | runs | new corpus files | crashes | seconds | exit |", "|---|---|---|---|---|---|"]
    for r in rows:
        runs = "-" if r["runs"] is None else str(r["runs"])
        crashes = ", ".join(r["crashes"]) or "0"
        lines.append(f"| {r['target']} | {runs} | {r['new_corpus']} | {crashes} | {r['seconds']} | {r['exit']} |")
    bad = [r["target"] for r in rows if r["crashes"] or r["exit"] not in (0, 77)]
    lines += ["", f"Crashes, hangs or failed runs: {', '.join(bad) if bad else 'none'}.", ""]
    return "\n".join(lines)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description=__doc__.split("\n\n")[0])
    ap.add_argument("--seconds", type=int, help="time per target (default: the budget split over the targets)")
    ap.add_argument("--budget-hours", type=float, default=DEFAULT_BUDGET_HOURS)
    ap.add_argument("--only", default="", help="comma-separated target names")
    ap.add_argument("--out", type=Path)
    ap.add_argument("--max-load", type=float, default=DEFAULT_MAX_LOAD)
    ap.add_argument("--force", action="store_true", help="start although the machine is loaded or building")
    ap.add_argument("--list", action="store_true", help="print the targets and the time each would get, run nothing")
    ap.add_argument("--dry-run", action="store_true", help="same as --list")
    args = ap.parse_args(argv)

    names = targets()
    if args.only:
        wanted = [n for n in args.only.split(",") if n]
        unknown = sorted(set(wanted) - set(names))
        if unknown:
            print(f"error: unknown target(s): {', '.join(unknown)}", file=sys.stderr)
            return 2
        names = [n for n in names if n in wanted]
    if not names:
        print("error: no fuzz targets found in fuzz/Cargo.toml", file=sys.stderr)
        return 2
    seconds = seconds_per_target(len(names), args.seconds, args.budget_hours)
    if args.list or args.dry_run:
        print(f"{len(names)} targets, {seconds} s each ({len(names) * seconds / 3600:.1f} h)")
        print("\n".join(names))
        return 0
    why = refusal(args.max_load, load_average(), busy_processes(os.getpid()))
    if why and not args.force:
        print(f"refusing to start: {why} (--force overrides)", file=sys.stderr)
        return 2
    started = datetime.datetime.now(datetime.timezone.utc).strftime("%Y-%m-%dT%H%MZ")
    out = args.out or FUZZ / "runs" / started
    out.mkdir(parents=True, exist_ok=True)
    rows = []
    for name in names:
        row = run_target(name, seconds, out)
        rows.append(row)
        print(f"{name}: runs {row['runs']}, new corpus {row['new_corpus']}, crashes {len(row['crashes'])}, exit {row['exit']}",
              flush=True)
    text = summary(rows, seconds, started)
    (out / "summary.md").write_text(text, encoding="utf-8")
    print(text)
    return 1 if any(r["crashes"] or r["exit"] not in (0, 77) for r in rows) else 0


if __name__ == "__main__":
    sys.exit(main())
