<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# AC-3 and E-AC-3 fuzz seeds

Seeds for the `ac3_header` target (`fuzz/README.md`). Made by a spike script with the CPU-only
reference build (jellyfin-ffmpeg 8.1.3-1); no network, no hardware.

Six bases, each a 2048-byte prefix of a 0.2 s synthetic sine encode (`-f lavfi -i sine=frequency=440:sample_rate=48000`):

| Base | Encoder options |
|---|---|
| `ac3_mono` | `-ac 1 -c:a ac3 -b:a 96k` |
| `ac3_st` | `-ac 2 -c:a ac3 -b:a 192k` |
| `ac3_51` | `-ac 6 -c:a ac3 -b:a 384k` |
| `eac3_mono` | `-ac 1 -c:a eac3 -b:a 96k` |
| `eac3_st` | `-ac 2 -c:a eac3 -b:a 192k` |
| `eac3_51` | `-ac 6 -c:a eac3 -b:a 384k` |

Each base probes as valid before the prefix is taken (`ffprobe` on the full 0.2 s file). The 2048-byte prefix holds one whole
frame of each layout (5.1 at 384k is about 1.5 KB per frame) and the start of the next.

Seven variants per base (42 files, 55356 bytes in total; limit 65536):

- `*_full.*`: the prefix as is.
- `*_trunc3.*`, `*_trunc7.*`, `*_trunc1024.*`: cut inside the syncinfo (3 bytes), at its end (7 bytes) and at 1024 bytes.
- `*_flip0.*`, `*_flip4.*`, `*_flip5.*`: one byte XOR 0x80 at offset 0 (sync word), 4 (`fscod`/`frmsizecod`) and 5 (first
  BSI byte).

The parser must return a malformed-file result for the truncated and flipped files, never panic or hang (security.md).
These are seeds, not regression fixtures: a crash found by the fuzzer is minimised and committed under
`crates/sme-media/tests/fixtures/hostile/` as the fuzz README says.
