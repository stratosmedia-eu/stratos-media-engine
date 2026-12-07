<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Security Policy

The Stratos Media Engine reads media files that may be hostile, so memory safety and robust parsing are central to
it. We appreciate the work of security researchers who help keep it safe.

## Reporting a vulnerability

Please **do not** report vulnerabilities in public issues, discussions or pull requests.

### GitHub private vulnerability reporting (preferred)

- Open the **Security** tab of [github.com/stratosmedia-eu/stratos-media-engine](https://github.com/stratosmedia-eu/stratos-media-engine/security/advisories/new)
- Click **"Report a vulnerability"** and fill in the form with details and steps to reproduce.

### Email

There is no security email address yet; one will be added here when the project has its own mailbox. Until then,
please use GitHub's private reporting.

## Response promise

SME is a volunteer, non-commercial open-source project, so responses are **best effort**. We aim to reply to a report
**within 7 days** and to keep you informed while we work on it. Serious issues are fixed first. We acknowledge the
report, confirm whether it affects SME, and, if so, agree on a fix and a coordinated disclosure date with you and
publish an advisory with the patched release.

## Supported versions

Before the first release, only the latest commit on `main` receives security fixes. Once releases begin, the
latest release receives fixes; older releases do not.

## Scope

**In scope:** everything in this repository:
- parsing of media files and streams (containers, subtitles, metadata): crashes, memory corruption, hangs, excessive
  memory use from a crafted file;
- the C ABI (`libsme_native`) and the managed API (`StratosMedia.Engine`);
- the `sme` program: argument handling, the fallback to FFmpeg (argument injection, running the wrong program),
  file handling;
- GPU code: resource leaks or out-of-bounds access triggered by input.

**Out of scope:**
- vulnerabilities in FFmpeg, jellyfin-ffmpeg, drivers or codec libraries themselves (report them upstream; tell us if
  SME's use of them makes things worse);
- the media servers that call SME (Stratos, Jellyfin, others) have their own policies;
- volumetric denial of service without an algorithmic flaw; attacks that need a compromised host.

## What to include

The affected component and version or commit; the type and your assessment of the impact; steps or a minimal,
harmless proof of concept (**a small crafted file is ideal**); your platform, GPU and driver if relevant; a suggested
fix if you have one.

## Coordinated disclosure and safe harbor

Please keep details confidential until a fix is released; we credit you in the advisory unless you prefer otherwise.
If you research in good faith, test only on your own systems, avoid harm to others' data and services, and give us
reasonable time to fix, we will consider your research authorized and will not take legal action against you.
