<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Release and packaging

**Status: in use** for one target: release archives of `sme` for `linux-x64`, default and GPL, built locally and
mailed to Stratos after every serving merge (0.1.50 is the latest). **Planned:** the other three RIDs, the NuGet
package, CI builds, signing, public releases. **Later:** crates on crates.io, Android RIDs.

What SME ships, to whom, and how a build reaches its first user. Sources: E-01, E-04, E-11, E-17, E-21, E-25, E-28; `scripts/release/`,
`scripts/native-libs.sh`, `scripts/build-native.sh`; [NATIVE.md](../NATIVE.md); cards in
step 9 and REL-01 in step 1.

## What is shipped

| Artifact | Contents | Licence | Status |
|---|---|---|---|
| `sme-<version>-linux-x64.tar.gz` | `sme`, `LICENSE`, `UPSTREAM.md`, `RELEASE.md` (generated; includes SERVED.md) | LGPL-2.1-or-later | **In use** |
| `sme-<version>-linux-x64-gpl.tar.gz` | The same, built with `--features gpl`: libx264 and libavcodec's H.264 decoder linked statically; plus `COPYING.x264`, `COPYING.LGPLv2.1`, `NATIVE.md` | GPL-2.0-or-later as a whole | **In use** since 0.1.46; the one Stratos uses (E-11 D1) |
| Archives for `linux-arm64`, `win-x64`, `osx-arm64` | as above | as above | **Planned**; never cross-built |
| NuGet package `StratosMedia.Engine` | managed API + native library per RID; default build only | LGPL-2.1-or-later | **Planned** (ABI-04); unpublished ([C ABI](c-abi-connector.md)) |
| Rust crates `stratosmedia-*` on crates.io | | | **Later**, when the C ABI is stable (E-04) |

- One executable, statically linked; nothing is downloaded at run time (Stratos D-25).
- No file in an archive is named like FFmpeg's programs (E-03). A second copy named `sme-probe` comes with card
  REL-01 (E-17).
- The archive is reproducible: fixed order, owner and times, with a `.sha256` next to it.
- The GPL archive's corresponding source is the tagged commit of this repository plus the native tarballs named by
  SHA-256 in NATIVE.md.

## From merge to Stratos — in use

```mermaid
flowchart LR
    merge["A merge that changes serving"] --> bump["Version bump"]
    bump --> gate["Gate: check-all"]
    gate --> push["Push main"]
    push --> build["build-archive.sh<br/>default and --gpl"]
    build --> mail["Mail to Stratos:<br/>path, sha256, commit, what changed, SERVED.md"]
    mail --> test["Stratos installs it on its test server"]
    test --> back["Stratos mails back:<br/>served and fallback counts, differences"]
    back --> merge
```

- **Stratos is the first user.** Its server runs `sme` as the front door, with jellyfin-ffmpeg as the fallback. It
  tests every build and reports back. Its `SME_REPORT` lines show which commands still fall back, which
  steers what is served next.
- **Stratos's Docker image** needs nothing new for `sme`: one static executable, as with the portable jellyfin-ffmpeg
  archive it already carries (VID-02 §7).
- Release archives are kept out of build-output folders, so a clean build does not delete them.

## Versions

- The workspace version in `Cargo.toml` is bumped for every build mailed to Stratos: 0.1.0 on 2026-10-23, 0.1.50 on
  2026-11-06.
- E-04 says versions come from git tags (`vX.Y.Z`, MinVer for .NET). The repository has no tag yet. **From now on
  every build mailed to Stratos is tagged `v0.1.N` on its commit and the tag is pushed (E-28);** MinVer for .NET when
  the package is first built for release.
- The C ABI has its own number, `SME_ABI_VERSION` (6), checked at load.

## Licences in a release

- **Default build:** LGPL-2.1-or-later, the core plus LGPL-compatible dependencies only (E-01). The core has no
  third-party runtime dependency today.
- **GPL build:** turned on explicitly; GPL-only code under `crates/gpl/`; a separate, clearly named download (E-04,
  E-11).
- **Ported code** keeps its upstream licence and copyright; `UPSTREAM.md` travels in every archive.
- **Gates:** the header check, `cargo deny` (licences and RustSec advisories), the NuGet licence gate and audit.
- **Lawyer check** of the licence model, with Stratos LEG-04, before the first public release.

## Platforms

Server targets are 64-bit only: `linux-x64`, `linux-arm64`, `win-x64`, `osx-arm64` (E-04, E-05). Only `linux-x64` is
built. Three things are Unix-shaped today and need work for Windows: the fallback replaces the process, signals are
forwarded, and the native build script (card REL-03). **The order (E-28):** `linux-arm64` next, as soon as Stratos wants
an ARM image (REL-02); `win-x64` and `osx-arm64` in the packaging step before the first public release (REL-03,
REL-04). 32-bit and Android targets are for player builds only: **Later** (E-14).

## Planned

| Part | Card | Waits for |
|---|---|---|
| Package and archives per RID, built in CI | ABI-04, CI-08 | A first CI run on GitHub (started manually; E-27). No package is published before the session API (E-25) |
| The `StratosMedia` prefix on nuget.org; crates.io names | Open question | Account owner |
| Release signing for Windows and macOS binaries and the NuGet package | Open question | Account owner (money, accounts) |
| Branch rules, Dependabot, secret scanning, private vulnerability reporting | Open question | The repository becoming public |
| Public releases | REL-05 | The lawyer check; the real Jellyfin run (CLI-14); a decision on timing |

## Milestones

The roadmap keeps the milestones E0 to E7 and says which steps reach them. E2 (direct
stream in the Rust core) and E3 (`sme` serves the direct-stream commands) are reached. Packages on all RIDs is E5,
reached by step 9. The milestone "no fallback for the server commands" (E6) is where steps 1 to 5, 7 and 8 lead.
