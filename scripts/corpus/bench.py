#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Baseline benchmark against reference FFmpeg (CORPUS-04).

Measures reference FFmpeg (jellyfin-ffmpeg 8.1.3-2) performance on the synthetic corpus:
- Probe latency (ffprobe with Jellyfin v12.2 probe arguments)
- HLS fMP4 remux latency: Time-To-First-Segment (TTFS) and total time
- Restart-at-offset latency (seek-by-restart to new HLS segment)
- Peak resident memory (RSS in KB via os.wait4)
- Protocol: 1 warmup run (discarded) + 10 measured runs per test case, reporting median, min, max
- Captures system uptime / load average before and after benchmark run
- Outputs JSON results to corpus/media/bench/ and prints a Markdown summary table

Designed with an extensible Engine abstraction so SME's own implementation can be added
as a second engine when the C# control plane lands.

  bench.py                        run baseline benchmark on synthetic set
  bench.py --runs 5               run with 1 warmup + 4 measured runs
  bench.py --quick                quick run (1 warmup + 1 measured run, for test/validation)
  bench.py --engine sme           benchmark the `sme` program (skipped, exit 0, when the binary is missing)
  bench.py --engine all           every engine of the table that is present
  options: --synthetic-dir DIR  --out DIR  --ffmpeg PATH  --ffprobe PATH  --sme PATH  --engine NAME

