<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Synthetic test media (CORPUS-01a)

Builds a small standard set of test files with the installed FFmpeg (lavfi sources only: `testsrc2`, `sine`,
`anoisesrc`), then checks them with ffprobe. Python 3 standard library only; FFmpeg is started with argument lists,
never through a shell. Nothing is downloaded.

| File | What |
|---|---|
| `manifest.py` | The item list: FFmpeg arguments and the expected properties per item |
| `generate.py` | Generator and `--verify` |
| `test_generate.py` | Unit tests (no FFmpeg needed) |

The manifest is a Python module and not `corpus/synthetic.json`: `scripts/ci/check-headers.py` demands a comment line
with the SPDX id as the first line of every tracked `.json` file, which JSON cannot hold.

## Use

```bash
python3 scripts/corpus/generate.py            # writes corpus/media/synthetic/*.* and generated.json
python3 scripts/corpus/generate.py --verify   # ffprobe each file, one line per mismatch, exit 1 on any
python3 scripts/corpus/generate.py --list     # item ids
python3 -I scripts/corpus/test_generate.py    # tests
```

Options: `--out DIR`, `--ffmpeg PATH`, `--ffprobe PATH`, `--only ID[,ID...]`.

Output goes to `corpus/media/synthetic/` (git-ignored via `corpus/media/`). `generated.json` there records the FFmpeg
version line and the SHA-256 and size of every file. It is not committed: the hashes differ between FFmpeg builds.

An item whose encoder the local FFmpeg lacks is skipped with a message (`SKIP <id>: ...`), in generate and in verify.

## The set (17 items, about 3 MB, 3 s each, 320x180)

- H.264, HEVC and AV1 video with AAC or Opus stereo in MKV, MP4 (also fragmented) and MPEG-TS
- Audio only: AAC 5.1 (M4A), Opus stereo, FLAC stereo and 5.1, AC-3 5.1
- SRT and ASS subtitles muxed into MKV
- One HEVC 10-bit file tagged as HDR10 (BT.2020, PQ, `bt2020nc`; tags only, no HDR grading, no mastering metadata)

## Expected properties

