<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# sme-cli

The `sme` program (E-03): a command line compatible with FFmpeg's, for the commands media servers send (first target:
the commands Jellyfin's `EncodingHelper` builds, and Stratos's background jobs). The product is "Stratos Media Engine";
the program is `sme`. Never ship a file or alias named `ffmpeg`.

`sme` is the **front door**: it answers the commands it **serves** with its own code and hands
every other command to the **fallback** (a real FFmpeg, or ffprobe for probes). What it serves today is listed, option by
option, in [`docs/SERVED.md`](../../docs/SERVED.md); the rows in [`docs/COVERAGE.md`](../../docs/COVERAGE.md) follow it.

## What is in this crate

| Module | What it does |
|---|---|
| `args` | The typed parser for FFmpeg-style command lines (CLI-01, CLI-R2): global options, inputs and outputs; nothing is executed or passed to a shell. A parse error names the option, never a value |
| `route` | The **route** decision (E-06, CLI-01): **handled** by the probe or the **direct-stream HLS** family, or the fallback, with the first **fallback reason** found; an **allow-list**, never a guess |
| `stream_spec` | Stream specifiers (`v:0`, `a:m:language:eng`, `3`) as typed values: the subset of CLI-R2 §8, anything else is an error |
| `probe_mode` and `probe_json` | The **probe** family: answers `ffprobe -show_*` JSON for an MP4/MOV input when the **missing-field gate** is empty; otherwise the fallback |
| `remux_mode` | The **direct-stream HLS** family: `-ss` (**input seek**), the run of the remux into fMP4 HLS, and the **progress block** |
| `input` | The **loopback input** (`http://` with a loopback IP literal, read with **range reads**), and `file:` and local paths; protocol whitelist and output paths |
| `report` | `SME_REPORT`: the served-or-fallback record, one JSON line per run |
| `fallback` | Runs a real FFmpeg with an argument list (`Command::arg`) for everything SME does not serve |

`lib.rs` exposes the parser so that tests and other crates can reach it; `main.rs` is the `sme` binary.

## How it behaves today

- A command is **served** when it is in one of the two families and every option and value is on the allow-list (see
  `docs/SERVED.md` for the exact lists). Otherwise it goes to the fallback unchanged, with the same arguments, and its
  output and exit code are FFmpeg's.
- **Probe:** `sme probe` answers ffprobe JSON for MP4, MOV and Matroska input with H.264 (with a VUI) and AAC-LC, AC-3, E-AC-3 or Opus audio (`docs/SERVED.md` has the exact list)
. Matroska, WebM, TS, fragmented MP4 and any other codec go to the fallback.
- **Direct-stream HLS:** served for MP4 and MOV input when the command is Jellyfin's exactly, with input
  `-ss`, the loopback input and the progress block. Matroska, WebM and MPEG-TS input go to
  the fallback. A run refused before it writes output (for example an HTTP input that fails a check) is handed over, so no partial output is left.
- **Where input and output may be:** a local path, a `file:` URL, or an `http://` loopback input when
  `-protocol_whitelist` names `http` and `tcp`. A name host, a redirect, a `404`, or a server that ignores `Range` goes
  to the fallback.
