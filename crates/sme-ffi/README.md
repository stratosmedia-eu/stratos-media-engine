<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# sme-ffi

The C ABI of the Stratos Media Engine (E-02): the library `libsme_native` (`.so`, `.dll`, `.dylib`) and its header
`include/sme.h`. It is the only boundary between the C# connector (`StratosMedia.Engine`) and the Rust core. Other
languages call the same functions.

## Exports (ABI version 6)

- Version and diagnostics: `sme_abi_version`, `sme_hello`, `sme_last_error`, `sme_set_log_callback`.
- Context: `sme_context_create`, `sme_context_id`, `sme_context_free`.
- Streams (ABI-02): `sme_stream_create`, `sme_stream_read`, `sme_stream_cancel`, `sme_stream_free`. The caller hands
  over a byte stream; the core reads it through callbacks.
- Probe (`src/probe_result.rs`): `sme_probe_open` (a stream) and `sme_probe_open_memory` give an
  `sme_probe_t` result handle; `sme_probe_format`, `sme_probe_format_name`, `sme_probe_stream_info`,
  `sme_probe_stream_bytes` read it; `sme_probe_free` frees it. The ABI-02 proof exports are gone since version 5;
  version 6 added probe fields.

`SME_ABI_VERSION` in `src/lib.rs` and `include/sme.h` are the same number. A breaking change bumps both, and the
managed `NativeMethods.AbiVersion` moves with them.

## Rules for every export

From the project code-style and security rules:

- Only C types cross the boundary: fixed-width integers, `size_t`, pointers, pointer plus length. New text is UTF-8
  with an explicit length, never NUL-terminated.
- Every function returns an `int32_t` status (`SME_OK` = 0) and writes results through out-parameters.
- Every pointer and length is validated at the boundary; a length above `isize::MAX` is refused.
- Panics are caught at the boundary and become `SME_ERR_INTERNAL`; nothing unwinds into C or C#.
- `unsafe` blocks live only in the leaf functions of `src/raw.rs`, each with a `// SAFETY:` comment.
  See "Unsafe code: the leaf-crate pattern" below.

## Unsafe code: the leaf-crate pattern

Since ABI-08 (E-11 D5, E-25) `sme-ffi` follows the pattern of `sme-avcodec-sys`: the crate opts out of the workspace's
`forbid(unsafe_code)` in its `Cargo.toml` as a whole, and carries no `#[allow(...)]` or `#[expect(...)]` attribute.

- **The exports** (`src/lib.rs`) carry the unsafe `#[unsafe(no_mangle)]` attribute and, where they take raw pointers,
  are `unsafe extern "C"` with a `# Safety` section; their bodies contain **no** `unsafe` block.
- **The leaf functions** (`src/raw.rs`) hold every `unsafe` block: `input_bytes`, `output_bytes` and `write_out` turn a
  caller's pointer into a slice or write an out-parameter after the cheap checks (null, alignment, `isize::MAX`);
  `call_log`, `call_read` and `call_seek` call one function the caller handed over. One job each, no logic around them.
- **The guard:** Clippy's `undocumented_unsafe_blocks` is denied, so every block has its `// SAFETY:` comment, and the
  unit test `unsafe_blocks_live_only_in_raw` fails when an `unsafe` block or `unsafe impl` appears in any other source
  file outside its tests. The tests (`src/lib.rs` tests, `tests/probe_abi.rs`) call the exports in `unsafe` blocks,
  each with its own SAFETY comment.

A new leaf function goes into `src/raw.rs` and gets a careful review (security rules).

## Tests

```bash
cargo test -p sme-ffi
```

The C ABI is tested from Rust with raw pointers, including null pointers, short buffers and invalid UTF-8. The same
functions are tested from C# through `StratosMedia.Engine` (`tests/StratosMedia.Engine.Tests/`).

## Where to read more

- The design notes: decisions E-02 and E-07, and the ABI-01 (errors) and ABI-02 (streams) cards.
