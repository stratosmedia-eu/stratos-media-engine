<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# C ABI and connector

**Status: built, not served.** The C ABI (version 6, 18 functions) and the C# connector cover probing only, with
tests on `linux-x64`. No program uses them in production: Stratos runs the `sme` program. The NuGet package is not
published. **The C ABI stays at the probe until the session API is designed with server mode (E-25): later.**

How programs other than the `sme` program reach the Rust core. Sources: E-02, E-04, E-07, E-25; code in `crates/sme-ffi`
(`include/sme.h`, its [README](../../crates/sme-ffi/README.md)) and `src/StratosMedia.Engine`; research
ABI-R1, ABI-R2; cards ABI-08
(step 1) and ABI-04 (step 9).

## Layers

```mermaid
flowchart LR
    app[".NET program"] --> api["Managed API<br/>MediaProbe, SmeContext, EngineInfo, SmeLog"]
    api --> nm["Interop/NativeMethods<br/>(LibraryImport, internal)"]
    nm --> abi["C ABI: libsme_native<br/>sme_* functions, sme.h"]
    c["C, C++, other languages"] --> abi
    abi --> core["sme-media"]
```

The `sme` program does not go through the C ABI. It links the Rust crates directly, so it needs no .NET (E-07).

## The C ABI — Built

Rules (E-02, code-style.md "The C ABI", [security](security.md)):

- Only C types cross: fixed-width integers, `size_t`, pointers, pointer plus length. Text is UTF-8 with a length.
- Every function returns an `int32_t` status and writes results through out-parameters. Buffers follow the
  "required length always written, `SME_ERR_BUFFER_TOO_SMALL` when short" pattern.
- Objects are opaque handles: `sme_<thing>_create` or `_open`, freed by `sme_<thing>_free`.
- Every pointer and length is checked at the boundary. A panic is caught and becomes `SME_ERR_INTERNAL`.
- `SME_ABI_VERSION` is checked at load. A breaking change bumps it together with `NativeMethods.AbiVersion`.
- `sme.h` is written by hand and stays so (E-25). `scripts/ci/check-abi.py` checks it against the Rust exports and
  `NativeMethods` in the gate.

| Group | Functions | Status |
|---|---|---|
| Version, last error, log callback | `sme_abi_version`, `sme_hello`, `sme_last_error`, `sme_set_log_callback` | **Built** |
| Context | `sme_context_create`, `_id`, `_free` | **Built** |
| Byte streams: the caller hands over read and seek callbacks | `sme_stream_create`, `_read`, `_cancel`, `_free` | **Built** |
| Probe: open from a stream or from memory, read format and streams | `sme_probe_open`, `_open_memory`, `_format`, `_format_name`, `_stream_info`, `_stream_bytes`, `_free` | **Built** |
| Sessions: remux, transcode, seek, cancel | none | **Later**: one session API, designed with server mode (E-25; card SRV-01) |

`sme-ffi` follows the leaf-crate pattern of E-11 D5 since ABI-08 (E-25): the crate opts out of `forbid(unsafe_code)`
as a whole, every `unsafe` block lives in the leaf functions of `src/raw.rs`, and no per-function allow is left
(`crates/sme-ffi/README.md`): **Built**.

## The connector — Built

The NuGet package `StratosMedia.Engine` is **only the connector** (E-07): it parses no media.

- **What it does:** owns native handles in `SafeHandle`s, turns status codes into results or `SmeException`, turns
  native structs into managed records, and turns a .NET `Stream` into the byte-stream callbacks.
- **Public API today:** `MediaProbe.ProbeAsync(Stream, CancellationToken)` and `MediaProbe.Probe(ReadOnlySpan<byte>)`
  returning a `ProbeResult`; `SmeContext`; `EngineInfo`; `SmeLog`.
- **A malformed media file is a result value**, never an unhandled exception.
- **Rules:** no `unsafe` blocks, `LibraryImport` only in `Interop/NativeMethods`, callbacks catch every exception,
  times in milliseconds or as a `Rational`, AOT-compatible (an AOT smoke test exists in `tests/`).
- **Tests** cover the connector, not media parsing: calls reach the C ABI, handles are freed, statuses map correctly,
  streams and cancellation cross the boundary (testing.md).

## Packaging — Planned (ABI-04, E-04)

- The package carries the managed API plus the native library per RID under `runtimes/<rid>/native/`:
  `linux-x64`, `linux-arm64`, `win-x64`, `osx-arm64` first. A missing RID fails `dotnet pack`.
- Only `linux-x64` has ever been built. The package is the **default build** (E-01): no GPL part.
- No package is published before the session API exists (E-25).
- Publishing also waits for approval: the `StratosMedia` prefix on nuget.org is requested, not confirmed.
- Android RIDs (ABI-05) and crates on crates.io under `stratosmedia-*` (E-04): **Later**.

## Direction (E-25)

Everything served so far is reachable through the program only, and the C ABI stopped at the probe on 2026-10-23.
It stays there: one session API (remux, transcode, seek, cancel) is designed
together with server mode (E-14), so that the C ABI and `sme serve` share one model. Until then Stratos uses the
program, and the connector is the probe.
