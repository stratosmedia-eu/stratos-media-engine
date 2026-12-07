<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# AC-3 sync header fixtures
Synthetic lavfi sine audio, generated here on 2026-10-23; no external media.
Reference: ffmpeg version 8.1.3-Jellyfin Copyright (c) 2000-2026 the FFmpeg developers

Commands run from the repository root (each JSON is compacted without changing its values):
```sh
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg -y -v error -f lavfi -i sine=frequency=440:sample_rate=48000 -t 0.2 -ac 1 -c:a ac3 -b:a 96k crates/sme-media/tests/fixtures/ac3/ac3_mono.ac3
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe -v error -show_streams -of json crates/sme-media/tests/fixtures/ac3/ac3_mono.ac3 > crates/sme-media/tests/fixtures/ac3/ac3_mono.ac3.probe.json
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg -y -v error -f lavfi -i sine=frequency=440:sample_rate=48000 -t 0.2 -ac 6 -c:a ac3 -b:a 384k crates/sme-media/tests/fixtures/ac3/ac3_51.ac3
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe -v error -show_streams -of json crates/sme-media/tests/fixtures/ac3/ac3_51.ac3 > crates/sme-media/tests/fixtures/ac3/ac3_51.ac3.probe.json
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg -y -v error -f lavfi -i sine=frequency=440:sample_rate=48000 -t 0.2 -ac 1 -c:a eac3 -b:a 96k crates/sme-media/tests/fixtures/ac3/eac3_mono.eac3
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe -v error -show_streams -of json crates/sme-media/tests/fixtures/ac3/eac3_mono.eac3 > crates/sme-media/tests/fixtures/ac3/eac3_mono.eac3.probe.json
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg -y -v error -f lavfi -i sine=frequency=440:sample_rate=48000 -t 0.2 -ac 6 -c:a eac3 -b:a 384k crates/sme-media/tests/fixtures/ac3/eac3_51.eac3
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe -v error -show_streams -of json crates/sme-media/tests/fixtures/ac3/eac3_51.eac3 > crates/sme-media/tests/fixtures/ac3/eac3_51.eac3.probe.json
```

Comparison is exact for the first header’s rate, channels, channel layout and bit rate.
The parser reads the seven-byte sync header only; frame payloads, CRC and BSI metadata are outside this card.
A trial with `-t 0.064` was too short for automatic probing of 5.1 E-AC-3; the committed files use `-t 0.2` and probe normally.

The committed captures use JSONC so they can carry the repository's mandatory licence comments.
After the commands above, convert their compact JSON payloads with:
```python
from pathlib import Path
import json
for p in Path("crates/sme-media/tests/fixtures/ac3").glob("*.probe.json"):
    header = "// SPDX-License-Identifier: LGPL-2.1-or-later\n// Copyright (c) Stratos Contributors. See LICENSE in the project root.\n"
    p.with_suffix(".jsonc").write_text(header + json.dumps(json.loads(p.read_text()), separators=(",", ":")) + "\n")
    p.unlink()
```

## Decode fixtures and goldens

Made by `make-ac3-decode-fixtures.sh` with the CPU-only reference build, jellyfin-ffmpeg 8.1.3-1 (`ffmpeg version 8.1.3-Jellyfin`).
Run from the repository root with `FFMPEG=` and `FFPROBE=` pointing at the reference binaries (the worktree has no binaries; the main checkout has them under `tools/reference/jellyfin-ffmpeg-8.1.3-1/`).

New in this folder (each ≤ 64 KiB; the largest is `ac3_51_640k.ac3`, 17920 bytes):

| File | Encoder options | Golden files |
|---|---|---|
| `ac3_st_192k.ac3` | `-ac 2 -c:a ac3 -b:a 192k` | `.probe.jsonc`, `.float.framemd5`, `.fixed.framemd5` |
| `ac3_51_640k.ac3` | `-ac 6 -c:a ac3 -b:a 640k` (second 5.1 bitrate; the other is `ac3_51.ac3`, 384k) | same |
| `ac3_st_dialnorm.ac3` | `-ac 2 -c:a ac3 -b:a 192k -dialnorm -27` | same |
| `ac3_st_dsur.ac3` | `-ac 2 -c:a ac3 -b:a 192k -dsur_mode on` | same |

