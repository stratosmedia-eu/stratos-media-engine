#!/usr/bin/env python3
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
"""Pack one staged release folder into a reproducible archive and write its SHA-256 file.

  pack_archive.py <stage-dir> <name> <out-dir> <tar.gz|zip> <mtime>

<stage-dir>/<name> is packed as <out-dir>/<name>.<format>, with <name>.<format>.sha256 next to it
("<hex>  <file>", as sha256sum writes it). Names are sorted, owners cleared and every time set to <mtime>
(seconds since the epoch), so the same inputs give the same bytes on every platform (GNU and BSD tar differ).
"""

from __future__ import annotations

import gzip
import hashlib
import io
import sys
import tarfile
import time
import zipfile
from pathlib import Path


def _files(root: Path) -> list[Path]:
    return sorted((p for p in root.rglob("*") if p.is_file()), key=lambda p: p.relative_to(root).as_posix())


def _mode(path: Path) -> int:
    executable = path.stat().st_mode & 0o111 or path.suffix.lower() == ".exe"
    return 0o755 if executable else 0o644


def pack_tar_gz(stage: Path, name: str, target: Path, mtime: int) -> None:
    buffer = io.BytesIO()
    with tarfile.open(fileobj=buffer, mode="w", format=tarfile.GNU_FORMAT) as tar:
        directory = tarfile.TarInfo(name)
        directory.type = tarfile.DIRTYPE
        directory.mode = 0o755
        directory.mtime = mtime
        tar.addfile(directory)
        for path in _files(stage / name):
            info = tarfile.TarInfo(f"{name}/{path.relative_to(stage / name).as_posix()}")
            info.size = path.stat().st_size
            info.mode = _mode(path)
            info.mtime = mtime
            with path.open("rb") as handle:
                tar.addfile(info, handle)
    with target.open("wb") as raw, gzip.GzipFile(filename="", mode="wb", fileobj=raw, mtime=mtime) as out:
        out.write(buffer.getvalue())


def pack_zip(stage: Path, name: str, target: Path, mtime: int) -> None:
    # Zip times are local DOS times from 1980 on; use the UTC fields of mtime so every host writes the same.
    stamp = time.gmtime(max(mtime, 315532800))[:6]
    with zipfile.ZipFile(target, "w", compression=zipfile.ZIP_DEFLATED) as archive:
        for path in _files(stage / name):
            info = zipfile.ZipInfo(f"{name}/{path.relative_to(stage / name).as_posix()}", date_time=stamp)
            info.external_attr = (_mode(path) | 0o100000) << 16
            info.compress_type = zipfile.ZIP_DEFLATED
            info.create_system = 3  # Unix, so the modes above are read
            archive.writestr(info, path.read_bytes())


def main(argv: list[str]) -> int:
    if len(argv) != 6 or argv[4] not in {"tar.gz", "zip"}:
        print(__doc__, file=sys.stderr)
        return 2
    stage, name, out, fmt, mtime = Path(argv[1]), argv[2], Path(argv[3]), argv[4], int(argv[5])
    out.mkdir(parents=True, exist_ok=True)
    target = out / f"{name}.{fmt}"
    (pack_tar_gz if fmt == "tar.gz" else pack_zip)(stage, name, target, mtime)
    digest = hashlib.sha256(target.read_bytes()).hexdigest()
    Path(f"{target}.sha256").write_text(f"{digest}  {target.name}\n", encoding="utf-8")
    print(target)
    return 0


if __name__ == "__main__":
    sys.exit(main(sys.argv))