Standard library only. All processes executed via argument lists, never a shell.
Exit code: 0 ok, 1 measurement failure, 2 bad usage or missing tools.
"""
import argparse
import json
import os
import shutil
import statistics
import subprocess
import sys
import tempfile
import time
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
DEFAULT_SYNTHETIC = REPO / "corpus" / "media" / "synthetic"
DEFAULT_OUT = REPO / "corpus" / "media" / "bench"
REF_DIR = Path(os.environ.get("SME_REFERENCE_DIR", REPO / "tools" / "reference" / "jellyfin-ffmpeg-8.1.3-2"))
DEFAULT_FFMPEG = REF_DIR / "ffmpeg" if (REF_DIR / "ffmpeg").is_file() else Path("ffmpeg")
DEFAULT_FFPROBE = REF_DIR / "ffprobe" if (REF_DIR / "ffprobe").is_file() else Path("ffprobe")
DEFAULT_RUNS = 11  # 1 warmup + 10 measured runs


def get_load_avg() -> str:
    """Returns the system load average string from uptime."""
    try:
        out = subprocess.check_output(["uptime"], text=True).strip()
        idx = out.find("load average:")
        return out[idx:] if idx != -1 else out
    except Exception as e:
        return f"unknown ({e})"


class Engine:
    """Abstract engine interface for probing and remuxing."""
    name: str

    def build_probe_cmd(self, input_path: Path) -> list[str]:
        raise NotImplementedError

    def build_remux_cmd(self, input_path: Path, out_dir: Path) -> list[str]:
        raise NotImplementedError

    def build_restart_cmd(self, input_path: Path, out_dir: Path, offset_sec: float) -> list[str]:
        raise NotImplementedError


class ReferenceFFmpegEngine(Engine):
    """Reference FFmpeg engine (jellyfin-ffmpeg 8.1.3-2)."""
    name = "reference-ffmpeg-8.1.3-2"

    def __init__(self, ffmpeg_path: str, ffprobe_path: str):
        self.ffmpeg = str(ffmpeg_path)
        self.ffprobe = str(ffprobe_path)

    def version(self) -> str:
        try:
            out = subprocess.check_output([self.ffmpeg, "-version"], text=True)
            return out.splitlines()[0]
        except Exception:
            return "unknown"

    def build_probe_cmd(self, input_path: Path) -> list[str]:
        # Jellyfin v12.2 probe arguments (MENG-R1-R1.3 §5.1)
        return [
            self.ffprobe, "-v", "warning", "-print_format", "json",
            "-show_streams", "-show_chapters", "-show_format",
            str(input_path)
        ]

    def build_remux_cmd(self, input_path: Path, out_dir: Path) -> list[str]:
        # Jellyfin v12.2 HLS fMP4 video+audio copy (MENG-R1-R1.3 §6)
        return [
            self.ffmpeg, "-y", "-i", str(input_path),
            "-map", "0:v:0", "-map", "0:a:0",
            "-c:v", "copy", "-c:a", "copy",
            "-f", "hls", "-hls_time", "2",
            "-hls_segment_type", "fmp4",
            "-hls_fmp4_init_filename", "init.mp4",
            "-hls_segment_filename", str(out_dir / "seg_%d.mp4"),
            "-hls_segment_options", "movflags=+frag_discont+skip_sidx",
            "-hls_list_size", "0",
            str(out_dir / "master.m3u8")
        ]

    def build_restart_cmd(self, input_path: Path, out_dir: Path, offset_sec: float) -> list[str]:
        # Jellyfin v12.2 seek-by-restart at offset (MENG-R1-R1.3 §6)
        return [
            self.ffmpeg, "-y", "-ss", str(offset_sec), "-i", str(input_path),
            "-map", "0:v:0", "-map", "0:a:0",
            "-c:v", "copy", "-c:a", "copy",
            "-f", "hls", "-hls_time", "2",
            "-hls_segment_type", "fmp4",
            "-hls_fmp4_init_filename", "init.mp4",
            "-start_number", "1",
            "-hls_segment_filename", str(out_dir / "seg_%d.mp4"),
            "-hls_segment_options", "movflags=+frag_discont+skip_sidx",
            "-hls_list_size", "0",
            str(out_dir / "master.m3u8")
        ]


class SmeEngine(ReferenceFFmpegEngine):
    """The `sme` program (FFmpeg-compatible command line, E-03): the same command lines as the reference engine, started
    through `sme`. Probing may become a subcommand later; that is a change in build_probe_cmd only."""
    name = "sme"

    def __init__(self, sme_path: str):
        super().__init__(sme_path, sme_path)


def find_sme(explicit: str | None = None) -> str | None:
    """The sme binary: --sme, $SME_BIN, then target/release/sme and target/debug/sme of this checkout; None if absent."""
    candidates = [explicit, os.environ.get("SME_BIN"), str(REPO / "target" / "release" / "sme"),
                  str(REPO / "target" / "debug" / "sme")]
    for candidate in candidates:
        if candidate and Path(candidate).is_file() and os.access(candidate, os.X_OK):
            return candidate
    return None


# The engine table: name -> how to find the program (None = not installed, the engine is skipped), how to build the
# engine from it, and where its results go. A new engine is one more entry.
ENGINES = {
    "reference": {"locate": lambda a: a.ffmpeg if shutil.which(a.ffmpeg) or Path(a.ffmpeg).is_file() else None,
                  "make": lambda a, found: ReferenceFFmpegEngine(found, a.ffprobe),
                  "result_file": "baseline_reference_ffmpeg.json"},
    "sme": {"locate": lambda a: find_sme(a.sme), "make": lambda a, found: SmeEngine(found),
            "result_file": "baseline_sme.json"},
}


def _run_with_time(cmd: list[str]) -> list[str]:
    time_bin = shutil.which("time") or "/usr/bin/time"
    if Path(time_bin).is_file():
        return [time_bin, "-f", "MAX_RSS_KB:%M", *cmd]
    return cmd


def _extract_rss(stderr_text: str) -> int:
    for line in stderr_text.splitlines():
        if line.startswith("MAX_RSS_KB:"):
            try:
                return int(line.split(":", 1)[1].strip())
            except ValueError:
                pass
    return 0


def measure_probe(cmd: list[str], total_runs: int) -> dict:
    """Runs probe command, measuring execution time and peak RSS across runs."""
    times_ms = []
    rss_kb = []

    for run_idx in range(total_runs):
        timed_cmd = _run_with_time(cmd)
        t0 = time.perf_counter()
        proc = subprocess.run(timed_cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)
        elapsed_ms = (time.perf_counter() - t0) * 1000.0

        if proc.returncode != 0:
            raise RuntimeError(f"Command failed with exit status {proc.returncode}: {' '.join(cmd)}\n{proc.stderr}")

        if run_idx > 0:  # Discard warmup
            times_ms.append(elapsed_ms)
            rss_kb.append(_extract_rss(proc.stderr))

    return {
        "time_median_ms": round(statistics.median(times_ms), 2),
        "time_min_ms": round(min(times_ms), 2),
        "time_max_ms": round(max(times_ms), 2),
        "peak_rss_kb": max(rss_kb) if rss_kb else 0,
        "runs": len(times_ms),
    }


def measure_hls_stream(cmd_func, target_seg: str, total_runs: int) -> dict:
    """Runs an HLS command, polling for target segment for TTFS and tracking total time and peak RSS."""
    ttfs_times = []
    total_times = []
    rss_kb = []

    for run_idx in range(total_runs):
        with tempfile.TemporaryDirectory(prefix="sme-bench-") as td:
            out_dir = Path(td)
            cmd = cmd_func(out_dir)
            timed_cmd = _run_with_time(cmd)

            t0 = time.perf_counter()
            proc = subprocess.Popen(timed_cmd, stdout=subprocess.DEVNULL, stderr=subprocess.PIPE, text=True)

            target_path = out_dir / target_seg
            ttfs_ms = None

            while proc.poll() is None:
                if ttfs_ms is None and target_path.is_file() and target_path.stat().st_size > 0:
                    ttfs_ms = (time.perf_counter() - t0) * 1000.0
                time.sleep(0.001)

            _, stderr_text = proc.communicate()
            elapsed_total = (time.perf_counter() - t0) * 1000.0

            if proc.returncode != 0:
                raise RuntimeError(f"Command failed with exit status {proc.returncode}: {' '.join(cmd)}\n{stderr_text}")

            if ttfs_ms is None:
                if target_path.is_file() and target_path.stat().st_size > 0:
                    ttfs_ms = elapsed_total
                else:
                    ttfs_ms = elapsed_total

            if run_idx > 0:  # Discard warmup
                ttfs_times.append(ttfs_ms)
                total_times.append(elapsed_total)
                rss_kb.append(_extract_rss(stderr_text))

    return {
        "ttfs_median_ms": round(statistics.median(ttfs_times), 2),
        "ttfs_min_ms": round(min(ttfs_times), 2),
        "ttfs_max_ms": round(max(ttfs_times), 2),
        "total_median_ms": round(statistics.median(total_times), 2),
        "total_min_ms": round(min(total_times), 2),
        "total_max_ms": round(max(total_times), 2),
        "peak_rss_kb": max(rss_kb) if rss_kb else 0,
        "runs": len(total_times),
    }


def run_benchmark_suite(engine: Engine, synthetic_dir: Path, total_runs: int = DEFAULT_RUNS) -> dict:
    """Executes the standard baseline benchmark matrix on MKV and MP4 synthetic inputs."""
    targets = [
        ("h264_aac_stereo.mkv", "matroska"),
        ("h264_aac_stereo.mp4", "mp4"),
    ]

    for fname, _ in targets:
        if not (synthetic_dir / fname).is_file():
            raise FileNotFoundError(
                f"Required synthetic fixture '{fname}' not found in {synthetic_dir}. "
                "Run scripts/corpus/generate.py first."
            )

    load_before = get_load_avg()
    suite_start = time.monotonic()

    results = {
        "engine": engine.name,
        "engine_version": getattr(engine, "version", lambda: "unknown")(),
        "load_average_before": load_before,
        "total_runs": total_runs,
        "warmup_runs_discarded": 1,
        "measured_runs": total_runs - 1,
        "cases": {},
    }

    print(f"Starting baseline benchmark [{engine.name}] (runs={total_runs}, 1 warmup discarded)")
    print(f"Initial {load_before}")

    for fname, container in targets:
        input_path = synthetic_dir / fname
        case_data = {}

        # 1. Probe
        print(f"  Measuring Probe [{container}] ...", end="", flush=True)
        probe_cmd = engine.build_probe_cmd(input_path)
        case_data["probe"] = measure_probe(probe_cmd, total_runs)
        print(f" median={case_data['probe']['time_median_ms']} ms (peak RSS: {case_data['probe']['peak_rss_kb']} KB)")

        # 2. HLS fMP4 Remux
        print(f"  Measuring HLS fMP4 Remux [{container}] ...", end="", flush=True)
        case_data["remux"] = measure_hls_stream(
            lambda out_dir: engine.build_remux_cmd(input_path, out_dir),
            "seg_0.mp4",
            total_runs,
        )
        print(f" TTFS={case_data['remux']['ttfs_median_ms']} ms, total={case_data['remux']['total_median_ms']} ms (peak RSS: {case_data['remux']['peak_rss_kb']} KB)")

        # 3. Restart at offset 1.5s
        print(f"  Measuring Restart at Offset 1.5s [{container}] ...", end="", flush=True)
        case_data["restart_at_offset"] = measure_hls_stream(
            lambda out_dir: engine.build_restart_cmd(input_path, out_dir, 1.5),
            "seg_1.mp4",
            total_runs,
        )
        print(f" TTFS={case_data['restart_at_offset']['ttfs_median_ms']} ms, total={case_data['restart_at_offset']['total_median_ms']} ms (peak RSS: {case_data['restart_at_offset']['peak_rss_kb']} KB)")

        results["cases"][container] = case_data

    load_after = get_load_avg()
    results["load_average_after"] = load_after
    results["elapsed_suite_seconds"] = round(time.monotonic() - suite_start, 2)
    print(f"Completed in {results['elapsed_suite_seconds']} s. Final {load_after}\n")
    return results


def format_markdown_report(results: dict) -> str:
    """Formats benchmark results into a clean Markdown table."""
    load_b = results.get("load_average_before", "")
    load_a = results.get("load_average_after", "")
    runs = results.get("measured_runs", 10)
    lines = []
    lines.append(f"### Baseline Benchmark: {results['engine']}")
    lines.append(f"**Version:** `{results.get('engine_version', 'unknown')}` · **Measured runs:** {runs} (1 warmup discarded)")
    lines.append(f"**System load:** before `{load_b}` · after `{load_a}`")

    # Flag high load if load average > 1.0
    high_load = False
    for load_str in (load_b, load_a):
        try:
            parts = load_str.split("load average:")[1].split(",")
            if float(parts[0].strip()) > 1.0:
                high_load = True
        except Exception:
            pass

    if high_load:
        lines.append("> [!NOTE] System load average was > 1.0 during measurements; latency variance reflects background load.")

    lines.append("")
    lines.append("| Container | Operation | Median (ms) | Min (ms) | Max (ms) | Peak RSS (KB) |")
    lines.append("|---|---|---|---|---|---|")

    for container, data in results.get("cases", {}).items():
        pr = data["probe"]
        lines.append(f"| **{container}** | Probe | {pr['time_median_ms']} | {pr['time_min_ms']} | {pr['time_max_ms']} | {pr['peak_rss_kb']} |")
        rx = data["remux"]
        lines.append(f"| **{container}** | HLS fMP4 Remux (TTFS) | {rx['ttfs_median_ms']} | {rx['ttfs_min_ms']} | {rx['ttfs_max_ms']} | {rx['peak_rss_kb']} |")
        lines.append(f"| **{container}** | HLS fMP4 Remux (Total) | {rx['total_median_ms']} | {rx['total_min_ms']} | {rx['total_max_ms']} | — |")
        rs = data["restart_at_offset"]
        lines.append(f"| **{container}** | Restart-at-Offset (TTFS) | {rs['ttfs_median_ms']} | {rs['ttfs_min_ms']} | {rs['ttfs_max_ms']} | {rs['peak_rss_kb']} |")
        lines.append(f"| **{container}** | Restart-at-Offset (Total) | {rs['total_median_ms']} | {rs['total_min_ms']} | {rs['total_max_ms']} | — |")

    return "\n".join(lines)


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Run baseline performance benchmarks on reference FFmpeg.")
    ap.add_argument("--synthetic-dir", type=Path, default=DEFAULT_SYNTHETIC, help="synthetic media folder")
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT, help="output folder for benchmark JSON")
    ap.add_argument("--ffmpeg", default=str(DEFAULT_FFMPEG), help="path to ffmpeg binary")
    ap.add_argument("--ffprobe", default=str(DEFAULT_FFPROBE), help="path to ffprobe binary")
    ap.add_argument("--sme", help="path to the sme binary (default: $SME_BIN or target/release/sme)")
    ap.add_argument("--engine", default="reference", choices=[*ENGINES, "all"], help="engine to benchmark")
    ap.add_argument("--runs", type=int, default=DEFAULT_RUNS, help="total runs (warmup + measured)")
    ap.add_argument("--quick", action="store_true", help="fast validation mode (1 warmup + 1 run)")
    args = ap.parse_args(argv)

    runs = 2 if args.quick else args.runs
    names = list(ENGINES) if args.engine == "all" else [args.engine]
    summaries, ran, failed = [], 0, False
    for name in names:
        entry = ENGINES[name]
        found = entry["locate"](args)
        if found is None:
            if args.engine == "reference":
                print(f"error: ffmpeg not found at '{args.ffmpeg}'", file=sys.stderr)
                return 2
            print(f"skipped: engine '{name}' not found")
            continue
        if name == "reference" and shutil.which(args.ffprobe) is None and not Path(args.ffprobe).is_file():
            print(f"error: ffprobe not found at '{args.ffprobe}'", file=sys.stderr)
            return 2
        try:
            results = run_benchmark_suite(entry["make"](args, found), args.synthetic_dir, runs)
        except Exception as e:
            print(f"benchmark error [{name}]: {e}", file=sys.stderr)
            failed = True
            continue
        args.out.mkdir(parents=True, exist_ok=True)
        json_path = args.out / entry["result_file"]
        json_path.write_text(json.dumps(results, indent=2) + "\n", encoding="utf-8")
        print(f"Saved benchmark JSON to {json_path}\n")
        summaries.append(format_markdown_report(results))
        ran += 1
    for summary_md in summaries:
        print(summary_md)
    if ran == 0 and not failed:
        print("nothing benchmarked: no engine of the table is present")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
