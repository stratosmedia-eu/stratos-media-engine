<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Stratos Media Engine (SME)

A media engine for media servers. The media core is **Rust**:
probing, demuxing, muxing, HLS, subtitles, the GPU and filter plane and the `sme` program. **C#** is only the connector: the
`StratosMedia.Engine` package wraps the C ABI and parses no media. The existing hardware codecs and codec assembly are kept
as they are, never rewritten.

- **`sme`**, a program with a **command line compatible with FFmpeg's** for the commands media servers send
  (Jellyfin's first). Anything SME does not handle yet is passed to a real FFmpeg, so a server can point its FFmpeg
  path at `sme` and keep working. The goal is a full engine that needs no fallback; [docs/COVERAGE.md](docs/COVERAGE.md) lists
  what is supported and planned.
- **The fallback** runs the FFmpeg named by `SME_FFMPEG_PATH` (and `SME_FFPROBE_PATH` for probes). Without it, a command
  that `sme` does not serve exits with status 125 and a one-line reason. The run report (`SME_REPORT`, one JSON line per
  run) records whether `sme` served a command or handed it over; the fields are in
  [crates/sme-cli/README.md](crates/sme-cli/README.md).
- **`StratosMedia.Engine`**, a NuGet package with a native C# API (and a C ABI for other languages).

SME is part of the [Stratos](https://github.com/stratosmedia-eu) media ecosystem and is built for its server first,
but it is a separate project that any media server can use.

## Status

**In development.** The engine answers a command itself only when its output equals the
reference's (jellyfin-ffmpeg 8.1.3); every other command goes to the fallback. [docs/SERVED.md](docs/SERVED.md) lists what
`sme` serves today, and it is the source for this section. In short:

- **Probe** (`sme probe`, ffprobe JSON): MP4 and MOV with H.264 (with a VUI) or HEVC video and AAC-LC, AC-3, E-AC-3 or Opus
  audio; Matroska and WebM with H.264, AAC-LC, Opus and SubRip streams (the exact fields are in `docs/SERVED.md`).
- **Direct stream to HLS with fMP4 segments** (video and audio copied): MP4, MOV, Matroska and WebM with H.264 video (and HEVC
  from MP4/MOV) and AAC-LC, AC-3, E-AC-3 or Opus audio (with the exceptions listed in `docs/SERVED.md`), in Jellyfin's and Stratos's command shapes (and Stratos's live line with absolute `-map 0:<i>`), with
  input `-ss`, an HTTP input on a loopback address and `-progress`.
- **[Stratos](https://github.com/stratosmedia-eu)** runs `sme` as its front door: every FFmpeg call of its server goes
  through `sme`, which answers what it serves and hands the rest over.
- **Everything else** (other codecs, transcodes, subtitles, trickplay, the other output formats) goes to the configured FFmpeg,
  with the same arguments and exit code.

The C ABI (`crates/sme-ffi`) and the connector are early. Nothing is published on nuget.org or crates.io yet.

## Building

Needs a stable Rust toolchain (`rustup`; `rust-toolchain.toml` selects it), Python 3 and, for the C# connector, the
.NET 10 SDK. For licence and advisory checks, install `cargo-deny` if not already installed:
`cargo install --locked cargo-deny`.

The media core is Rust (`crates/sme-media`, `crates/sme-cli`, `crates/sme-ffi`); C# is only the connector
(`src/StratosMedia.Engine`). Build and test the Rust side on its own:

```bash
cargo build && cargo test
```

Then the connector, which also builds the native library (`libsme_native`) for your machine with cargo:

```bash
dotnet build StratosMedia.Engine.slnx && dotnet test --solution StratosMedia.Engine.slnx
```

A release library per platform: `bash scripts/build-native.sh <rid>` (linux-x64, linux-arm64, win-x64, osx-arm64).

The `sme` program is released as an archive for one platform, built on that platform:

```bash
bash scripts/release/build-archive.sh [rid]   # default linux-x64
```

It writes `artifacts/release/sme-<version>-<rid>.tar.gz` with `sme`, `LICENSE`, `UPSTREAM.md` and `RELEASE.md`, and a
`.sha256` file next to it. No FFmpeg program is in the archive.

Test media is small and generated: the fixtures in `crates/sme-media/tests/fixtures/` (see its README) and the goldens
in `corpus/golden/` (see its README). Where code goes, and the fixture rules, are in
[CONTRIBUTING.md](CONTRIBUTING.md#where-code-goes).

Run all local verification checks (Cargo, .NET, CI gates and test suites):

```bash
bash scripts/check-all.sh          # full suite
bash scripts/check-all.sh --quick  # quick mode (skips dotnet test and cargo deny)
```

Tooling and references:
- Pinned reference FFmpeg build for comparison tests: [tools/reference/README.md](tools/reference/README.md)
- Test media corpus tools (synthetic generation and downloads): [scripts/corpus/README.md](scripts/corpus/README.md)
- Review helpers for checking citations against upstream sources: [scripts/review/README.md](scripts/review/README.md)

## Licence

**LGPL-2.1-or-later** ([LICENSE](LICENSE)), like FFmpeg's core. A build with GPL parts enabled (such as x264 or x265)
is GPL, like FFmpeg built with `--enable-gpl`. Code ported from FFmpeg and jellyfin-ffmpeg keeps its original
copyright and licence and is listed in [UPSTREAM.md](UPSTREAM.md).

SME is not FFmpeg and is not affiliated with the FFmpeg project or Jellyfin. FFmpeg is a trademark of Fabrice
Bellard.

## Contributing and security

The project does not accept pull requests or issues for now; see [CONTRIBUTING.md](CONTRIBUTING.md). Security reports go
through [SECURITY.md](SECURITY.md) (private reporting).
No telemetry, no tracking: SME never contacts the network on its own.