`ac3_mono.ac3` and `ac3_51.ac3` (above) also get the two decode goldens, `.float.framemd5` and `.fixed.framemd5`; their probe golden was already there.

Goldens:
- `*.probe.jsonc`: `ffprobe -v error -show_streams -of json`, compacted, with the licence header.
- `*.float.framemd5`: `ffmpeg -v error -c:a ac3 -i <file> -f framemd5` (the float decoder, `ff_ac3_decoder`).
- `*.fixed.framemd5`: the same with `-c:a ac3_fixed` (the fixed-point decoder, `ff_ac3_fixed_decoder`).

The framemd5 lines are per frame of decoded 16-bit PCM (`pcm_s16le` in the header), hashed with MD5. Each golden has
7 frames (0.2 s at 48 kHz is 9600 samples, 1536 per AC-3 frame, the last one padded). In all six fixtures every frame's
MD5 differs between the float and the fixed-point golden (checked with `diff`), so the two goldens are not
interchangeable; a comparison test must use one decoder per golden and state its tolerance.

## E-AC-3 decode fixtures and goldens

Made by `make-eac3-decode-fixtures.sh` (reference jellyfin-ffmpeg 8.1.3-1). The existing E-AC-3 files stay here
(`eac3_mono.eac3`, `eac3_51.eac3`), so the new stereo file is here too, not in a separate `eac3/` folder.

| File | Encoder options | Golden files |
|---|---|---|
| `eac3_st_192k.eac3` (new) | `-ac 2 -c:a eac3 -b:a 192k` | `.probe.jsonc`, `.float.framemd5` |
| `eac3_mono.eac3` (existing) | | `.float.framemd5` added |
| `eac3_51.eac3` (existing) | | `.float.framemd5` added |

Largest layout: the reference eac3 encoder takes at most 5.1 (6 channels). `-ac 8` (7.1) fails with "Specified channel layout '7.1' is not supported by the eac3 encoder", and `-ac 7` (6.1) exits with status 234, so no larger E-AC-3 fixture is made.

There is no fixed-point E-AC-3 decoder: `ff_eac3_decoder` is registered in `ac3dec_float.c`, and the fixed file registers only `ff_ac3_fixed_decoder`. So E-AC-3 has `.float.framemd5` goldens only, made with `-c:a eac3`.

## Decoder fixtures and goldens (AC3-02)

Made by a script (reference jellyfin-ffmpeg 8.1.3-1, CPU only). The earlier sine fixtures are
nearly silent in most bins, so these are 3 frames (0.096 s) of pink noise per channel, each channel with its own seed,
encoded by the reference `ac3` encoder: `ac3_noise_mono` (64k), `_st_cpl` (stereo, coupling from band 4, 96k),
`_st_44k`, `_st_32k` (the other sample rates), `_30`, `_21`, `_40` (3/1), `_quad` (2/2), `_50` (3/2), `_51_cpl`
(coupling, 448k), `_51_lowbr` (128k, many zero-bit mantissas, so dither). Each has `.fixed.framemd5` (`-c:a ac3_fixed`),
`.float.framemd5` (`-c:a ac3`) and `.float.s16`, the float decoder's raw 16-bit PCM (at most 55,296 bytes), because the
reference's float transforms are x86 SIMD and round in the last bits differently from plain loops: the test compares
those samples with a stated tolerance (`tests/ac3_decode.rs`, `SAMPLE_TOLERANCE`) and checks that the `.s16` file hashes to the
golden. Also, for every file with more than two channels (the older `ac3_51*.ac3` too), `.{fixed,float}.dmx-{stereo,mono}.framemd5`
(`-downmix stereo|mono`; the float ones with `.s16` for the noise files), `ac3_st_dialnorm.ac3.float.target-20.*`
(`-target_level -20`) and `ac3_noise_51_lowbr.ac3.{fixed,float}.noisegen.*` (`-cons_noisegen 1`).

Not exercised by any reference stream (the reference encoder never writes them): block switching, dual mono, mode 2/1,
dynamic range and heavy compression words, delta bit allocation.

## Target-level goldens for the 5.1 fixtures