Per item: container (a token of ffprobe's `format_name`), duration (+-0.1 s), and per stream in file order the
fields given in the manifest (`codec_name`, `width`, `height`, `pix_fmt`, `channels`, `channel_layout`, `sample_rate`,
colour tags). A stream-count difference is a mismatch. For the fragmented MP4 the file is also scanned for a `moof`
box.

## Adding an item

Add a dict to `ITEMS` in `manifest.py` (fields are described at the top of that file), run the tests (they validate
the schema), generate, verify. Adjust an expectation only when the generated file is really right.

---

# Downloadable test media

Downloads curated real-world media samples into the git-ignored
`corpus/media/downloads/` for test vectors that cannot be synthesized by local FFmpeg (e.g. VC-1 video, Dolby TrueHD,
DTS-HD Master Audio, Dolby AC-4, Blu-ray PGS subtitles, DVB subtitles, DVD VobSub, complex ASS styling).

| File | What |
|---|---|
| `downloads.py` | Manifest of downloadable test media samples (URLs, licenses, SHA-256, expected probe properties) |
| `fetch.py` | Downloader with resume support, integrity verification, and `--verify` mode |
| `test_fetch.py` | Unit tests for manifest validation and download logic (no network needed) |

## Use

```bash
python3 scripts/corpus/fetch.py                     # downloads missing/unverified items into corpus/media/downloads/
python3 scripts/corpus/fetch.py --verify            # compares ffprobe output of downloaded files with expected properties
python3 scripts/corpus/fetch.py --list              # lists items with URLs, sizes, and licenses
python3 -I scripts/corpus/test_fetch.py             # offline unit tests
```

Options: `--out DIR`, `--ffprobe PATH`, `--only ID[,ID...]`, `--max-total-size BYTES`.

Output goes to `corpus/media/downloads/` (git-ignored via `corpus/`). Verified files are never re-downloaded.

---

# Hostile media generator (CORPUS-03a)

Derives deterministic broken files from the synthetic corpus into `corpus/media/hostile/` (git-ignored via `corpus/`)
to test bounds checking, error handling, and memory safety against hostile inputs:
- Truncation at header, structural boundaries (`moov`/Cluster), and mid-stream
- Box / EBML length fields set to 0, huge values, and past EOF
- Box and EBML nesting deepened beyond sane limits (150 levels deep)
- Duplicated and missing required top-level elements (`ftyp`, `EBML` header, `moov`, `Info`)
- Seeded pseudo-random byte flips (deterministic)

Generates `corpus/media/hostile/manifest.json` cataloging each mutation, SHA-256, and expected outcome
(`malformed` vs `playable-with-errors`) evaluated against the reference ffprobe.

| File | What |
|---|---|
| `hostile.py` | Generator and `--verify` for the hostile file suite |
| `test_hostile.py` | Offline unit tests for mutation functions (no FFmpeg needed) |
| `hostile_vectors.py` | The measured SPS vectors of ACAL/XCAL/OCAL/HYCAL as small MP4 files (`corpus/golden/hostile/vectors/`, committed) with the reference ffprobe's verdict per file (CORPUS-03); `--check` regenerates and compares |
| `test_hostile_vectors.py` | Offline tests of the record replacement and of the committed set |

## Use

```bash
python3 scripts/corpus/hostile.py                     # generates hostile files and manifest.json
python3 scripts/corpus/hostile.py --verify            # verifies SHA-256 and probe outcomes against manifest
python3 scripts/corpus/hostile.py --list              # lists mutations and expected outcomes
python3 -I scripts/corpus/test_hostile.py             # offline unit tests
```

Options: `--synthetic-dir DIR`, `--out DIR`, `--ffprobe PATH`, `--seed INT`.

---

# Baseline benchmarks against reference FFmpeg (CORPUS-04)

Measures the reference FFmpeg (`jellyfin-ffmpeg 8.1.3-2`) baseline performance across the synthetic corpus:
- **Probe latency:** ffprobe with Jellyfin v12.2 library scan arguments
- **HLS fMP4 Remux latency:** Time-To-First-Segment (TTFS) and total remux time
- **Restart-at-offset latency:** seek-by-restart to new HLS segment
- **Peak RSS memory:** maximum resident set size in KB

Runs 10 measured runs + 1 discarded warm-up per test case, recording median, minimum, and maximum, as well as
machine load before and after. Results are written as JSON to `corpus/media/bench/` (git-ignored) and summarized
in Markdown.

| File | What |
|---|---|
| `bench.py` | Benchmark runner with extensible Engine interface and Markdown reporter |
| `test_bench.py` | Offline unit tests for command formatting and Markdown generation |

## Use

```bash
python3 scripts/corpus/bench.py                       # runs 10-run baseline benchmark against reference FFmpeg
python3 scripts/corpus/bench.py --quick               # 1-run validation mode
python3 -I scripts/corpus/test_bench.py               # offline unit tests
python3 scripts/corpus/bench.py --engine sme             # the sme program (skipped, exit 0, while no binary exists)
python3 scripts/corpus/bench.py --engine all             # every engine of the table that is present
```

Options: `--synthetic-dir DIR`, `--out DIR`, `--ffmpeg PATH`, `--ffprobe PATH`, `--runs INT`, `--quick`.



### Hostile expectations (reference ffprobe results)

`hostile.py` also keeps the reference build's result per hostile file (exit code of
`ffprobe -v error -show_format -show_streams <file>`, first error line with the path as `{input}` and memory addresses as
`{addr}`, SHA-256 of the file) in `corpus/golden/hostile/expectations.json`. The default `--ffprobe` is the reference
build (this checkout's or the main checkout's `tools/reference/`).

```bash
python3 -I scripts/corpus/hostile.py --write-expectations   # regenerate the file
python3 -I scripts/corpus/hostile.py --check-expectations   # exit 1 on a difference
```

The hostile files derive from the generated synthetic media, so the hashes (and the error of a byte-flip file) hold for
media made on the same machine and FFmpeg; a difference in `sha256` alone means the inputs changed.

## Long files

`long_files.py` is the manifest of three 10-minute 720p files for `scripts/ci/compare-sme-long.sh`: H.264 + AAC in
MKV at 23.976 fps, HEVC (hvc1) + AAC in MP4, H.264 + AC-3 in MKV. Each item carries its generator arguments (an argument
list for the reference build, never a shell string) and its expected duration (600 s). The files go to `corpus/media/long/`
(git-ignored) and are never committed.

**Status: not generated yet.** The size and SHA-256 of each file are marked "to be filled when generated" in the
manifest. They are measured when they are generated the files with the reference build, and recorded then. The files were not
generated yet: ten-minute encodes load a shared machine for hours.

```bash
python3 -I scripts/corpus/long_files.py --ffmpeg tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg --ffprobe tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe --generate
python3 -I scripts/corpus/long_files.py --check        # prints size and SHA-256 of each file present; a value not yet in the manifest is reported, not failed
python3 -I scripts/corpus/test_long_files.py            # unit tests (no FFmpeg needed)
```

`--generate` checks each file's duration (600 s ± 1 s), because FFmpeg ends a file cleanly on SIGTERM and exits 0: a file cut
short by a kill would otherwise look finished.
