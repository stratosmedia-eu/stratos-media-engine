#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Manifest and generator of the three 10-minute files for the long-file comparison.

The files are generated, never committed: `corpus/media/long/` is git-ignored (`corpus/media/`). Each item states its
generator command (the FFmpeg arguments, run as an argument list and never a shell string), its size and SHA-256 (to be filled when T52 generates it), after
generation, and what a probe must report. The SHA-256 values will differ between builds of FFmpeg; they are to be measured with the reference build named in
`tools/reference/README.md` when T52 generates the files.

Usage:
  python3 -I scripts/corpus/long_files.py --ffmpeg tools/reference/jellyfin-ffmpeg-8.1.3-2/ffmpeg --generate
  python3 -I scripts/corpus/long_files.py --check      # sizes and SHA-256 of the files present
  python3 -I scripts/corpus/long_files.py --list
"""
import argparse
import hashlib
import subprocess
import sys
from pathlib import Path

HERE = Path(__file__).resolve().parent
DEFAULT_OUT = HERE.parent.parent / "corpus" / "media" / "long"

DURATION = 600  # 10 minutes, the length T52 compares

# Lavfi sources only (nothing is downloaded): a 720p test pattern and a stereo 440 Hz tone, both 10 minutes long.
VIDEO_720P = ["-f", "lavfi", "-i", "testsrc2=size=1280x720:rate={rate}:duration={dur}"]
TONE_STEREO = ["-f", "lavfi", "-i", "sine=frequency=440:sample_rate=48000:duration={dur},pan=stereo|c0=c0|c1=c0"]
COMMON = ["-fflags", "+bitexact", "-flags:v", "+bitexact", "-flags:a", "+bitexact"]

ITEMS = [
    {
        "id": "long_h264_aac_2398_mkv",
        "file": "long_h264_aac_2398.mkv",
        "rate": "24000/1001",
        "args": ["-c:v", "libx264", "-preset", "veryfast", "-crf", "28", "-pix_fmt", "yuv420p", "-g", "48",
                 "-c:a", "aac", "-b:a", "96k"],
        "bytes": "to be filled when generated (T52)",
        "sha256": "to be filled when generated (T52)",
        "expect": "10 min, H.264 720p 23.976 fps, AAC stereo, Matroska",
    },
    {
        "id": "long_hevc_aac_mp4",
        "file": "long_hevc_aac.mp4",
        "rate": "25",
        "args": ["-c:v", "libx265", "-preset", "ultrafast", "-crf", "28", "-pix_fmt", "yuv420p", "-tag:v", "hvc1",
                 "-c:a", "aac", "-b:a", "96k", "-movflags", "+faststart"],
        "bytes": "to be filled when generated (T52)",
        "sha256": "to be filled when generated (T52)",
        "expect": "10 min, HEVC 720p 25 fps, AAC stereo, MP4 (hvc1)",
    },
    {
        "id": "long_h264_ac3_mkv",
        "file": "long_h264_ac3.mkv",
        "rate": "25",
        "args": ["-c:v", "libx264", "-preset", "veryfast", "-crf", "28", "-pix_fmt", "yuv420p", "-g", "50",
                 "-c:a", "ac3", "-b:a", "192k"],
        "bytes": "to be filled when generated (T52)",
        "sha256": "to be filled when generated (T52)",
        "expect": "10 min, H.264 720p 25 fps, AC-3 stereo, Matroska",
    },
]


def build_command(item: dict, ffmpeg: str, out_file: Path) -> list[str]:
    """Return the FFmpeg argument list that writes one item (no shell)."""
    video = [a.format(rate=item["rate"], dur=DURATION) for a in VIDEO_720P]
    tone = [a.format(dur=DURATION) for a in TONE_STEREO]
    return [ffmpeg, "-nostdin", "-y", "-v", "error", "-threads", "0", *COMMON, *video, *tone,
            *item["args"], "-t", str(DURATION), str(out_file)]


def probe_duration(ffprobe: str, path: Path) -> float:
    """Container duration in seconds, as ffprobe reports it (a truncated file reports less)."""
    cmd = [ffprobe, "-v", "error", "-show_entries", "format=duration", "-of", "csv=p=0", str(path)]
    out = subprocess.run(cmd, capture_output=True, text=True, check=True).stdout.strip()
    return float(out)


def sha256(path: Path) -> str:
    """SHA-256 of a file, read in 1 MiB chunks."""
    digest = hashlib.sha256()
    with path.open("rb") as handle:
        for chunk in iter(lambda: handle.read(1 << 20), b""):
            digest.update(chunk)
    return digest.hexdigest()


def main(argv=None) -> int:
    ap = argparse.ArgumentParser(description="Generate or check the 10-minute comparison files.")
    ap.add_argument("--out", type=Path, default=DEFAULT_OUT)
    ap.add_argument("--ffmpeg", default="ffmpeg")
    ap.add_argument("--ffprobe", default="ffprobe")
    ap.add_argument("--only", help="comma-separated item ids (default: all)")
    ap.add_argument("--generate", action="store_true")
    ap.add_argument("--check", action="store_true")
    ap.add_argument("--list", action="store_true")
    args = ap.parse_args(argv)
    if args.list:
        for item in ITEMS:
            print(item["id"], item["file"], item["expect"])
        return 0
    args.out.mkdir(parents=True, exist_ok=True)
    wanted = set(args.only.split(",")) if args.only else None
    status = 0
    for item in ITEMS:
        if wanted is not None and item["id"] not in wanted:
            continue
        path = args.out / item["file"]
        if args.generate:
            result = subprocess.run(build_command(item, args.ffmpeg, path), check=False)
            if result.returncode != 0:
                print(f"FAIL {item['id']}: exit {result.returncode}", file=sys.stderr)
                status = 1
                continue
            # FFmpeg finishes a file on SIGTERM and still exits 0: a cut-short file must not pass as done.
            seconds = probe_duration(args.ffprobe, path)
            if abs(seconds - DURATION) > 1.0:
                print(f"FAIL {item['id']}: {seconds:.1f} s, expected {DURATION} s", file=sys.stderr)
                status = 1
                continue
        if not (args.check or args.generate):
            continue
        if not path.exists():
            print(f"MISSING {item['id']}")
            status = 1
            continue
        size, digest = path.stat().st_size, sha256(path)
        if not isinstance(item["sha256"], str) or len(item["sha256"]) != 64:
            print(f"{item['id']} {size} {digest} NOT IN MANIFEST YET (record it from this line)")
            continue
        ok = size == item["bytes"] and digest == item["sha256"]
        status = status or (0 if ok else 1)
        print(f"{item['id']} {size} {digest} {'OK' if ok else 'MISMATCH'}")
    return status


if __name__ == "__main__":
    sys.exit(main())
