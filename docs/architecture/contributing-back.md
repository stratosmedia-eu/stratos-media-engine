<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Contributing back

**Status: prepared, nothing sent.** Upstream bug candidates are recorded, and three C patches for FFmpeg's AAC
encoder are ready. Every outgoing submission waits for approval. Handing ports to the community is **later**.

How SME gives back to the projects it ports from, and how outside contributors work on SME. Sources: E-10, E-01, E-20,
E-29;
a list of upstream fixes; [UPSTREAM.md](../../UPSTREAM.md);
[CONTRIBUTING.md](../../CONTRIBUTING.md).

## Why

The ports exist because hostile media breaks C parsers. Porting means reading FFmpeg's C line by line and comparing
outputs byte for byte, which finds bugs. Those fixes help every FFmpeg user. The LGPL already keeps SME's own code open
(E-10).

## The flow of a fix

```mermaid
flowchart LR
    port["A port finds a difference<br/>or a suspicious line in the C"] --> rec["Recorded in the upstream-fixes list:<br/>file, bug, patch, test"]
    rec --> ver["Verified at the pinned commit<br/>and against upstream master"]
    ver --> sec{"Security bug?"}
    sec -- "yes" --> priv["Privately to the project's security contact"]
    sec -- "no" --> br["Branch per fix on the skvorc-dev fork"]
    br --> ok{"Owner approves"}
    ok --> pr["Pull request upstream, under a maintainer's name"]
```

| Part | Rule (E-10) | Status |
|---|---|---|
| The list of candidates | Each fix is kept ready in a list of candidates | **In use**: six rows |
| Replicating a bug | A port reproduces an output-changing upstream bug to stay equal to the reference, and records it | **In use** (AAC encoder) |
| Verification | Confirm at the pinned commit, check upstream `master`, build a minimal generated input | **Done once** (UPF-01): three patches ready, none memory-safety, one already fixed upstream |
| Forks | `skvorc-dev/FFmpeg` and `skvorc-dev/jellyfin-ffmpeg`, under their original names; a branch per fix | Forks exist; **nothing pushed** |
| Submission | FFmpeg takes pull requests on code.ffmpeg.org (the project has an account) or patches on `ffmpeg-devel`. Each one needs approval | **Waiting for approval**: the rate-control fix (`aacenc.c` line 1101) goes first, after it has been reviewed; the two psychoacoustic patches are offered as a question to the maintainers (E-29, card UPF-02) |
| Security bugs | Privately to the project's security contact, never a public PR | Rule in force; none found so far |
| Other libraries (libass, libplacebo, …) | Forked under the original name only when we have a C fix for it | Not needed yet |

## Following upstream

- A weekly upstream check (MENG-02) reads new releases of FFmpeg, jellyfin-ffmpeg and Jellyfin and notes which
  COVERAGE rows a new patch touches. The pins are in `upstream/README.md`.
- A ported file keeps the commit it was ported from until it is re-checked. Today every port cites pristine FFmpeg
  n8.1.3.
- Tracking releases is the main running cost of the port strategy (E-11). The forks make the diffs easy to read.

## Handing ports to the community — Later

- Every port and wrapper is an `sme-<what>` crate in this repository while it grows: `sme-ass`, `sme-placebo`,
  `sme-h264`, `sme-hevc`, the hardware glue in `sme-gpu`; wrappers are `sme-<lib>-sys` (E-10). None of the port crates
  exists yet. A `sme-<lib>` crate is a safe wrapper first, and the port later replaces its inside under the same name
  (E-20; [codecs page](codecs.md)).
- A port starts with what Jellyfin uses, built with the upstream structure so the rest can follow. Then the whole
  library, for the community.
- A `skvorc-dev` repository is created for a port when needed, private until the port is finished and polished, then
  opened. New maintainers may rename it.
- The upstream and player communities are asked early whether they want the Rust version. No such contact is
  recorded yet.
- **Idea for when `sme` is finished:** a release-only copy for the FFmpeg community, after asking its developers.

## Contributing to SME

- **DCO sign-off** on every commit (`git commit -s`), no CLA (E-01). A sign-off check exists for pull requests.
- **Licence headers** on every file; a ported file keeps the upstream copyright, adds ours with a `Modified:` note and
  one `Derived from:` line per source file, and gets a row in `UPSTREAM.md`. The header check enforces it.
- **Jellyfin's server code** (GPL) is read only to learn its command lines. It is never copied.
- The repository is private today. Outside contributions start when it becomes public
  ([release and packaging](release-packaging.md)).

## A request to Jellyfin — Planned (CLI-05)

Jellyfin has no probe-path setting, which forces the `ffprobe` link of E-03. A small pull request adding the setting
is planned; sending it needs approval.
