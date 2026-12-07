<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Contributing to the Stratos Media Engine

**The project does not accept pull requests or issues for now.** It is developed by a small team, and the repository is
published so that you can read, build and use the code under its licence. Pull requests and issues opened in the
meantime will be closed without review.

Security reports are the exception: please follow [SECURITY.md](SECURITY.md) and report privately.

The rest of this file describes how contributions will work once the project opens up.

## Signing off your commits (DCO)

Every commit needs a sign-off line. It is your statement that you wrote the change (or may pass it on under the
project's licence) and that you accept it becomes part of a public, permanent history, with your name and email. It is
the [Developer Certificate of Origin](https://developercertificate.org/); read it there, it is short.

Add the line with `git commit -s`:

```text
Signed-off-by: Your Real Name <your.email@example.com>
```

- Use your real name and the email of your Git author identity. Anonymous or throwaway names are not accepted.
- For commits you have already made, `git rebase --signoff origin/main` adds the line, then
  `git push --force-with-lease` (your own branch only). On the GitHub web editor, tick "Sign off and commit changes".
- No CLA: you keep your copyright, and your contribution is licensed under the project's licence.

## Licence of contributions

- Everything is **LGPL-2.1-or-later**; every file starts with its SPDX header
  (`# SPDX-License-Identifier: LGPL-2.1-or-later` plus a copyright line, `#` or `//` or `<!-- -->` as the file type needs).
  Check it with `python3 -I scripts/ci/check-headers.py .`.
- Code that is only part of the GPL build (x264, x265, GPL-only filters) goes under `crates/gpl/` and may be GPL.
- Code ported from **FFmpeg or jellyfin-ffmpeg** is welcome, with its original copyright notice kept, a
  `Derived from:` line and a row in [UPSTREAM.md](UPSTREAM.md). Check the licence in **the file's own header**:
  LGPL files may go into the core, GPL-only files only into the GPL build.
- **Do not copy code from Jellyfin's server** (GPL); its command lines may be studied, its code not copied.
- Never name a file, program or alias `ffmpeg`.

## Development setup

- .NET 10 SDK, Rust stable via `rustup` (`rust-toolchain.toml` picks the version and components), Python 3, git.
- For licence, advisory, and dependency policy checks: `cargo install --locked cargo-deny`.
- Reference sources (optional, for porting work): `bash upstream/fetch-upstream.sh`.
- Reference FFmpeg for comparison tests: [tools/reference/README.md](tools/reference/README.md).
- Test media corpus tools (synthetic and downloaded samples): [scripts/corpus/README.md](scripts/corpus/README.md).
- Research review tools (citation verification): [scripts/review/README.md](scripts/review/README.md).

Run all verification checks locally before sending a change:

```bash
bash scripts/check-all.sh          # runs Cargo, .NET, CI gates, and all test scripts
bash scripts/check-all.sh --quick  # skips dotnet test and cargo deny for quick feedback
```

Or run the individual checks manually:

```bash
cargo build && cargo test && cargo clippy --all-targets -- -D warnings && cargo fmt --check
cargo deny check
dotnet build StratosMedia.Engine.slnx -v q && dotnet test --solution StratosMedia.Engine.slnx
python3 -I scripts/ci/check-headers.py .
```

## Where code goes

The media core is **Rust**. C# is only the connector.

| Work | Goes in |
|---|---|
| Containers, probe, mux, HLS, subtitles | `crates/sme-media` (Rust; limits and malformed results as in the hostile-input rules) |
| The `sme` program and its command line | `crates/sme-cli` |
| The C ABI (`crates/sme-ffi/include/sme.h`, `crates/sme-ffi`) | `crates/sme-ffi` and `crates/sme-ffi/include/sme.h`, changed in one commit |
| The NuGet API over the C ABI | `src/StratosMedia.Engine` (no media parsing in C#) |
| GPU and filter plane | `crates/sme-gpu` (empty until its epic) |
| Code only for GPL builds | `crates/gpl/` |

C# tests (`tests/StratosMedia.Engine.Tests`) cover the connector only. Rust tests sit next to the code and in
`crates/<crate>/tests/`.

Fixtures and goldens:
- Small test media (at most 64 KiB) is generated with the reference FFmpeg from lavfi sources, and committed with a
  note on how it was made. See [crates/sme-media/tests/fixtures/README.md](crates/sme-media/tests/fixtures/README.md).
- Expected outputs live in [corpus/golden/](corpus/golden/README.md). Never commit media you do not own, or large files.

## Code style and testing

- Rust: edition 2024, `cargo fmt`, Clippy with `-D warnings`, no suppressions (`#[allow]`), docs on every public item.
  `unsafe` only in the small leaf crates that cross a native boundary, each block with a `// SAFETY:` comment.
- C#: XML docs on every public member, no `unsafe`, no media parsing (the connector only).
- Every media file is hostile: sizes, offsets and counts from a file are checked against named limits, with no panics on
  file data. Every parser gets malformed-input tests, a property test and a fuzz target.
- New code has tests; a fixed bug gets a test that failed before the fix. See [docs/architecture/security.md](docs/architecture/security.md).
