#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Golden output generator (PREP-S01).

Re-creates the files of corpus/golden/ from the reference build (jellyfin-ffmpeg 8.1.3, tools/reference/) and checks
the committed ones against a fresh run.

  golden.py --check                  regenerate in memory and compare with the committed files (exit 1 on a difference)
  golden.py --write                  regenerate and overwrite the files in corpus/golden/
  golden.py --list                   print the kinds and the files each one covers
  options: --kind K[,K...]  --only ID[,ID...]  --reference DIR  --golden DIR  --media DIR

Kinds: probe, probe-downloads, keyframes, hls, hls-ts, hls-seek, capabilities. Not covered: corpus/golden/stderr/
(volatile timing and version lines, hostile inputs; see its README). The commands are the ones written in
corpus/golden/*/README.md. Inputs come from the git-ignored corpus/media/ (generate.py, fetch.py); a kind whose inputs
are missing is reported as "skipped" and does not fail --check unless --strict is given.

Standard library only. The reference build is always started with an argument list, never through a shell.
Exit code: 0 ok, 1 a difference or a failed run, 2 bad usage.
"""
import argparse
import csv
import importlib.util
import json
import os
import subprocess
import sys
import tempfile
from pathlib import Path

HERE = Path(__file__).resolve().parent
REPO = HERE.parent.parent
REFERENCE_SUBPATH = Path("tools") / "reference" / "jellyfin-ffmpeg-8.1.3-2"
SYNTHETIC_DIR = REPO / "corpus" / "media" / "synthetic"
DOWNLOADS_DIR = REPO / "corpus" / "media" / "downloads"
GOLDEN_DIR = REPO / "corpus" / "golden"

PROBE_ARGS = ["-v", "warning", "-threads", "1", "-print_format", "json", "-show_streams", "-show_chapters",
              "-show_format"]
KEYFRAME_ARGS = ["-fflags", "+genpts", "-v", "error", "-skip_frame", "nokey", "-show_entries", "format=duration",
                 "-show_entries", "stream=duration", "-show_entries", "packet=pts_time,flags", "-select_streams", "v",
                 "-of", "csv"]
PACKET_ARGS = ["-v", "error", "-show_packets", "-show_entries", "packet=stream_index,pts,dts,duration,size,flags",
               "-print_format", "json"]
HLS_COMMON = ["-nostdin", "-y", "-v", "warning"]
HLS_MAPPING = ["-map_metadata", "-1", "-map_chapters", "-1", "-threads", "1", "-map", "0:v:0", "-map", "0:a:0",
               "-codec:v:0", "copy", "-codec:a:0", "copy", "-copyts", "-avoid_negative_ts", "disabled",
               "-max_muxing_queue_size", "2048"]
HLS_FMP4 = ["-f", "hls", "-max_delay", "5000000", "-hls_time", "6", "-hls_segment_type", "fmp4",
            "-hls_fmp4_init_filename", "init.mp4", "-hls_segment_filename", "seg%d.mp4", "-hls_segment_options",
            "movflags=+frag_discont+skip_sidx"]
HLS_TS = ["-f", "hls", "-max_delay", "5000000", "-hls_time", "6", "-hls_segment_type", "mpegts",
          "-hls_segment_filename", "seg%d.ts"]
HLS_TAIL = ["-hls_playlist_type", "vod", "-hls_list_size", "0", "index.m3u8"]

HLS_IDS = ["h264_aac_mp4", "h264_aac_fmp4", "hevc_aac_mp4", "av1_aac_mp4", "av1_opus_mkv", "h264_aac_mkv",
           "hevc_aac_mkv"]
# Deviation: the committed set puts the MPEG-TS runs in hls/ next to the fMP4 ones, so h264_aac_mkv and
# hevc_aac_mp4 exist twice under one folder name; here the TS runs get their own folder.
HLS_TS_IDS = ["h264_aac_mkv", "hevc_aac_mp4", "h264_aac_ts"]
HLS_SEEK_IDS = ["h264_aac_mp4", "hevc_aac_mkv", "av1_aac_mp4"]
CAPABILITIES = {
    "version.txt": ["-version"],
    "encoders.txt": ["-hide_banner", "-encoders"],
    "decoders.txt": ["-hide_banner", "-decoders"],
    "filters.txt": ["-hide_banner", "-filters"],
    "hwaccels.txt": ["-hide_banner", "-hwaccels"],
    "h-filter-scale_vaapi.txt": ["-hide_banner", "-h", "filter=scale_vaapi"],
}
KINDS = ["probe", "probe-downloads", "keyframes", "hls", "hls-ts", "hls-seek", "capabilities"]


class MissingInputs(Exception):
    """The media a kind needs is not on this machine (not generated or fetched yet)."""


class GoldenError(Exception):
    """A reference run failed."""


def find_reference(explicit: str | None = None) -> Path:
    """Reference build folder: --reference, $SME_REFERENCE_DIR, this checkout, then the main checkout of the repo."""
    candidates = []
    if explicit:
        candidates.append(Path(explicit))
    if os.environ.get("SME_REFERENCE_DIR"):
        candidates.append(Path(os.environ["SME_REFERENCE_DIR"]))
    candidates.append(REPO / REFERENCE_SUBPATH)
    try:
        common = subprocess.run(["git", "-C", str(REPO), "rev-parse", "--path-format=absolute", "--git-common-dir"],
                                capture_output=True, text=True, check=True).stdout.strip()
        candidates.append(Path(common).parent / REFERENCE_SUBPATH)
    except (OSError, subprocess.CalledProcessError):
        pass
    for folder in candidates:
        if (folder / "ffmpeg").is_file() and (folder / "ffprobe").is_file():
            return folder
    raise GoldenError("reference build not found (looked in: " + ", ".join(str(c) for c in candidates) + ")")


def load_items(manifest: Path) -> dict[str, str]:
    """Item id -> file name from a manifest module (manifest.py or downloads.py)."""
    spec = importlib.util.spec_from_file_location("sme_golden_manifest", manifest)
    module = importlib.util.module_from_spec(spec)
    spec.loader.exec_module(module)
    return {item["id"]: item["file"] for item in module.ITEMS}


def run(cmd: list, cwd: Path | None = None, merge_stderr: bool = False) -> str:
    """Run a command, return its stdout (stderr appended when merge_stderr); a non-zero exit is a GoldenError."""
    result = subprocess.run([str(c) for c in cmd], cwd=cwd, capture_output=True, text=True, encoding="utf-8",
                            errors="replace", stdin=subprocess.DEVNULL)
    if result.returncode != 0:
        raise GoldenError(f"{Path(str(cmd[0])).name} exit {result.returncode}: {result.stderr.strip()[-300:]}")
    return result.stdout + result.stderr if merge_stderr else result.stdout


def select_ids(ids: list[str], only: set[str] | None) -> list[str]:
    return [i for i in ids if only is None or i in only]


def require(folder: Path, files: dict[str, str], ids: list[str]) -> dict[str, Path]:
    """Paths of the input files for ids; MissingInputs when any is absent."""
    paths = {i: folder / files[i] for i in ids if i in files}
    absent = [str(p.name) for p in paths.values() if not p.is_file()]
    if absent or not folder.is_dir():
        raise MissingInputs(f"{folder} lacks {', '.join(absent) or 'the folder'}")
    return paths


def as_json(data) -> str:
    return json.dumps(data, indent=2) + "\n"


def make_probe(ref: Path, folder: Path, files: dict[str, str], only) -> dict[str, str]:
    out = {}
    for item_id, path in require(folder, files, select_ids(list(files), only)).items():
        # Re-indented to two spaces (the committed files are json.dumps output, ffprobe prints four).
        out[f"{item_id}.json"] = as_json(json.loads(run([ref / "ffprobe", *PROBE_ARGS, "-i", path.name], cwd=folder)))
    return out


def parse_keyframes(csv_text: str, file_name: str) -> dict:
    """The R1.3 §5.2 parse: packet,PTS_TIME,FLAGS lines; keyframe = flags start with K_; durations as printed."""
    stream_duration = format_duration = None
    packets, keyframes = 0, []
    for row in csv.reader(csv_text.splitlines()):
        if not row:
            continue
        if row[0] == "packet" and len(row) >= 3:
            packets += 1
            if row[2].startswith("K_"):
                keyframes.append(row[1])
        elif row[0] == "stream" and len(row) >= 2:
            stream_duration = stream_duration or row[1]
        elif row[0] == "format" and len(row) >= 2:
            format_duration = row[1]
    return {"file": file_name, "format_duration": format_duration, "stream_duration": stream_duration,
            "video_packets": packets, "keyframe_pts_time": keyframes}


def make_keyframes(ref: Path, folder: Path, files: dict[str, str], only) -> dict[str, str]:
    out = {}
    for item_id, path in require(folder, files, select_ids(list(files), only)).items():
        csv_text = run([ref / "ffprobe", *KEYFRAME_ARGS, "-i", path.name], cwd=folder)
        out[f"{item_id}.json"] = as_json(parse_keyframes(csv_text, path.name))
    return out


def packets_of(ref: Path, work: Path, names: list[str]) -> list:
    """Packets of the init and segment files concatenated in playlist order."""
    joined = work / "joined.bin"
    with joined.open("wb") as target:
        for name in names:
            target.write((work / name).read_bytes())
    return json.loads(run([ref / "ffprobe", *PACKET_ARGS, "-i", joined.name], cwd=work))["packets"]


def playlist_names(playlist: str, ts: bool) -> tuple[list[str], list[str]]:
    """(init files, segment files) in playlist order."""
    init, segments = [], []
    for line in playlist.splitlines():
        if line.startswith("#EXT-X-MAP:URI="):
            init.append(line.split('"')[1])
        elif line and not line.startswith("#"):
            segments.append(line)
    return init, segments


def make_hls(ref: Path, files: dict[str, str], ids: list[str], only, ts: bool, seek: bool) -> dict[str, str]:
    out = {}
    paths = require(SYNTHETIC_DIR, files, select_ids(ids, only))
    for item_id, path in paths.items():
        with tempfile.TemporaryDirectory(prefix="sme-golden-") as tmp:
            work = Path(tmp)
            seek_args = ["-ss", "2"] if seek else []
            start = ["-start_number", "1" if seek else "0"]
            run([ref / "ffmpeg", *HLS_COMMON, *seek_args, "-i", path, *HLS_MAPPING, *(HLS_TS if ts else HLS_FMP4),
                 *start, *HLS_TAIL], cwd=work)
            playlist = (work / "index.m3u8").read_text(encoding="utf-8")
            init, segments = playlist_names(playlist, ts)
            out[f"{item_id}/index.m3u8"] = playlist
            out[f"{item_id}/packets.json"] = as_json({"segments": segments, "init": init,
                                                       "packets": packets_of(ref, work, init + segments)})
    return out


def make_capabilities(ref: Path, only) -> dict[str, str]:
    return {name: run([ref / "ffmpeg", *args], merge_stderr=True) for name, args in CAPABILITIES.items()}


def build(kind: str, ref: Path, only, media: Path | None) -> tuple[str, dict[str, str]]:
    """(folder under corpus/golden, {relative file: expected text}) for one kind."""
    synthetic = load_items(HERE / "manifest.py")
    if kind == "probe":
        return "probe", make_probe(ref, media or SYNTHETIC_DIR, synthetic, only)
    if kind == "probe-downloads":
        return "probe-downloads", make_probe(ref, media or DOWNLOADS_DIR, load_items(HERE / "downloads.py"), only)
    if kind == "keyframes":
        return "keyframes", make_keyframes(ref, media or SYNTHETIC_DIR, synthetic, only)
    if kind == "hls":
        return "hls", make_hls(ref, synthetic, HLS_IDS, only, ts=False, seek=False)
    if kind == "hls-ts":
        return "hls-ts", make_hls(ref, synthetic, HLS_TS_IDS, only, ts=True, seek=False)
    if kind == "hls-seek":
        return "hls-seek", make_hls(ref, synthetic, HLS_SEEK_IDS, only, ts=False, seek=True)
    if kind == "capabilities":
        return "capabilities", make_capabilities(ref, only)
    raise ValueError(kind)


def diff_files(expected: dict[str, str], folder: Path) -> list[str]:
    """Messages for files that are missing or differ from the committed ones."""
    problems = []
    for name, text in sorted(expected.items()):
        path = folder / name
        if not path.is_file():
            problems.append(f"{path}: missing")
        elif path.read_text(encoding="utf-8") != text:
            problems.append(f"{path}: differs")
    return problems


def write_files(expected: dict[str, str], folder: Path) -> None:
    for name, text in expected.items():
        path = folder / name
        path.parent.mkdir(parents=True, exist_ok=True)
        path.write_text(text, encoding="utf-8")


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Re-create or check the golden outputs of the reference build.")
    mode = ap.add_mutually_exclusive_group(required=True)
    mode.add_argument("--check", action="store_true", help="compare with the committed files")
    mode.add_argument("--write", action="store_true", help="overwrite the files in corpus/golden/")
    mode.add_argument("--list", action="store_true", help="print the kinds and exit")
    ap.add_argument("--kind", help="comma-separated kinds (default: all)")
    ap.add_argument("--only", help="comma-separated item ids")
    ap.add_argument("--reference", help="reference build folder (default: tools/reference/jellyfin-ffmpeg-8.1.3-2)")
    ap.add_argument("--golden", type=Path, default=GOLDEN_DIR, help="golden folder (default: corpus/golden)")
    ap.add_argument("--media", type=Path, help="input folder for probe, probe-downloads and keyframes")
    ap.add_argument("--strict", action="store_true", help="a kind with missing inputs is a failure, not a skip")
    args = ap.parse_args(argv)

    if args.list:
        for kind in KINDS:
            print(kind)
        return 0
    kinds = args.kind.split(",") if args.kind else KINDS
    unknown = [k for k in kinds if k not in KINDS]
    if unknown:
        print(f"unknown kind: {', '.join(unknown)}", file=sys.stderr)
        return 2
    only = set(args.only.split(",")) if args.only else None
    try:
        ref = find_reference(args.reference)
    except GoldenError as err:
        print(f"golden: {err}", file=sys.stderr)
        return 1

    failed = False
    for kind in kinds:
        try:
            folder_name, expected = build(kind, ref, only, args.media)
        except MissingInputs as err:
            print(f"skip {kind}: {err}")
            failed = failed or args.strict
            continue
        except GoldenError as err:
            print(f"FAIL {kind}: {err}")
            failed = True
            continue
        folder = args.golden / folder_name
        if args.write:
            write_files(expected, folder)
            print(f"wrote {kind}: {len(expected)} files")
            continue
        problems = diff_files(expected, folder)
        for problem in problems:
            print(f"DIFF {kind}: {problem}")
        failed = failed or bool(problems)
        if not problems:
            print(f"ok   {kind}: {len(expected)} files")
    return 1 if failed else 0


if __name__ == "__main__":
    sys.exit(main())
