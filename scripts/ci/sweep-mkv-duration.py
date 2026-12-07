#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""The Matroska H.264 stream-duration sweep: `sme probe` against the reference ffprobe.

Generates Matroska files with the reference ffmpeg into OUT_DIR (never committed): H.264 + AAC with 1 to 16 pictures,
reorder depth 0, 1 and 2, at 10 and 25 fps; long files of 1,200 pictures; a video-only file and one whose video starts
after its audio. Each file is probed by the reference ffprobe and by `sme probe` with the same command (the V01 shape),
with and without `-analyzeduration`/`-probesize` (Jellyfin's 3 s, small limits that stop the analysis early). A run
`sme` serves must print exactly the reference's JSON; one it does not serve is counted as a fallback. Exit status 1 when
any served answer differs. The rule under test: the Matroska stream duration rule.

Usage: python3 -I scripts/ci/sweep-mkv-duration.py REFERENCE_DIR SME_BINARY OUT_DIR
Run it after a change to the Matroska probe; it takes about a minute (not part of check-all).
"""

import os
import subprocess
import sys

PROBE = ["-v", "error", "-print_format", "json", "-show_format", "-show_streams", "-show_chapters"]
# (name, x264 B-frames, x264 params): reorder depth 0, 1 and 2 as x264 writes them in the VUI.
DEPTHS = [("d0", "0", "b-pyramid=0"), ("d1", "1", "b-pyramid=0"), ("d2", "3", "b-pyramid=normal")]
LIMITS = [
    [],
    ["-analyzeduration", "3000000"],
    ["-probesize", "5000000"],
    ["-analyzeduration", "100000"],
    ["-probesize", "4000"],
]


def run(cmd, env=None):
    return subprocess.run(cmd, capture_output=True, env=env, check=False)


def make(ffmpeg, path, args):
    if not os.path.exists(path):
        result = run([ffmpeg, "-v", "error", "-y", *args, path])
        if result.returncode != 0:
            sys.exit(f"cannot make {path}: {result.stderr.decode(errors='replace')}")
    return path


def files(ffmpeg, out):
    made = []
    for name, bf, params in DEPTHS:
        for fps in (10, 25):
            for frames in (1, 2, 3, 4, 5, 6, 7, 8, 9, 12, 16):
                path = os.path.join(out, f"{name}_r{fps}_n{frames}.mkv")
                made.append(make(ffmpeg, path, [
                    "-f", "lavfi", "-i", f"testsrc2=s=64x36:r={fps}", "-f", "lavfi", "-i", "sine=r=48000",
                    "-frames:v", str(frames), "-t", f"{frames / fps:.3f}", "-c:v", "libx264", "-bf", bf,
                    "-x264-params", params, "-c:a", "aac",
                ]))
        path = os.path.join(out, f"{name}_long.mkv")
        made.append(make(ffmpeg, path, [
            "-f", "lavfi", "-i", "testsrc2=s=320x180:r=25", "-f", "lavfi", "-i", "sine=r=48000",
            "-t", "48", "-c:v", "libx264", "-bf", bf, "-x264-params", params, "-c:a", "aac",
        ]))
    made.append(make(ffmpeg, os.path.join(out, "video_only_n4.mkv"), [
        "-f", "lavfi", "-i", "testsrc2=s=64x36:r=25", "-frames:v", "4", "-c:v", "libx264", "-bf", "0",
    ]))
    made.append(make(ffmpeg, os.path.join(out, "video_later_n4.mkv"), [
        "-f", "lavfi", "-i", "sine=r=48000:d=1", "-itsoffset", "0.5", "-f", "lavfi", "-i", "testsrc2=s=64x36:r=25",
        "-frames:v", "4", "-map", "1:v", "-map", "0:a", "-c:v", "libx264", "-bf", "0", "-c:a", "aac",
    ]))
    return made


def main(argv):
    if len(argv) != 4:
        sys.exit(__doc__)
    reference, sme, out = argv[1], argv[2], argv[3]
    ffmpeg, ffprobe = os.path.join(reference, "ffmpeg"), os.path.join(reference, "ffprobe")
    os.makedirs(out, exist_ok=True)
    env = {k: v for k, v in os.environ.items() if k not in ("SME_FFPROBE_PATH", "SME_FFMPEG_PATH")}
    served = fallback = 0
    wrong = []
    for path in files(ffmpeg, out):
        for limits in LIMITS:
            command = [*limits, *PROBE, "-i", path]
            want = run([ffprobe, *command])
            got = run([sme, "probe", *command], env)
            if got.returncode != 0:
                fallback += 1
            elif got.stdout == want.stdout:
                served += 1
            else:
                wrong.append(" ".join([os.path.basename(path), *limits]))
    print(f"served and identical: {served}, fallback: {fallback}, served and different: {len(wrong)}")
    for case in wrong:
        print(f"  DIFFERENT: {case}")
    return 1 if wrong else 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