Made by `make-ac3-downmix-goldens.sh` (reference jellyfin-ffmpeg 8.1.3-1): `ac3_51.ac3.float.target-20.framemd5` and
`ac3_51_640k.ac3.float.target-20.framemd5`, `-c:a ac3 -target_level -20` (float only). Downmix and
`drc_scale` 0/1 goldens were also made and dropped at merge: the downmix ones equal AC3-02's `.dmx-stereo` goldens, and
`drc0`/`drc1` equal the default goldens because these fixtures carry no dynamic range word. A DRC test needs a fixture
encoded with compression data (open).

## Layouts without a fixture (2.1, 3.0, 4.0, quad, 5.0)

Made by `make-ac3-layout-fixtures.sh` (reference jellyfin-ffmpeg 8.1.3-1), 0.2 s, 48 kHz, 384 kbit/s, each
with `-channel_layout <name>` on the encoder input. Each file is 10752 bytes (`stat -c %s`).

| File | Layout | Probe golden (channels, layout) | Goldens |
|---|---|---|---|
| `ac3_21.ac3` | `2.1` | 3, `2.1` | `.probe.jsonc`, `.float.framemd5`, `.fixed.framemd5` |
| `ac3_30.ac3` | `3.0` | 3, `3.0` | same |
| `ac3_40.ac3` | `4.0` (front and back centre) | 4, `4.0` | same |
| `ac3_quad.ac3` | `quad` (side surround) | 4, `quad(side)` | same |
| `ac3_50.ac3` | `5.0` (no LFE) | 5, `5.0(side)` | same |

The probe reports the layout names as printed in the table (ffprobe output, 2026-10-30). `ac3_50` has 5 channels and
no LFE. The speaker positions of each name were not checked against FFmpeg's layout table.
## E-AC-3 decoder fixtures and goldens (AC3-03)

`eac3_noise_*.eac3` (13 files, 3 frames of pink noise per channel) are made by a script with the
reference `eac3` encoder (mono, stereo, 3.0, 2.1, quad, 5.0, 5.1; 32/44.1/48 kHz; coupling with `-channel_coupling 1`;
`-dialnorm`). Goldens per file (reference jellyfin-ffmpeg 8.1.3-1, `-c:a eac3`, the float decoder; there is no fixed-point
E-AC-3 decoder): `.float.framemd5`, `.float.s16` (the raw 16-bit PCM, whose frame hashes are the `framemd5` golden), and for
the multichannel files `.float.dmx-stereo.*` and `.float.dmx-mono.*` (`-downmix`). `crates/sme-media/tests/eac3_decode.rs` compares our
float decoder's samples with the `.s16` files, at most 3 ulp of the frame's loudest sample beyond the half step of
rounding (measured: 1 ulp at most on these files; 3 on a near-full-scale 5.1 stream of a review).