- **Output on stderr:** a served run prints nothing on stderr (FFmpeg's stats line is not written). Use `-progress` to
  follow a served run.
- **No URL secrets in output (E-26, LIVE-06):** `sme` never writes a URL's user information (`user:password@`) or
  query (`?…`) to stderr, logs or `SME_REPORT`. Every message naming an input or output formats the URL through one
  shared helper (`format_url_for_output`, keeping scheme, host, port and path only). The fallback still receives the
  command-line arguments unchanged (hiding secrets in FFmpeg's own output is FFmpeg's job).
- Without `SME_FFMPEG_PATH`, `-version` answers with SME's own version and everything else that is not served fails
  closed (exit 125, `EXIT_FALLBACK_UNAVAILABLE`) with a one-line reason. On Unix a real FFmpeg replaces the `sme`
  process, so its output and exit code are the same.
- SME never searches `PATH` for a program named like itself and refuses to run itself as the fallback.

## Tests

```bash
cargo test -p sme-cli
```

- `tests/fallback.rs`: the fallback cases (`CLI-01-fallback-cases.md`).
- `tests/vectors.rs`: the CLI-01 vectors (`CLI-01-vectors-*.md`) against the typed parser.
- `tests/proptests.rs`: random argument vectors never panic, and the router's contract holds for generated commands.
- `tests/remux_seek.rs`: input `-ss` against the reference (CONT-01 rows).
- `tests/http_input.rs`: the loopback input, refused responses (before any write), and the probe over HTTP.
- `tests/no_secrets.rs`: URL credentials and query strings across all six command families never appear in stderr or
  `SME_REPORT`; fallback receives arguments unchanged (E-26, LIVE-06).
- `tests/progress.rs`: the progress block.
- `tests/probe_json.rs`, `tests/probe_parity.rs`, `tests/probe_reference.rs`, `tests/probe_corpus.rs`: the probe against
  ffprobe's JSON.
- `tests/report.rs`: the `SME_REPORT` lines.
- `tests/common/`, `tests/support/`: shared helpers.

Tests that need a real FFmpeg read `SME_FFMPEG_PATH` and are skipped with a reason when it is not set.

## Where to read more

- Decisions E-03 (the command line) and E-05 (the fallback is transitional).
- `docs/SERVED.md`: what `sme` serves itself, and the fallback reasons.
- `docs/COVERAGE.md`: what SME supports, row by row.

## `SME_REPORT`: how much `sme` serves

Set `SME_REPORT` to a file and every run appends one JSON line (unset or empty: nothing is written). The count of
`served` lines over all lines is the share of commands that no longer need FFmpeg (`docs/COVERAGE.md`, "Measuring what
`sme` serves").

```json
{"time":"2026-10-23T10:02:44Z","version":"0.1.0","mode":"fallback","family":"probe","reason":"not probed yet: streams.color_range","args_hash":"4231b99b…"}
```

- `mode`: `served` (`sme` answered with its own code and finished without error), `fallback` (the command went to
  FFmpeg or ffprobe, or failed closed because none was configured), or `failed` (`sme` started serving the command
  and ended with an error without falling back).
- `family`: `probe`, `hls-direct`, `progressive-mp4`, `subtitle-srt`, `subtitle-extract`, or `subtitle-encode` when the
  command is in that family (even if it fell back or failed), otherwise `null` (`-version`, unknown commands).
- `reason`: `null` when served. When `mode` is `fallback`, a short **fallback reason** code or message without paths:
  - codes: `parse`, `unsupported_option`, `unsupported_value`, `unsupported_input`, `unsupported_output`,
    `wrong_file_count`, `not_all_copy`, `missing_option`, `not_utf8`;
  - a `parse` reason also says where parsing stopped, by option name only: `parse: unknown option -foo`,
    `parse: missing value for -i`, `parse: stream specifier on -hls_time`, `parse: unknown program`; an
    `unsupported_option` or `unsupported_value` reason names the option the same way (`unsupported_value: -hls_segment_type`,
    `unsupported_value: -map`). A value, path or URL is never written;
  - a message: `not probed yet: <missing fields>` (the missing-field gate), `no plan: <why>`, `not run: <why>`, or
    `mid-run hand-over` (direct-stream HLS handed the rest of the run to FFmpeg).
- When `mode` is `failed`, `reason` is one of the fixed short codes below, never a path, value or URL (CLI-06):
  - `stdout_write` (`probe`: writing or flushing stdout failed);
  - `write_failed` (`hls-direct`, `progressive-mp4`, `subtitle-srt`, `subtitle-extract`, `subtitle-encode`: writing the
    output failed);
  - `progress_write` (`hls-direct`: creating or writing the `-progress` file failed);
  - `playlist_failed` (`hls-direct`: writing the playlist failed);
  - `malformed`, `unsupported`, `read_failed`, `build_failed`, `invalid_run`, `remux_failed` (`hls-direct`,
    `progressive-mp4`: a container/source, fragment-build or run-state error after the remux started).
- The options Stratos's background jobs send (`-progress`, `-protocol_whitelist`, `-ar`, `-t`, `-quality`, `-vf`,
  `-output_ts_offset`, `-frames`) are in the option table, so those commands parse and fall back with a family reason
  (`unsupported_input`, `unsupported_option`).
- `args_hash`: SHA-256 (hex) of the arguments, each followed by a NUL byte. Paths and arguments never appear in clear
  text (Stratos D-25); equal commands have equal hashes, so repeats can be counted.
- A report that cannot be written (folder missing, disk full, no permission) is ignored silently: what `sme` does and
  FFmpeg's stderr stay the same. Lines are appended with one write, so concurrent runs give whole lines.
- For `probe` and the remux families, the line is written only once the run finishes: `served` only when writing stdout
  or outputs succeeds, `fallback` (`mid-run hand-over`) if FFmpeg took over mid-run, or `failed` when the engine ended
  with an error.
