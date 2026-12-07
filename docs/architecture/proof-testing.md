<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Proof and testing

**Status: in force.** The reference build, the goldens, the comparison script, the reviewer's own variants and the
local gate are used on every merge. FFmpeg's FATE cases run opt-in through
`scripts/corpus/fate.py` / `scripts/check-all.sh --fate` (FATE-01, 2026-11-16: AC-3, E-AC-3, DTS core decode and AC-3
encode; the packet-level demuxer cases are still pending). **Planned** (step 1): scheduled fuzzing runs (CI-04; Miri ran by hand on 2026-11-27), a hostile-file set (CORPUS-03); the speed bar (VID-07,
step 4); CI on GitHub (CI-08, step 9).

How `sme` proves that a served command gives what jellyfin-ffmpeg gives. Sources: E-03, E-08, E-09, E-12, E-16, E-27;
testing.md; `tools/reference/README.md`; `corpus/golden/README.md`;
`scripts/check-all.sh`, `scripts/ci/compare-sme.sh`, `scripts/corpus/`.

## The claim and its proof

The claim of E-12 is a drop-in switch: replacing jellyfin-ffmpeg with `sme` changes nothing for a media server. So
the unit of proof is one served command shape, and the proof is equality with the **reference build**.

```mermaid
flowchart LR
    media["Generated or fetched test media"] --> ref["Reference build<br/>jellyfin-ffmpeg 8.1.3-2"]
    media --> sme["sme"]
    ref --> gold["Golden output<br/>(small text and hashes, committed)"]
    sme --> cmp{"Equal within the stated tolerance?"}
    gold --> cmp
    ref --> cmp
    cmp -- "yes" --> served["May be served; the entry goes into SERVED.md<br/>with the counts"]
    cmp -- "no" --> fall["Stays on the fallback"]
```

## The reference build — in force

- **jellyfin-ffmpeg 8.1.3-2** since 2026-11-11 (8.1.3-1 before), the portable Linux x64 GPL archive, pinned by
  SHA-256 in `tools/reference/README.md`. Used for tests only; never shipped or linked.
- The move from 8.1.3-1 changed no output we compare: 2248 regenerated goldens and the AAC, AC-3, DTS and libx264
  lines were byte-identical between the two builds.
- The source pins (`upstream/README.md`) moved with it. Every port cites pristine FFmpeg n8.1.3, so no ported file
  changed.
- **The rule (E-27):** the reference build is the jellyfin-ffmpeg release Stratos's Docker image ships. When Stratos
  moves, SME regenerates the goldens with both builds, reports every difference, and moves the pin in one commit.
  The weekly upstream check (MENG-02) says when a new release exists.
- Older SERVED entries name 8.1.3-1 because that build measured them; E-06 names it too and carries a note.

## What "equal" means — in force

| Output | Compared how | Tolerance |
|---|---|---|
| Probe JSON | byte for byte with the reference's ffprobe | none |
| Remux: playlist, init segment, segments | packets (timestamps, sizes, flags, hashes), and bytes where the muxer allows | none; the init segment's encoder tag and the progressive file's `udta` are the stated exceptions |
| Subtitle files | byte for byte | none |
| Ported audio codecs | bytes against the reference run with `-cpuflags 0` (E-09) | none; the gap to the SIMD run is measured and stated (decoded SNR) |
| Video through libx264 | bytes, where the reference repeats itself | where it does not (frame threads with VBV): packets equal, PSNR ≥ 38 dB, SSIM ≥ 0.98 (VID-02b) |
| GPU paths (planned) | PSNR and SSIM against jellyfin-ffmpeg | a threshold stated per test (GPU-02) |

Each test states its tolerance (testing.md). **Where the reference does not repeat itself (E-27),** the libx264
threshold is the rule for every such case, threaded encoders and later GPU paths with their own numbers: packets
equal, PSNR and SSIM at or above the stated values, and `sme`'s difference inside the reference's own run-to-run
spread, which is measured beside it every time.

**Speed is part of the proof for a transcode (E-16):** its measured speed against the reference is stated in
SERVED.md, and a path below the speed bar falls back.

## The layers of tests — in force

1. **Unit tests** next to the code, and integration tests per crate.
2. **Golden outputs** (`corpus/golden/`, about 2,240 small files): the reference's probe JSON, playlists, packet
   lists and hashes for generated media, committed so comparison tests have a fixed expectation.
3. **Comparison tests:** `scripts/ci/compare-sme.sh` runs `sme` against the reference build inside the gate.
4. **Own variants before a merge:** the reviewer generates new inputs the worker did not see and compares byte for
   byte. This rule came from probe wirings that passed their goldens and still served wrong answers on variants
   (2026-10-26). Counts go into SERVED.md.
5. **Property tests** (`proptest`): random bytes never panic or hang a parser.
6. **Fuzz targets** (`fuzz/`, 175 targets, own workspace, nightly): every parser and decoder. On stable the gate only
   checks that they compile.
7. **Connector tests** in C# and the C ABI tested twice, from Rust and from C# ([C ABI](c-abi-connector.md)).
8. **Stratos's test server:** every build is mailed to Stratos and installed there; its `SME_REPORT` counts and
   comparisons come back by mail ([release](release-packaging.md)).

## The gate — in force

`scripts/check-all.sh` is the one local gate, run before every push to `main`: cargo build, test, clippy with
`-D warnings` and fmt; a compile check of the fuzz targets; `cargo deny`; `dotnet build` and test; the AOT smoke test;
the header, ABI, licence and progress checks; the script tests; the comparison with the reference build; the citation
check of the research files. Each push records the result as
"38/38". A worker's branch passes the same gate before its report.

Media rules (testing.md): fixtures of at most 64 KiB are generated by script and may be committed with a note;
larger media is generated or fetched by manifest into a git-ignored folder; media we do not own is never committed.

## Planned

| Part | Card | Note |
|---|---|---|
| FATE demuxer cases (framecrc of `-c copy`, Matroska) | FATE-02, 2026-11-19: 7 cases, 1 pass, 6 unsupported (compressed tracks) | `fate_framecrc` example over `MatroskaPacketSource`; the mov cases are not framecrc of `-c copy` (see `PENDING`) |
| Fuzzing runs on a schedule; Miri on `sme-ffi`; sanitizers | CI-04 (step 1), script written 2026-11-19 | `scripts/ci/fuzz-run.py`: every target for a fixed time, one at a time, a summary and minimised crash inputs; refuses to start on a loaded machine; a weekly local night run (E-27), how in `fuzz/README.md`. **No regular run is recorded yet**; Miri is a documented manual command; first run 2026-11-27: 44 `sme-ffi` tests, no undefined behaviour (`fuzz/README.md`) |
| Hostile-file set | CORPUS-03 (step 1) | The generator exists (CORPUS-03a, 18 files) |
| Speed baseline against the reference | VID-07 (step 4); CORPUS-04b (later) | VID-07 measures the transcode lines against the speed bar (E-16). No accepted general baseline |
| CI on GitHub | CI-08 (step 9) | The workflow is written and has never run. It stays manual until the repository is public; one run then proves it (E-27) |
| A replay of recorded server sessions | Not planned | Stratos's real traffic fills this role today |

## Honesty rules — in force

No skipped or weakened assertion to get green, no `#[ignore]` without a reason, no suppression. A number in a report
comes from a command that was run. What is not proven falls back; it is never served "probably right".
