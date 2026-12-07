<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# sme-media

The media core of the Stratos Media Engine (E-07): probing, demuxing and muxing of MP4/MOV, Matroska/WebM,
fragmented MP4 and HLS, and text subtitles, in safe Rust (`#![forbid(unsafe_code)]`).

Every byte of a media file is treated as hostile (`docs/architecture/security.md`): every size, offset and count is
checked against what remains and against a named limit, arithmetic on file values is checked, loops advance,
nesting is walked with an explicit stack, and a malformed file is a normal result (offset plus a short reason),
never a panic.

## Modules

| Module | What it is | State |
|---|---|---|
| `source` | Read-only, bounds-checked byte access over a slice or any `Read + Seek` | in use |
| `limits` | Named limits with the reason for each (`PROBE-01-limits.md`, `corpus/golden/specs/limits.json`) | in use |
| `malformed` | The malformed-file error: offset and fixed reason; real I/O errors are kept apart | in use |
| `probe` | The probe model shared by the container probes (times in ms, exact time base kept) | in use |
| `mp4` | MP4/MOV box reader and walker (`mp4::boxes`) and the MP4 probe (`mp4::probe`) | draft |

Planned, from the DAY and PROBE plans: Matroska (EBML) reader and probe, fMP4 writers, HLS playlists, SRT/WebVTT
subtitles.

## Tests

```bash
cargo test -p sme-media
```

- `crates/sme-media/src/**`: unit tests next to the code.
- `crates/sme-media/tests/`: integration tests (`mp4_boxes.rs`, `mp4_probe.rs`, `limits_spec.rs`). The fixtures
  they read are in `crates/sme-media/tests/fixtures/` (tiny files, each with a note on how it was made).
- Golden outputs live in `corpus/golden/` (see its `README.md`); the comparison rules are in `docs/architecture/proof-testing.md`.
- Every parser has random-input tests and a fuzz target (`fuzz/`).

## Where to read more

- `docs/architecture/OVERVIEW.md`: the design of the engine; the core is Rust and lives here.
- `docs/architecture/security.md`: the rules every parser follows for hostile input.
- `docs/architecture/probe-containers.md`: probing and the container readers.
