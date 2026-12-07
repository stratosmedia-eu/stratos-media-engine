<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Security

**Status: in force** for all Rust code: hostile-file rules, named limits, no `unsafe` outside leaf crates, the
fallback's safety rules, licence and advisory gates. **Planned:** scheduled fuzzing and Miri (CI-04, step 1), no
secrets in output (LIVE-06, step 5),
private vulnerability reporting on GitHub (needs the repository public), porting the C decoders that still read
hostile bytes (E-09 step 4).

The safety design of SME. The rules themselves are in security.md and E-02, E-11;
this page shows how they fit the architecture. Reporting: [SECURITY.md](../../SECURITY.md).

## Why this is the centre of the design

A media server reads files from users' libraries, downloads and network streams. Most FFmpeg CVEs are parser bugs.
SME's reason to exist next to FFmpeg is to read those bytes in memory-safe code.

## Where hostile bytes go

```mermaid
flowchart LR
    file["Media file or network bytes<br/>(attacker-controlled)"] --> parse["Container readers, codec header readers,<br/>subtitle readers: safe Rust, no unsafe"]
    parse --> ported["Ported decoders (AC-3, E-AC-3, DTS):<br/>safe Rust"]
    parse --> native["libavcodec's H.264 decoder: C<br/>(GPL build, through sme-avcodec-sys)"]
    ported --> enc["Encoders and drivers:<br/>see only decoded frames"]
    native --> enc
    args["Command line"] --> typed["Typed command line;<br/>never a shell string"]
```

| Boundary | Rule | Status |
|---|---|---|
| File and network bytes into parsers | Every size, offset, count and timestamp is attacker-controlled: checked against what remains and against a **named limit** before use; checked arithmetic; no truncating casts | **In force** |
| Nesting and loops | An **explicit stack** with a depth limit, never recursion on file nesting; every loop advances | **In force** |
| Bad input | A **malformed file** is a normal result with an offset and a short reason; no panic, hang or leak; messages never echo file content | **In force** |
| Paths and URLs found inside files | Data. `sme` never opens them on its own ([network and live](network-live.md)) | **In force** |
| `unsafe` | Forbidden by the workspace lint. Allowed only in leaf crates that cross a native boundary: `sme-ffi`, `sme-avcodec-sys`, `sme-x264-sys`; every block has a `// SAFETY:` comment and a maintainer review | **In force** |
| The C ABI | Every pointer and length validated; panics caught; handles checked ([C ABI](c-abi-connector.md)) | **In force** |
| The command line | Parsed into a typed structure. The fallback runs FFmpeg with an argument list, never through a shell | **In force** |
| The fallback's path | From the administrator's environment only; no `PATH` search; `sme` refuses to run itself | **In force** |
| Output files | Created as given; `sme` deletes only files it created | **In force** |
| Supply chain | Licence and RustSec gates (`cargo deny`, NuGet audit); locked builds; native tarballs pinned by SHA-256; upstream checkouts never built | **In force** |
| Reports | `SME_REPORT` holds no paths, values or URLs | **In force** |
| URLs in output | `sme` never writes a URL's user information or query to stderr, logs or the report (E-26) | **Decided**; in code with LIVE-06 |

## What is still C

Honest limits of the promise today:

- **The fallback.** Every command `sme` does not serve is parsed by the real FFmpeg, in C. A hostile file in a shape
  `sme` does not serve is as dangerous as before. The promise grows with [SERVED.md](../SERVED.md) and is complete
  only when the fallback is gone (E-05).
- **The H.264 decoder in the GPL build.** The bitstream is parsed by libavcodec's C, the same exposure as the
  reference. Our Rust demuxer checks the container first. E-09 puts FFmpeg's H.264 and HEVC decoders on the port list
  for this reason, after libass, the hardware glue and libplacebo.
- **libass, when burn-in arrives.** Subtitle files are hostile input. Burn-in starts with native libass (E-23), so
  its C reads those bytes until the port `sme-ass`, the first of E-09's later ports, replaces it
  ([subtitles](subtitles.md)).
- **Encoders and hardware drivers stay called.** They see decoded frames, not file bytes (E-09).

## Fuzzing and review

- Every parser gets a fuzz target and a random-input property test in the same card that adds it; a crash or hang
  becomes a regression test with the minimised input before the fix (security.md). There are 175 targets.
- No scheduled fuzzing run exists yet. Card CI-04 adds a weekly local run, a fixed time per target (E-27).
- New `unsafe` code is reviewed with particular care: pointer validity, lengths, alignment, aliasing,
  lifetime, thread safety, the panic boundary.
- Ports are reviewed line by line against the upstream source at merge. Upstream bugs found this way go back upstream;
  **security bugs go privately** to the project's security contact, never as a public PR
  ([contributing back](contributing-back.md)).

## Privacy

No ads, tracking, telemetry or analytics (Stratos D-25). `sme` never contacts the network on its own. Diagnostics, if
ever, are opt-in and local. A dependency that phones home is refused like a wrong licence.

## Reporting

Vulnerabilities are reported privately. GitHub's private reporting is switched on when the repository becomes public;
there is no security mailbox yet (SECURITY.md). An unfixed vulnerability is never discussed in a
public issue or commit message.