The reference encoder writes neither adaptive hybrid transform nor spectral extension (`eac3enc.c`: "aht enabled = no",
"spx enabled = no"), no block switching, delta bit allocation or fast gain codes, and no dependent frames. So
`crates/sme-media/examples/eac3_synth.rs` writes small **synthetic** streams (valid syntax, random mantissas; the bit
allocation comes from the crate's own routines, FFmpeg-checked in AC3-01/02) and a script has the
reference decode them (the script fails if the reference prints any message): `eac3_synth_*.eac3` with the same golden
files. They cover: AHT with all four GAQ modes, mono to 5.1 with LFE (`aht_*`), spectral extension with default and sent band
structures, attenuation codes, copy start and end ranges and a late start (`spx_*`), SPX together with AHT (`spx_aht_st`),
block switching with different transforms per channel, delta bit allocation, fast gain codes and dither flags
(`blksw_*`), SNR offset strategies 0, 1 and 2, bit allocation parameters in the blocks or the defaults, exponent strategies
per block or from the frame-level table, and **dependent frames** (`dep_71`: a 5.1 independent frame plus a stereo dependent
frame with the back left/right channel map, 7.1 out; `dep_61`: plus a mono frame mapped to the back centre, 6.1 out).
Not covered by any stream: enhanced coupling (FFmpeg refuses it too), coupling together with spectral extension or AHT of
the coupling channel, `numblkscod` below six blocks, reduced sample rates (FFmpeg refuses), transient pre-noise data
(parsed and ignored), dual mono, DRC and heavy compression words, other custom channel maps than the two above.

## AC-3 encoder fixtures (AC3-04)

`enc_cases.tsv` lists 83 cases (name, FFmpeg layout name, sample rate, bit rate, signal, frames, the reference's encoder
options). A script (inputs:  pink noise, correlated noise,
near-full-scale noise, silence, impulses, tones) writes for each case:

- `enc_<name>.s16`: the input, raw interleaved 16-bit PCM (at most 55 KB); the reference reads it as `s32` (exactly `x << 16`)
  and as float (exactly `x / 32768`), and the test makes the same conversions;
- `enc_<name>.fixed.ac3`: the reference's `-c:a ac3_fixed` stream on that input;
- `enc_<name>.float.ac3`: the reference's `-c:a ac3` stream.

`crates/sme-media/tests/ac3_encode.rs` encodes every input with `sme_media::ac3::encoder` and compares: the fixed-point
encoder must write exactly the reference's bytes (it does, 83 of 83, partial last frames included); the float encoder's stream is identical on 81 cases; on the other two (`rv_chirp_51_640`, `rv_st_norematrix`) a few mantissas round the
other way (the reference's transform is SIMD, ours plain loops) and the decoded audio agrees to above 128 dB, which the test requires to 100 dB.
The `rv_*` cases are the review cases (0.1 s from FFmpeg sources, so the last frame is partial); `*_partial_*` and
`st_tiny_192k` are partial-frame cases of the encoder's own.
The cases cover mono to 5.1 (and the LFE layouts 2.1, 3.1, 4.1), 48/44.1/32 kHz (44.1 kHz alternates frame sizes), 32 to
640 kb/s, the default bit rates, stereo rematrixing on and off, coupling automatic/off/on with start bands, `-cutoff`,
`-dialnorm`, `-dsur_mode`, `-mixing_level`/`-room_type`, `-copyright`/`-original`, `-center_mixlev`/`-surround_mixlev`,
`-dmix_mode` with the Lt/Rt and Lo/Ro levels (bit stream id 6), `-dsurex_mode`, `-dheadphone_mode`, `-ad_conv_type`, and
`-audio_service_type`. Not covered by the reference comparison: `per_frame_metadata` (it needs option changes between frames,
tested for effect only), E-AC-3 (AC3-05).

## E-AC-3 encoder fixtures (AC3-05)

`eenc_cases.tsv` lists 93 cases (name, layout, sample rate, bit rate, the AC-3 encoder case whose `enc_<input>.s16` is the input,
reference options); a script writes `eenc_<name>.eac3`, the reference's `-c:a eac3` stream. They are the
cases of `enc_cases.tsv` (so the review's partial-frame and near-full-scale cases among them) without the two AC-3-only options,
plus bit rates that give 3, 2 and 1 blocks per frame (1.5, 1.6, 2.5 and 5 Mb/s), odd bit rates (the E-AC-3 bit rate is not rounded) and
`ad_conv_type`/`dsurex_mode` with a mixing level. The two cases the reference refuses (`ad_conv_type` without `mixing_level`) have no
`.eac3` file and the test requires our encoder to refuse them too. `crates/sme-media/tests/eac3_encode.rs` encodes each input with
`Codec::Eac3` and compares: 86 of 91 streams are byte-identical; the other five differ in 3 to 99 mantissa bytes (float rounding) and decode
to the reference's audio at 111.3 dB or better, which the test requires to 100 dB. FFmpeg's E-AC-3 encoder is float only.

## Raw files for the stream-analysis probe (TS-01)

`ts01_ac3_mono32k_3s.ac3` and `ts01_eac3_mono32k_3s.eac3` (63 frames each, more than the 50 the analysis reads) were made
with the reference build (jellyfin-ffmpeg 8.1.3-2): `ffmpeg -f lavfi -i "anoisesrc=r=32000:d=3:a=0.3:seed=7" -ac 1 -c:a
<ac3|eac3> -b:a 32k -f <ac3|eac3> <name>`; `ts01_ac3_mono32k_cut.ac3` is the first one without its last 50 bytes (a cut
last frame). Their goldens are in `corpus/golden/fixtures-ffprobe/`.
