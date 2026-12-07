<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Tiny container fixtures

Small committed media files for the Rust core's tests (`crates/sme-media`). Each is made by the reference build
(`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`, 8.1.3-Jellyfin) from lavfi sources: a 0.2 s `testsrc2` video at 64x36
and 10 fps, and a 0.2 s 440 Hz `sine` audio at 8 kHz mono. `-fflags +bitexact -flags:v +bitexact -flags:a +bitexact` keeps
the output reproducible on the same build. Every file is under 64 KiB (testing.md).

Common input (both streams): `-f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2`

| File | Size (bytes) | Command (after the common input) |
|---|---|---|
| `h264_aac.mp4` | 3929 | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -movflags +faststart` |
| `h264_aac_chromaloc6.mp4` | 3930 | `h264_aac.mp4` with its SPS given chroma location 6 (no name in FFmpeg): `python3 -I scripts/corpus/make_chroma_loc_fixture.py crates/sme-media/tests/fixtures` |
| `h264_aac_fmp4.mp4` | 4065 | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -movflags frag_keyframe+empty_moov+default_base_moof` |
| `h264_aac.mkv` | 3305 | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k` |
| `vp9_opus.webm` | 2312 | `-c:v libvpx-vp9 -b:v 50k -deadline realtime -cpu-used 8 -pix_fmt yuv420p -c:a libopus -ac 1 -b:a 16k` (the output container is WebM, chosen by the extension) |
| `h264_aac.ts` | 3948 | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -f mpegts` |
| `avc_annexb_first_keyframe.h264` | 1364 | First video keyframe copied from `h264_aac.ts`: `ffmpeg -i h264_aac.ts -map 0:v:0 -c:v copy -frames:v 1 -f h264 avc_annexb_first_keyframe.h264` |
| `mp4_bframes.mp4` | 3955 | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -bf 2 -x264-params bframes=2:b-pyramid=none -c:a aac -ac 1 -b:a 32k -movflags +faststart` (B-frames: one `ctts` entry, delay 1024) |
| `mp4_editlist.mp4` | 3967 | No lavfi input: from `mp4_bframes.mp4`, `-ss 0.1 -i mp4_bframes.mp4 -c copy -avoid_negative_ts make_zero` (two `elst` entries) |
| `mov_qt.mov` | 4006 | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -bf 2 -x264-params bframes=2:b-pyramid=none -c:a aac -ac 1 -b:a 32k -f mov` (`ftyp` brand `qt  `) |
| `mkv_multi.mkv` | 4984 | K05, see the section below: two audio tracks (`eng`, `fra`), an SRT subtitle track with the forced flag, two chapters, one text attachment |
| `ts_h264_ac3.ts` | 4700 | K06: `-c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a ac3 -b:a 64k -ac 1 -f mpegts` (AC-3 is written at 32000 Hz) |
| `ts_hevc_aac.ts` | 5828 | K06: `-c:v libx265 -preset ultrafast -x265-params log-level=error:pools=1 -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -f mpegts` |
| `audio_flac.flac` | 9045 | F4: audio only, `-f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2` (no video input) `-ac 1 -c:a flac` |
| `audio_mp3.mp3` | 981 | F4: audio only, the same sine input, `-ac 1 -c:a libmp3lame -b:a 16k` (`ffprobe` scores the format at 25: a low-score detection, expected for a tiny file) |
| `id3v2_3.mp3` | 1048 | `-f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -ac 1 -c:a libmp3lame -b:a 16k -metadata title='Luna title' -metadata artist='Luna artist' -metadata album='Luna album' -id3v2_version 3` |
| `id3v2_4.mp3` | 1048 | Same as `id3v2_3.mp3`, with `-id3v2_version 4` |
| `av1_aac.mp4` | 3219 | F4: `-c:v libsvtav1 -preset 12 -crf 50 -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -movflags +faststart` (the common input, 64x36) |
| `h264_ac3_seek.mp4` | 41236 | Its own input: `-f lavfi -i testsrc2=size=96x64:rate=30000/1001 -f lavfi -i sine=frequency=440:sample_rate=48000 -t 3 -c:v libx264 -preset veryfast -g 60 -b:v 40k -c:a ac3 -ac 1 -b:a 64k` (key frames at 0 and 2.002 s; the AC-3 edit list of 256 samples starts inside the first frame, so `-ss 2.5` shows the audio's own seek offset) |

The F4 files' reference probe output is `corpus/golden/fixtures-ffprobe/<name>.json` (the reference `ffprobe -v warning -threads 0 -print_format json -show_streams -show_chapters -show_format -i <name>`, run in this folder; JSON is not checked for headers under `corpus/golden/`). The FLAC and MP3 files were made a second time in a scratch folder and matched the committed bytes (`sha256sum`); `av1_aac.mp4` was not re-made.

Full command shape: `ffmpeg -nostdin -y -v error -fflags +bitexact -flags:v +bitexact -flags:a +bitexact <common input> <command> <file>`.

## Probe subsets

The probe subsets are in `corpus/golden/fixtures-probe/` (not next to the media): a JSON file cannot carry the licence
header that check-headers requires under this folder, and `corpus/golden/` is exempt from it. The file for each media file is
`corpus/golden/fixtures-probe/<file>.probe.json` (for example `h264_aac.mp4.probe.json`). Each holds the fields of the internal probe model (format name,
duration and bit rate; per stream: index, codec type and name, profile, width, height, pix_fmt, sample rate, channels,
channel layout, time base, duration, language tag, disposition default and forced), made with the reference `ffprobe` in the
same format as the other subsets. Note: the Opus stream reports 48000 Hz (Opus always runs at 48 kHz); the 8 kHz input is
resampled by the encoder.

## Layout dumps

Next to each fixture: `<file>.boxes.txt` for the MP4 files (`scripts/corpus/boxdump.py`, the `path offset size header` lines)
and `<file>.ebml.txt` for the Matroska and WebM files (`scripts/corpus/ebmldump.py`, with the names file). The MPEG-TS
fixture has no dump (it is neither ISO-BMFF nor EBML). No dump reports a malformed element or box.

## K04: MP4 and MOV edge cases (DAY K04)

Made with the same reference build and the same common input and bitexact flags. The probe subsets are in
`corpus/golden/fixtures-probe/` (`mp4_bframes.mp4.probe.json`, `mp4_editlist.mp4.probe.json`, `mov_qt.mov.probe.json`),
made with the reference `ffprobe` by a field mapping that reproduces the existing `h264_aac.mp4.probe.json` byte for byte.
The box dumps of these files are K07's job.

Not produced, and why:
- **Negative composition offsets (`ctts` version 1):** none. The B-frame file has a version 0 `ctts` with one entry.
  Three `-movflags` variants (`negative_cts_offsets`, with `-ss` cuts and `make_non_negative`) gave no `ctts` box and no
  negative value. Not forced.
- **`co64`:** not made. The muxer writes `stco` for these small offsets; a 64-bit chunk offset needs an offset above
  4 GiB, which a 64 KiB file cannot reach. Not forced.

## K05: Matroska with chapters, attachment, two audio languages, forced subtitles (DAY K05)

`mkv_multi.mkv` (4984 bytes), made by the reference build (`ffmpeg version 8.1.3-Jellyfin`) in a folder that holds
these three small inputs, written by hand:

- `note.txt`: one line, `Stratos Media Engine test attachment`
- `sub.srt`: cue 1 `00:00:00,000 --> 00:00:00,100` text `Hello`; cue 2 `00:00:00,100 --> 00:00:00,200` text `World`
- `chapters.ffmeta`: `;FFMETADATA1`, then two `[CHAPTER]` blocks with `TIMEBASE=1/1000`: `START=0 END=100 title=Intro`
  and `START=100 END=200 title=Scene`

```bash
ffmpeg -nostdin -y -v error -fflags +bitexact -flags:v +bitexact -flags:a +bitexact \
  -f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 \
  -f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 \
  -f lavfi -i sine=frequency=660:sample_rate=8000:duration=0.2 \
  -i sub.srt -i chapters.ffmeta \
  -map 0:v -map 1:a -map 2:a -map 3:s -map_metadata 4 -map_chapters 4 \
  -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k \
  -metadata:s:a:0 language=eng -metadata:s:a:1 language=fra \
  -c:s srt -disposition:s:0 forced \
  -attach note.txt -metadata:s:t mimetype=text/plain mkv_multi.mkv
```

Checked with the reference `ffprobe`: stream 1 `aac` language `eng`, stream 2 `aac` language `fra`, stream 3 `subrip`
with `disposition.forced = 1`, stream 4 attachment `note.txt` with mimetype `text/plain`, chapters `Intro` (0 to 0.1 s)
and `Scene` (0.1 to 0.2 s). Probe subset: `corpus/golden/fixtures-probe/mkv_multi.mkv.probe.json`. Layout dump:
`mkv_multi.mkv` via `scripts/corpus/ebmldump.py` (no malformed element).

Not produced: **SimpleBlock lacing.** The `flags` byte of all 8 SimpleBlocks has lacing bits 0 (checked by reading the
bytes at the dumped offsets). This reference build does not lace AAC or the subtitle track; lacing is not forced.

## K06: MPEG-TS with AC-3 and with HEVC (DAY K06)

Same common input and bitexact flags as above. The two files have probe subsets in `corpus/golden/fixtures-probe/`
(`ts_h264_ac3.ts.probe.json`, `ts_hevc_aac.ts.probe.json`), made with the reference `ffprobe` by the same field mapping as
the other subsets. Checked with `ffprobe`: `ts_h264_ac3.ts` has `h264` and `ac3` (mono, 32000 Hz, the encoder's rate for
this request); `ts_hevc_aac.ts` has `hevc` and `aac` (mono, 8000 Hz).

Not produced: **a DVB subtitle stream.** The reference build's `dvbsub` encoder accepts only bitmap subtitles as input
("Subtitle encoding currently only possible from text to text or bitmap to bitmap"), and no bitmap subtitle source is
available here. Not forced; the file is not in the set.

## K07: layout dumps and keyframes of the K04–K06 fixtures (DAY K07)

Dumps next to each new fixture, made like the existing ones (the first `# name` line of the tool's output removed):
`mp4_bframes.mp4.boxes.txt`, `mp4_editlist.mp4.boxes.txt`, `mov_qt.mov.boxes.txt` (`scripts/corpus/boxdump.py`) and
`mkv_multi.mkv.ebml.txt` (`scripts/corpus/ebmldump.py`). None reports a malformed box or element. The two MPEG-TS
fixtures have no dump (neither ISO-BMFF nor EBML). Keyframe lists of all six new files are in
`corpus/golden/fixtures-keyframes/` (see its README, K07 section).

## Tag and chapter fixtures
`tags.mp4`, `tags.mkv`: the reference ffmpeg (`-bitexact`) with `-metadata` tags, stream titles and a creation time, from
`h264_aac.*`. `tags_udta.mp4`, `tags_late.mkv`: built from those by `scripts/corpus/make_tag_fixtures.py` (legacy `udta`
boxes with languages, number items; a Matroska `Tags` element behind the clusters that the `SeekHead` names, with
languages, nesting, targets). `chapters.mkv`, `chapters.mp4`: `h264_aac.*` with three chapters from an ffmetadata file
(`-map_chapters 1`); the MP4 one has a chapter track and a `chpl` box. `chapters_chpl.mp4`: that file with the track
reference `chap` renamed to `xxxx` (same size), so that only the `chpl` box gives chapters. Goldens:
`corpus/golden/fixtures-ffprobe/<name>.json` (reference `ffprobe -show_streams -show_format -show_chapters`, run in this folder).


## Matroska stream duration and start
Made with the reference ffmpeg by `scripts/ci/sweep-mkv-duration.py` (its `video_only_n4.mkv` and `video_later_n4.mkv`):
`h264_only_n4.mkv` (1,995 bytes): `ffmpeg -f lavfi -i testsrc2=s=64x36:r=25 -frames:v 4 -c:v libx264 -bf 0`, four pictures
and no other stream, so ffprobe gives the video stream the file's duration and no start time. `h264_later_n4.mkv` (8,442
bytes): `ffmpeg -f lavfi -i sine=r=48000:d=1 -itsoffset 0.5 -f lavfi -i testsrc2=s=64x36:r=25 -frames:v 4 -map 1:v -map
0:a -c:v libx264 -bf 0 -c:a aac`: the video starts 0.5 s after the audio, and ffprobe prints the file's start for it.
Goldens: `corpus/golden/fixtures-ffprobe/<name>.json`.

## KLF4-2: MPEG-2 video and MJPEG (DAY KLF4-2)

Made with the reference build (`ffmpeg version 8.1.3-Jellyfin`) from the common input (the same `testsrc2` and `sine` sources,
`-fflags +bitexact -flags:v +bitexact -flags:a +bitexact`), with the audio of the other fixtures (`-c:a aac -ac 1 -b:a 32k`):

| File | Size (bytes) | Command (after the common input) |
|---|---|---|
| `mpeg2_aac.ts` | 4512 | `-c:v mpeg2video -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -f mpegts` (MPEG-2 video, profile Main) |
| `mpeg2_aac.mkv` | 3882 | `-c:v mpeg2video -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k` (MPEG-2 video in Matroska) |
| `mjpeg_aac.mp4` | 5530 | `-c:v mjpeg -pix_fmt yuvj420p -c:a aac -ac 1 -b:a 32k -movflags +faststart` (MJPEG in MP4) |
| `mjpeg_aac.mov` | 5541 | `-c:v mjpeg -pix_fmt yuvj420p -c:a aac -ac 1 -b:a 32k -f mov` (MJPEG in QuickTime `.mov`) |
| `mjpeg_aac.mkv` | 4898 | `-c:v mjpeg -pix_fmt yuvj420p -c:a aac -ac 1 -b:a 32k` (MJPEG in Matroska) |

Goldens: `corpus/golden/fixtures-probe/<file>.probe.json`, the reference `ffprobe -show_format -show_streams` mapped to the
subset layout (a field mapping of the ffprobe JSON, which reproduces `h264_aac.mkv.probe.json` byte for byte). The
Matroska files are not byte-identical between two runs (the Segment UID is random); their ffprobe output is.

## KLF4-3: DTS and Dolby TrueHD audio in Matroska (DAY KLF4-3)
Made with the reference build (`ffmpeg version 8.1.3-Jellyfin`) from the common video input (`testsrc2`, 64x36, 10 fps, 0.2 s) and the
bitexact flags. The DTS (`dca`) and TrueHD (`truehd`) encoders of this build are experimental, so `-strict -2` is needed.
| File | Size (bytes) | Command (after `-f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2`) |
| `h264_dts.mkv` | 4208 | `-f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a dca -strict -2 -ac 1 -b:a 64k` (DTS, 8000 Hz mono, as the other fixtures) |
| `h264_truehd.mkv` | 10406 | `-f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.2 -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a truehd -strict -2 -ac 1` (TrueHD, 48000 Hz mono) |
TrueHD takes only 44.1, 48, 88.2, 96, 176.4 and 192 kHz, so its sine is 48000 Hz, not the 8 kHz of the other fixtures. Both files decode
with the reference build (`ffmpeg -v error -i <file> -f null -` gives no output). Goldens: `corpus/golden/fixtures-probe/h264_dts.mkv.probe.json`
and `h264_truehd.mkv.probe.json`. The Matroska files differ between two runs (the Segment UID is random); their ffprobe output does not.
`h264_aac_gop.mp4` (40176 bytes): 9 s, 5 sync samples (every 2 s) with B-frames, for the `-ss` goldens. Made with
`ffmpeg -f lavfi -i testsrc=size=64x36:rate=10:duration=9 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=9 -c:v libx264 -preset veryfast -g 20 -keyint_min 20 -sc_threshold 0 -bf 2 -b:v 20k -pix_fmt yuv420p -c:a aac -b:a 16k -ac 1 -shortest -movflags +faststart -map_metadata -1 -fflags +bitexact -flags:v +bitexact -flags:a +bitexact h264_aac_gop.mp4`.

## MP3 audio in Matroska

Made with the reference build (`ffmpeg version 8.1.3-Jellyfin`) by stream-copying from `h264_mp3.mp4` with the bitexact flags:
`ffmpeg -nostdin -y -v error -fflags +bitexact -flags:v +bitexact -flags:a +bitexact -i h264_mp3.mp4 -c copy h264_mp3.mkv`.
| File | Size (bytes) | Command |
|---|---|---|
| `h264_mp3.mkv` | 7201 | `-i h264_mp3.mp4 -c copy` (MPEG-1 Layer 3 audio, 44100 Hz mono 32 kb/s, next to H.264 video) |
Decodes cleanly with the reference build (`ffmpeg -v error -i h264_mp3.mkv -f null -` gives no output).
Golden: `corpus/golden/fixtures-ffprobe/h264_mp3.mkv.json`.

## Vorbis audio in Matroska

Made with the reference build (`ffmpeg version 8.1.3-Jellyfin`) with the bitexact flags:
`ffmpeg -nostdin -y -v error -fflags +bitexact -flags:v +bitexact -flags:a +bitexact -f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a libvorbis -ac 1 h264_vorbis.mkv`.
| File | Size (bytes) | Command |
|---|---|---|
| `h264_vorbis.mkv` | 5081 | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a libvorbis -ac 1` (Vorbis audio, 8000 Hz mono, next to H.264 video) |
Decodes cleanly with the reference build (`ffmpeg -v error -i h264_vorbis.mkv -f null -` gives no output).
Golden: `corpus/golden/fixtures-ffprobe/h264_vorbis.mkv.json`.

## AV1 video in Matroska

Made with the reference build (`ffmpeg version 8.1.3-Jellyfin`) by stream-copying from `av1_aac.mp4` with the bitexact flags:
`ffmpeg -nostdin -y -v error -fflags +bitexact -flags:v +bitexact -flags:a +bitexact -i av1_aac.mp4 -c copy av1_aac.mkv`.
| File | Size (bytes) | Command |
|---|---|---|
| `av1_aac.mkv` | 2674 | `-i av1_aac.mp4 -c copy` (AV1 video, 64x36 10 fps, next to AAC audio) |
Decodes cleanly with the reference build (`ffmpeg -v error -i av1_aac.mkv -f null -` gives no output).
Golden: `corpus/golden/fixtures-ffprobe/av1_aac.mkv.json`.

## E04: H.264 probe stress fixtures (DAY E04)

Six MP4 files for `sme probe` against the reference build (`ffmpeg 8.1.3-Jellyfin`), each made from the lavfi sources of
the common input above with the bitexact flags, `-threads 1`. The goal is the fields `sme` derives without a decoder
(`coded_width`, `coded_height`, `has_b_frames`, field order, profile), on sizes and coding tools the earlier tiny
fixtures do not cover. Each file is under 8 KiB. Reference probe output: `corpus/golden/fixtures-ffprobe/<name>.json`
(the reference `ffprobe -v warning -threads 1 -print_format json -show_streams -show_chapters -show_format -i <name>`,
run in this folder).

| File | Size (bytes) | Input | Command (after the lavfi input) |
|------|--------------|-------|---------------------------------|
| `h264_320x180_aac.mp4` | 8084 | `testsrc2=size=320x180:rate=10:duration=0.2` + sine | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -movflags +faststart` (180 is not a multiple of 16) |
| `h264_176x144_aac.mp4` | 6821 | `testsrc2=size=176x144:rate=10:duration=0.2` + sine | the same command as `h264_320x180_aac.mp4` |
| `h264_interlaced_aac.mp4` | 8348 | `testsrc2=size=320x180:rate=10:duration=0.2` + sine | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -flags:v +ildct+ilme -x264-params tff=1 -c:a aac -ac 1 -b:a 32k -movflags +faststart` (ffprobe `field_order` `tt`) |
| `h264_bpyramid_aac.mp4` | 7102 | `testsrc2=size=64x36:rate=10:duration=1` + sine (1 s, so the pyramid has frames to use) | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -bf 3 -x264-params bframes=3:b-pyramid=normal -c:a aac -ac 1 -b:a 32k -movflags +faststart` |
| `h264_bf0_aac.mp4` | 3865 | `testsrc2=size=64x36:rate=10:duration=0.2` + sine | `-c:v libx264 -preset veryfast -pix_fmt yuv420p -bf 0 -x264-params bframes=0 -c:a aac -ac 1 -b:a 32k -movflags +faststart` (`has_b_frames` 0) |
| `h264_422_aac.mp4` | 4023 | `testsrc2=size=64x36:rate=10:duration=0.2` + sine | `-c:v libx264 -preset veryfast -profile:v high422 -pix_fmt yuv422p -c:a aac -ac 1 -b:a 32k -movflags +faststart` (profile `High 4:2:2`) |

Full command shape: `ffmpeg -nostdin -y -v error -threads 1 -fflags +bitexact -flags:v +bitexact -flags:a +bitexact -f lavfi -i <video input> -f lavfi -i sine=frequency=440:sample_rate=8000:duration=<same duration> <command> <file>`.

## E05: AAC probe stress fixtures (DAY E05)
Eight AAC-LC files in MP4, for the probe gate across channel counts and sample rates: each is the common input with the
H.264 video (`-c:v libx264 -preset veryfast -pix_fmt yuv420p -movflags +faststart`, 64x36) and an AAC-LC audio track made
by the reference build (`ffmpeg version 8.1.3-Jellyfin`, `-threads 1`) with `-c:a aac -profile:a aac_low -b:a <rate>`
and the sine input at the file's sample rate. All start from the same bitexact common input as the other MP4 files; every
file is under 8 KiB. The reference `ffprobe` output of each is `corpus/golden/fixtures-ffprobe/<name>.json`.
| File | Size (bytes) | Audio command (after the video input and the common flags) |
|---|---|---|
| `aac_lc_mono_8k.mp4` | 3929 | `-f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -ac 1 -ar 8000 -b:a 32k` |
| `aac_lc_stereo_16k.mp4` | 4480 | `-f lavfi -i sine=frequency=440:sample_rate=16000:duration=0.2 -ac 2 -ar 16000 -b:a 48k` |
| `aac_lc_stereo_24k.mp4` | 4122 | `-f lavfi -i sine=frequency=440:sample_rate=24000:duration=0.2 -ac 2 -ar 24000 -b:a 48k` |
| `aac_lc_stereo_44k.mp4` | 5595 | `-f lavfi -i sine=frequency=440:sample_rate=44100:duration=0.2 -ac 2 -ar 44100 -b:a 96k` |
| `aac_lc_stereo_48k.mp4` | 5393 | `-f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.2 -ac 2 -ar 48000 -b:a 96k` |
| `aac_lc_mono_48k.mp4` | 4740 | `-f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.2 -ac 1 -ar 48000 -b:a 64k` |
| `aac_lc_5_1_44k.mp4` | 6049 | `-f lavfi -i sine=frequency=440:sample_rate=44100:duration=0.2 -ac 6 -ar 44100 -b:a 192k` (5.1 layout from `-ac 6`) |
| `aac_lc_5_1_48k.mp4` | 6271 | `-f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.2 -ac 6 -ar 48000 -b:a 192k` (5.1 layout from `-ac 6`) |
Full command shape: `ffmpeg -nostdin -y -v error -threads 1 -fflags +bitexact -flags:v +bitexact -flags:a +bitexact -f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 <audio input and options> -c:v libx264 -preset veryfast -pix_fmt yuv420p -movflags +faststart <file>`, with `-c:a aac -profile:a aac_low` added before the output.
Golden: `ffprobe -v warning -threads 0 -print_format json -show_streams -show_chapters -show_format -i <file>`, run in this folder.
Not produced: **HE-AAC and HE-AACv2** (`-profile:a aac_he`, `aac_he_v2`). The reference build's native `aac` encoder
refuses both ("Profile not supported!"), and its `libfdk_aac` refuses them too ("Unable to set the AOT 5: Invalid config"
and "AOT 29"), so no HE-AAC MP4 could be made from lavfi input. Not forced. The HE-AAC fallback check needs a file from
another source (the existing HE-AAC sample is in TS: `corpus/golden/probe-downloads/ts_dvb_sub.json`).

## H.264 with two AAC tracks

`h264_two_audio_aac.mp4` (5507 bytes): H.264 and two mono AAC tracks, `eng` (440 Hz) and `deu` (880 Hz), for the
`-map 0:a:1` golden `corpus/golden/fixtures-hls/stratos-two_audio_mp4_a1/`. Common input as above, but the second
`sine` at 880 Hz is added: `-f lavfi -i sine=frequency=880:sample_rate=8000:duration=0.2 -map 0:v -map 1:a -map 2:a`.
Command: `-c:v libx264 -preset veryfast -pix_fmt yuv420p -c:a aac -ac 1 -b:a 32k -metadata:s:a:0 language=eng
-metadata:s:a:1 language=deu -movflags +faststart`, with the `+bitexact` flags of the common input.

## J01: H.264 with open GOPs
`h264_aac_open_gop.mp4` (16187 bytes): 3 s, 10 fps, keyframes at 0 s, 1 s and 2 s, B-frames, `open_gop=1`. The
keyframe at 1 s is followed in decode order by a B-frame at pts 0.9 s (checked with `ffprobe -show_packets`), so the GOP
is open. Made with `-f lavfi -i testsrc2=size=64x36:rate=10:duration=3 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=3
-c:v libx264 -preset veryfast -pix_fmt yuv420p -x264-params open_gop=1:keyint=10:min-keyint=10:scenecut=0:bframes=3:b-pyramid=none
-c:a aac -ac 1 -b:a 32k -movflags +faststart`, with the `+bitexact` flags of the common input. Goldens:
`corpus/golden/fixtures-hls/h264_aac_open_gop_mp4_ss*/` (see `README-open-gop.md`).

## J02: MP4 cover art, JPEG and PNG
`h264_aac_covr_jpeg.mp4` (5399 bytes) and `h264_aac_covr_png.mp4` (4865 bytes): the tiny `h264_aac.mp4` with a 64x36
still image as a second video stream, `attached_pic` (`mjpeg` and `png` in the `covr` box). The still images are
`testsrc2=size=64x36:rate=1` frames, one per file (`cover.jpg`, `cover.png`, made with `-frames:v 1 -fflags +bitexact`).
Muxed with `-map 0 -map 1 -c copy -disposition:v:1 attached_pic -fflags +bitexact -flags:v +bitexact`. Goldens: the V01
ffprobe command (`-v warning -threads 1 -print_format json -show_streams -show_chapters -show_format`, re-indented to two
spaces as `scripts/corpus/golden.py` writes them) in `corpus/golden/fixtures-ffprobe/h264_aac_covr_jpeg.mp4.json` and
`h264_aac_covr_png.mp4.json`. The reference prints one warning on stderr for the H.264 stream (`timescale not set`);
it is not in the JSON.

## J03: HEVC and AAC in Matroska
`hevc_aac.mkv` (4947 bytes): H.265 (`libx265 -preset ultrafast -x265-params log-level=error:pools=1 -pix_fmt yuv420p`) and
mono AAC (`-c:a aac -ac 1 -b:a 32k`) from `testsrc2=size=64x36:rate=10:duration=0.2` and `sine=frequency=440:sample_rate=8000:duration=0.2`,
with `-fflags +bitexact -flags:v +bitexact -flags:a +bitexact`. Goldens with and without `-tag:v hvc1`:
`corpus/golden/fixtures-hls/hevc_aac_mkv_*` (see `README-hevc-mkv.md`).

## H.264 with AC-3, E-AC-3 and Opus, in MP4 and Matroska

`h264_ac3.mp4`, `h264_eac3.mp4`, `h264_opus.mp4`, `h264_ac3.mkv`, `h264_eac3.mkv`, `h264_opus.mkv` (4609 to 6249 bytes):
`-f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 -f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.2 -map 0:v -map 1:a`,
`-c:v libx264 -preset veryfast -pix_fmt yuv420p -ac 2`, the audio codec `ac3` (128k), `eac3` (128k) or `libopus` (64k), the
container by the extension (`-f mp4` or `-f matroska`), with `-fflags +bitexact -flags:v +bitexact -flags:a +bitexact`.
Goldens: `corpus/golden/fixtures-hls/jellyfin-h264_*` and `stratos-h264_*` (see `README-h264-audio.md`).

## Matroska with subtitle tracks, tags and dispositions

`mkv_subs.mkv` (4143 bytes): H.264 (`libx264 -preset veryfast -pix_fmt yuv420p`, 64x36, 0.2 s), mono AAC (`eng`), and two
subtitle tracks: track 2 is SRT (`S_TEXT/UTF8`, `mkv_subs_eng.srt`, `language=eng`, `title=English`, `default`), track 3 is
ASS (`S_TEXT/ASS`, `mkv_subs_deu.ass`, a `{\an8}` override, `language=deu`, `title="Deutsch, forced"`, `forced`). Made with
`-f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.2 -i mkv_subs_eng.srt
-i mkv_subs_deu.ass -map 0:v -map 1:a -map 2:s -map 3:s -c:s:0 srt -c:s:1 ass`, the metadata and `-disposition:s:0 default
-disposition:s:1 forced` as the file's tags, with `+bitexact`. Golden: `corpus/golden/fixtures-ffprobe/mkv_subs.mkv.json` (the V01 command).

Not in this file, on purpose: a font attachment (no free-licence TTF under 64 KiB was found on the machine: the candidates
were not licence-checked, so none is added) and PGS or VobSub bitmap tracks (the reference's `dvdsub` encoder needs a bitmap
source that this task did not make). Both are open for the card that needs them.

## 9 s H.264 + AAC Matroska with and without Cues
`h264_aac_gop.mkv` (43524 bytes, with `Cues`) and `h264_aac_gop_nocues.mkv` (43414 bytes, `-live 1`, no `Cues`): 9 s, 10 fps,
keyframes every 2 s, B-frames; the same source as the MP4 `h264_aac_gop.mp4` in its own section, with the commands in
`corpus/golden/fixtures-hls/README-mkv-seek.md`. Goldens: `jellyfin-h264_aac_gop_mkv*` and `stratos-h264_aac_gop_mkv*`.

## HEVC MP4 with `hev1` and `hvc1` sample entries
`mp4/hevc_aac.mp4` (F4, 5714 bytes) has the sample entry `hev1`. `mp4/hevc_aac_hvc1.mp4` (5677 bytes) is the same streams copied
with `-c copy -tag:v hvc1 -movflags +faststart` and `+bitexact` (the reference build). Golden: `ffprobe` V01 in
`corpus/golden/fixtures-ffprobe/hevc_aac_hvc1.mp4.json` (the `hev1` one exists from F4); direct-stream goldens in
`corpus/golden/fixtures-hls/*-hevc_*_mp4*` (see `README-hevc-mp4.md`).

## Matroska with a wrong CueClusterPosition

`h264_aac_gop_badcue.mkv` (43524 bytes): `h264_aac_gop.mkv` with the first `CueClusterPosition` changed from 614 to 617 (a cue into the
middle of the cluster). Golden and measurement: `corpus/golden/fixtures-hls/README-badcue.md`.

## HEVC Matroska, 10-bit and 23.976 fps
`hevc10_aac.mkv` (10-bit, `yuv420p10le`) and `hevc_aac_2997.mkv` (23.976 fps), made with the reference build as described in
`corpus/golden/fixtures-hls/README-hevc-mkv-variants.md`; goldens `jellyfin-|stratos-hevc10_aac_mkv` and
`jellyfin-|stratos-hevc_aac_2997_mkv`.

## H.264 + AAC Matroska at five frame rates
`h264_aac_fps23976.mkv`, `h264_aac_fps2997.mkv`, `h264_aac_fps24.mkv`, `h264_aac_fps30.mkv`, `h264_aac_fps60.mkv`: 1 s each,
made with the reference build as described in `corpus/golden/fixtures-hls/README-fps-mkv.md`; ten direct-stream goldens.

## Subfolders with their own README (index, E07 on 2026-10-23)
| Folder | README heading (card) |
|---|---|
| `hls/` | Tiny HLS goldens |
| `hls/playlists/` | Multi-segment playlists of the reference build |
| `hostile/` | Tiny hostile fixtures |
| `mp4/` | Tiny HEVC and AV1 MP4 fixtures (F4) |
| `riff/` | Tiny RIFF fixtures (K18, TAIL-06) |
| `ogg/` | Tiny Ogg fixtures (K19, TAIL-07) |
| `subtitles/` | Tiny subtitle fixtures |
| `subtitles/edge/` | Subtitle edge cases (K27) |
| `flv/` | Tiny FLV fixtures (K20, TAIL-08) |
`mp3/` has no README.

## T46: Opus probe fixtures
`opus_noedit.mp4` (6130 bytes): audio only, stereo `libopus -b:a 64k`, 0.5 s, `-use_editlist 0` (ffmpeg's muxer writes an edit
list with the pre-skip otherwise, and a media time inside a sample is not reproduced by the probe yet); `opus_51.mkv`
(10991 bytes): H.264 64×36 plus 5.1 `libopus -b:a 128k` (`pan=5.1|…` from a sine). Both with `-fflags +bitexact -flags:v
+bitexact -flags:a +bitexact`, made with the reference. Goldens: `corpus/golden/fixtures-ffprobe/opus_noedit.mp4.json`,
`opus_51.mkv.json` (the command of that folder's README).

## AC-3 and E-AC-3 5.1 in MP4 and Matroska, with a mixing-metadata pair
`h264_ac3_51.mp4` (13415 bytes), `h264_ac3_51.mkv` (12864), `h264_eac3_51.mp4` (13417), `h264_eac3_51.mkv` (12852),
`h264_ac3_51_mix.mp4` (13415) and `h264_ac3_51_mix.mkv` (12864): H.264 (`libx264 -preset veryfast -pix_fmt yuv420p`, 64x36,
`testsrc2`, 0.2 s) and 6-channel `ac3` or `eac3` (`-b:a 384k`, `-ac 6`) from `sine=frequency=440:sample_rate=48000:duration=0.2`,
with `-fflags +bitexact -flags:v +bitexact -flags:a +bitexact`. The `_mix` pair adds `-dsur_mode 2 -dmix_mode 1 -ltrt_cmixlev 0.5
-ltrt_surmixlev 0.5 -loro_cmixlev 0.5 -loro_surmixlev 0.5 -room_type 1 -mixing_level 80 -dialnorm -27 -copyright 1 -original 1`.
Made by `make.py` with the reference build (jellyfin-ffmpeg 8.1.3-1).

Goldens: the V01 ffprobe output (`corpus/golden/fixtures-ffprobe/<name>.json`, see `corpus/golden/fixtures-ffprobe/README.md`).
Measured with the reference: the `_mix` bitstream differs from the plain one (the two files differ from byte 3 of the first
audio frame), but ffprobe prints the same fields for both (`dmix_mode "0"`, `ltrt_cmixlev` and `loro_surmixlev` `"0.000000"`).
So the goldens do not pin the mixing bits; a probe field that copies them would differ from ffprobe on the `_mix` files and
must not be added without a card for it.

## Matroska with a PGS track, an ASS track and a font attachment
`mkv_pgs_ass_font.mkv` (4356 bytes): H.264 (`testsrc2`, 64x36, 0.2 s), mono AAC, then four tracks: stream 2 is a PGS
bitmap track (`S_HDMV/PGS`, `language=eng`, `default`), stream 3 is ASS (`S_TEXT/ASS`, `language=deu`, the file
`mkv_subs_deu.ass`), stream 4 is an attachment `placeholder.ttf` with `mimetype=font/ttf`.

- **PGS:** the reference has no PGS encoder, so `make.py` writes the `sup` file by hand: one 32x12 opaque white
  box at (16, 20), shown at 0.02 s and cleared at 0.15 s (PCS, WDS, PDS, ODS, END segments). The reference's `sup` demuxer
  reads it; `ffprobe -show_frames` on stream 2 gives a frame with `num_rects 1` and one with `num_rects 0`, and
  `-map 0:s:0 -c:s dvdsub` decodes it without error.
- **Attachment:** `placeholder.ttf` is **not a font**: 98 bytes of text, so no font licence is involved. The probe reads
  only its filename and mimetype. A real font under 64 KiB with a free licence is still wanted for a font-parsing test.
- Made by `make.py` with the reference build (jellyfin-ffmpeg 8.1.3-1), with `+bitexact` as in the other fixtures.
  Golden: `corpus/golden/fixtures-ffprobe/mkv_pgs_ass_font.mkv.json` (the V01 command).

## T47: subtitle variants, attachments and a late subtitle
Made by a script with the reference build (jellyfin-ffmpeg 8.1.3-1, `+bitexact`); goldens in
`corpus/golden/fixtures-ffprobe/` (the V01 command).

- `mkv_subs_variants.mkv` (9198 bytes): H.264, mono AAC, SubRip (`eng`, title `English SDH`, hearing impaired), ASS (`jpn`,
  forced), a 1920x1080 PGS (`deu`, not default) and four attachments of 89 to 93 bytes: `a.ttf`
  (`application/x-truetype-font`, with a description), `b.otf` (`application/vnd.ms-opentype`), `c.bin` (`binary`) and
  `d.dat` (`application/octet-stream`, which FFmpeg names no codec for). The attachments are **not fonts**: text, so no
  licence is involved.
- `subs_late_12s.mkv` (40993 bytes): 12 s of H.264 at 6 kbit/s and AAC; a PGS track and a SubRip track whose only cue is
  at 3 s. ffprobe reads the PGS packet (start 3 s, size 1920x1080) but not the SubRip one (start 0, the file's duration of
  12.128 s): the rule the probe cannot reproduce, so the file stays with ffprobe (test
  `matroska_late_subtitle_is_left_to_ffprobe`).
- VobSub: a file made with `-c:s dvdsub` from the PGS bitmaps probed with a duration of 1193 hours (timestamps of the
  encoder), so no fixture; VobSub stays with ffprobe.

## Opus in Matroska without BlockDuration
`h264_opus_nobd.mkv` (4428 bytes): `h264_opus.mkv` with the Opus track's `BlockDuration` removed by
`scripts/corpus/opus_no_block_duration.py` (the rewrite, not a new mux). Golden: `corpus/golden/fixtures-ffprobe/h264_opus_nobd.mkv.json`
(V01); the reference's HLS output and the packet durations are in `corpus/golden/fixtures-hls/README-opus-nobd.md`.

## Opus with channel mapping family 1 (5.1) and 2 (first-order ambisonics), in MKV and MP4
`opus_51_f1.mkv` (3067 bytes), `opus_51_f1.mp4` (3257), `opus_ambi_f2.mkv` (3907) and `opus_ambi_f2.mp4` (4095): audio only,
0.5 s sine at 48 kHz, `-c:a libopus -b:a 128k -ac 6 -mapping_family 1` (5.1) or `-ac 4 -mapping_family 2` (ambisonics), with
`+bitexact`. Made by `make.py` with the reference build (jellyfin-ffmpeg 8.1.3-1). The reference wrote all four
(family 2 accepted at 4 channels). Checked in the headers: the MKV `OpusHead` byte 18 is 1 and 2; the MP4 `dOps`
mapping-family byte is 1 and 2. Goldens: `corpus/golden/fixtures-ffprobe/<name>.json` (V01). The reference reports
`channel_layout` `5.1` for family 1 and `ambisonic 1` for family 2, with `initial_padding` 312.

## Opus CodecDelay that is not a whole number of samples
`h264_opus_delay651.mkv` (4609 bytes): `h264_opus.mkv` with the Opus `CodecDelay` changed from 6500000 ns (312 samples
exactly) to 6510000 ns (312.48 samples), a same-size edit of the 3-byte value (`make.py`). Golden: the V01
ffprobe output `corpus/golden/fixtures-ffprobe/h264_opus_delay651.mkv.json`. Measured with the reference: `initial_padding`
is **312** (the fraction is dropped, not rounded to 313), and the audio packets' `Skip Samples` side data is `312` as in the original.

## fragmented MP4 variants
Four 1.0 s fragmented files, H.264 64×36 at 10 fps with a keyframe every 5 frames (`-g 5 -keyint_min 5 -sc_threshold 0`)
and AAC-LC mono 8 kHz (`-c:a aac -ac 1 -b:a 32k`), made with the reference build and the common `+bitexact` flags. Each
is under 11 KiB. Goldens: `corpus/golden/fixtures-ffprobe/<name>.mp4.json` (the reference `ffprobe` command of that
folder's README, run in this folder).

| File | Bytes | Command (after the common input) | Fragments (`moof` boxes, measured with `scripts/corpus/boxdump.py`) |
|---|---|---|---|
| `frag_keyframe_empty_moov.mp4` | 8063 | `-movflags +empty_moov` | 2 `moof`, one `mdat` each (cut at the keyframes); `trun` flags `0xa05` (no sample durations) and `0x301` (durations) |
| `frag_separate_moof.mp4` | 8127 | `-movflags +empty_moov+separate_moof` | 4 `moof`/`mdat` pairs: the same keyframe cuts, each `moof` before its own `mdat` |
| `frag_every_frame.mp4` | 10040 | `-movflags +empty_moov+frag_every_frame` | 19 `moof` (one per video sample, and audio fragments between them); `trun` flags `0x805` (first sample: composition offset) and `0x1` (data offset only) |
| `frag_duration.mp4` | 8174 | `-movflags +empty_moov -frag_duration 500000` (microseconds) | 3 `moof`: fragments cut by duration, not only at keyframes |

In all four the `tfhd` flags are `0x39` (base data offset, default duration, default size and default flags present),
and the `trex` boxes carry default duration, size and flags all `0`. So the stock muxer puts its defaults in each `tfhd`,
not in `trex`. A file with non-zero `trex` defaults and no `tfhd` defaults is not made: the reference muxer does not
write it and a hand edit would be a new kind of file. `tfdt` is present in every fragment; a `tfdt`-less fragment is not
made either. The `trun` flags above come from the first two fragments of each file only (a short one-off reader, not
committed).

## Matroska with content encodings
`h264_ac3_strip.mkv` (6235 bytes): `h264_ac3.mkv` with the AC-3 track's common frame prefix removed and stored as
`ContentCompSettings` (header stripping, `ContentCompAlgo` 3, as mkvmerge writes it). `h264_zlib.mkv` (6138 bytes):
`h264_ac3.mkv` with every H.264 frame zlib-compressed (`ContentCompAlgo` 0). Both made by
`python3 -I scripts/corpus/make_content_encoding_fixtures.py` (it rewrites sizes, `SeekHead` and `Cues` and checks that
both decode back to the source's frames); goldens and the reference's HLS run in
`corpus/golden/fixtures-hls/README-content-encodings.md`. `sme` leaves both to the fallback.

## many empty Chapters elements before the first cluster
`mkv_empty_chapters.mkv` (3305 bytes): `h264_only_n4.mkv` with 80 empty `Chapters` elements between `Tracks` and the
first `Cluster` (more than the probe's `MAX_TAGS_ELEMENTS`), made by `python3 -I scripts/corpus/make_chapters_hostile.py`.
The reference ffprobe prints no chapters; golden `corpus/golden/fixtures-ffprobe/mkv_empty_chapters.mkv.json`.

## T74: H.264 in Matroska whose SPS states no reorder depth
`h264_norestr_d1.mkv` (61531 bytes), `h264_norestr_d2.mkv` (59561 bytes), `h264_norestr_late.mkv` (60400 bytes): 3 s of
`testsrc2` at 320×180, 24 fps, x264 (`-preset veryfast -crf 40 -g 24`) with `-bf 2` and no pyramid, `-bf 3` with a
normal pyramid and fixed B-frames, and `-bf 3` with a normal pyramid and adaptive B-frames; AAC-LC 48 kHz. Each has the
`bitstream_restriction_flag` of its `avcC` SPS cleared in place (the restriction's bits stay behind the cleared flag).
The reference's guessed depth (ffprobe `has_b_frames`): 1, 2 and 1; the last reorders 2 deep only after its first 7
pictures, so `sme` falls back for it. Made with Ubuntu's FFmpeg 6.1.1 and the reference build:
`python3 -I scripts/corpus/make_no_restriction_fixtures.py --encoder /usr/bin/ffmpeg --reference <reference>/ffmpeg`,
which also writes the goldens `corpus/golden/fixtures-hls/norestr-h264_norestr_{d1,d2}-{stratos,jellyfin}`.

## T54: open-GOP and edit-list-free MP4, open-GOP Matroska
3 s of `testsrc2` at 160×90, 10 fps, AAC-LC 48 kHz 32 kb/s, x264 `-preset veryfast -g 10` with
`keyint=10:min-keyint=10:scenecut=0`, made with Ubuntu's FFmpeg 6.1.1:

- `h264_aac_open_gop_el.mp4` (44973 bytes): `-bf 3 -x264-params open_gop=1:b-pyramid=normal:…`, with an edit list.
- `h264_aac_open_gop_noel.mp4` (44909 bytes): the same with `-use_editlist 0`.
- `h264_aac_gop_noel.mp4` (45240 bytes): closed GOP, `-bf 2`, `-use_editlist 0`.
- `h264_aac_open_gop_el.mkv` (44283 bytes): `h264_aac_open_gop_el.mp4` remuxed with `ffmpeg -i … -c copy`.

Their key frames' presentation and decode times differ by different amounts (open GOP) or the file has no edit list,
so the reference's seek (decode times, `mov_seek_stream`) and a search by presentation time pick different key frames;
`crates/sme-media/tests/mp4_seek.rs` holds the reference's answers.

## edit-list cuts of `h264_aac_gop.mp4` (`elst_rules/`)

`elst_rules/ss01_t1.mp4`, `ss05_t2.mp4`, `ss10_t3.mp4`, `ss15_t4.mp4`, `ss25_t1.mp4`, `ss40_t3.mp4` (6.5 to 24.3 KiB): stream
copies with an edit list, made by the reference build (FFmpeg 8.1.3-Jellyfin) as
`ffmpeg -nostdin -y -v error -ss <start> -t <duration> -i h264_aac_gop.mp4 -map 0 -c copy -avoid_negative_ts make_zero
-fflags +bitexact -flags:v +bitexact -flags:a +bitexact <fixture>.mp4` (the name is `ss<start×10>_t<duration>`). The
expected starts and durations in `crates/sme-media/src/mp4/elst_rules.rs` are the reference ffprobe's.


## AAC ADTS parser fixture

`adts/aac_stereo_44k.aac` (1734 bytes): 0.2 s of 440 Hz stereo audio at 44.1 kHz, AAC-LC at 64 kbit/s, made with
FFmpeg 8.1.3-Jellyfin. Generate from the fixture directory with:

```sh
../../../../tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg -nostdin -y -v error -fflags +bitexact -flags:a +bitexact \
  -f lavfi -i sine=frequency=440:sample_rate=44100:duration=0.2 -ac 2 -c:a aac -b:a 64k -f adts adts/aac_stereo_44k.aac
```

The reference `ffprobe -v error -show_entries stream=profile,sample_rate,channels,bit_rate -show_entries packet=size,duration -of compact=p=0:nk=0`
reports profile LC, sample rate 44100, 2 channels, bitrate 59742, and packet sizes `140,238,172,148,177,181,159,169,185,165`.

## AV1 config

`av1/av1_main_8bit_420.mp4` (1,490 bytes), generated with the pinned Jellyfin FFmpeg 8.1.3 (SVT-AV1 4.2.0):
`ffmpeg -nostdin -y -v error -fflags +bitexact -flags:v +bitexact -f lavfi -i testsrc2=size=64x36:rate=10:duration=0.2 -c:v libsvtav1 -preset 12 -crf 50 -pix_fmt yuv420p -movflags +faststart av1_main_8bit_420.mp4`.
FFprobe reports `profile=Main`, `level=0`, and `pix_fmt=yuv420p`.

Colours in the AV1 sequence header, made in this folder with the pinned build:
- `av1/av1_bt709_full.mp4` (1,598 bytes): `ffmpeg -v error -y -f lavfi -i testsrc2=s=64x36:d=0.2:r=25 -c:v libsvtav1 -preset 12 -crf 50 -pix_fmt yuv420p -colorspace bt709 -color_range pc av1_bt709_full.mp4` (SVT-AV1 writes the matrix and the range, primaries and transfer stay unspecified; a `colr` box is written).
- `av1/av1_pq_nocolr.mp4` (1,581 bytes): `ffmpeg -v error -y -i av1_bt709_full.mp4 -c copy -bsf:v av1_metadata=color_primaries=9:transfer_characteristics=16:matrix_coefficients=9:color_range=tv -movflags -write_colr av1_pq_nocolr.mp4` (BT.2020/PQ only in the sequence header, no `colr`).
Goldens: `corpus/golden/fixtures-ffprobe/av1_bt709_full.mp4.json`, `av1_pq_nocolr.mp4.json` (J04 command).

## VP9 `vpcC`

`vp9/vp9_profile0_8bit_420.mp4` (1,196 bytes), generated with pinned Jellyfin FFmpeg 8.1.3 and `libvpx-vp9` from `testsrc2=size=64x36:rate=5:duration=0.4` (realtime, CPU-used 8, CRF 63, yuv420p). FFprobe reports Profile 0, `vp09.00.10.08`, `yuv420p`, and limited (`tv`) range.

Colour space and range in the VP9 key-frame header, made in this folder with the pinned build
from `testsrc2=s=64x36:d=0.4:r=5` (`-c:v libvpx-vp9 -deadline realtime -cpu-used 8 -crf 63 -b:v 0`):
- `vp9/vp9_bt709_full.mp4` (1,226 bytes): `-pix_fmt yuv420p -colorspace bt709 -color_primaries bt709 -color_trc bt709 -color_range pc`.
- `vp9/vp9_pq10.mp4` (1,207 bytes): `-pix_fmt yuv420p10le -profile:v 2 -colorspace bt2020nc -color_primaries bt2020 -color_trc smpte2084`.
ffprobe prints only `color_space` and `color_range` for both (from the bitstream). Goldens: `corpus/golden/fixtures-ffprobe/vp9_bt709_full.mp4.json`, `vp9_pq10.mp4.json` (J04 command).

## HEVC HDR metadata

`hdr/hevc_master_display_clli.mp4` (6,194 bytes), generated with pinned Jellyfin FFmpeg 8.1.3 and libx265 using 64×36 `testsrc2`, 5 fps, ultrafast, CRF 50, and x265 `master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50):max-cll=1000,400`. Transcoded with the reference to populate `mdcv` and `clli` sample entry child boxes. FFprobe `-show_streams` reports Mastering display metadata and Content light level metadata side data. Golden: `corpus/golden/fixtures-ffprobe/hevc_master_display_clli.mp4.json` (J04 command).

## MOV audio channel layouts

`chan/stereo.mov` and `chan/surround51.mov` are small 0.1-second `anullsrc` MOV files generated by pinned Jellyfin FFmpeg 8.1.3 with `pcm_s16le`, stereo and 5.1 at 48 kHz. FFprobe reports `stereo` and `5.1`; the latter carries a channel bitmap in `chan`.

## MPEG-TS PSI

Uses `h264_aac.ts` and `ts_h264_ac3.ts` (existing fixtures). Pinned FFprobe `-show_programs` reports program 1, PMT PID 4096, PCR PID 256, with video PID 256 and audio PID 257; codec names are H.264/AAC and H.264/AC-3.

## MPEG-TS PES timestamps

Uses existing `h264_aac.ts`. Pinned FFprobe's first packet timestamps are video PTS/DTS 137520 and audio PTS/DTS 126000 in the 90 kHz clock.

## DTS 5.1 in Matroska
`h264_dts_51.mkv` (21,760 bytes): `ffmpeg -f lavfi -i testsrc2=s=64x36:d=0.2:r=10 -f lavfi -i sine=f=440:d=0.2 -filter:a "aformat=channel_layouts=5.1(side)" -c:v libx264 -c:a dca -strict -2 -ar 48000 -b:a 768k h264_dts_51.mkv` with the pinned build (DTS core, `AMODE` 9 with LFE, no extension). ffprobe: `5.1(side)`. Golden: `corpus/golden/fixtures-ffprobe/h264_dts_51.mkv.json`.

## TrueHD 5.1 in Matroska
`h264_truehd_51.mkv` (13,355 bytes): `ffmpeg -f lavfi -i testsrc2=s=64x36:d=0.2:r=10 -f lavfi -i sine=f=440:d=0.2 -filter:a "aformat=channel_layouts=5.1(side):sample_fmts=s16" -c:v libx264 -c:a truehd -strict -2 -ar 48000 h264_truehd_51.mkv` with the pinned build. ffprobe: `5.1(side)`, `bits_per_raw_sample` 24. Golden: `corpus/golden/fixtures-ffprobe/h264_truehd_51.mkv.json`.

## Dolby Vision configuration in MP4

`dovi/hevc_dovi.mp4` (5,746 bytes), generated by `scripts/corpus/make_dovi_fixture.py` from `crates/sme-media/tests/fixtures/mp4/hevc_aac.mp4` with a hand-patched `dvcC` box (profile 8, level 6, RPU present, BL present, compatibility ID 1). Decodes cleanly with the reference build (`ffmpeg -v error -i dovi/hevc_dovi.mp4 -f null -`). FFprobe `-show_streams` reports `DOVI configuration record` side data. Golden: `corpus/golden/fixtures-ffprobe/hevc_dovi.mp4.json`.

## FLAC and ALAC in MP4 and M4A
Made with the pinned reference build (`ffmpeg version 8.1.3-Jellyfin`, no `-strict` flag needed) from lavfi sine sources, `-fflags +bitexact -flags:a +bitexact`:

- `mp4/flac_mono_44k_16.mp4` (6,780 bytes): `-f lavfi -i sine=frequency=440:sample_rate=44100:duration=0.5 -ac 1 -c:a flac -sample_fmt s16`. ffprobe: `flac`, mono, 44100 Hz, `s16`, 16 bits.
- `mp4/flac_stereo_48k_24.mp4` (27,678 bytes): `-f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.5 -ac 2 -c:a flac -sample_fmt s32 -bits_per_raw_sample 24`. ffprobe: `flac`, stereo, 48000 Hz, `s32`, 24 bits.
- `mp4/alac_stereo_44k_16.m4a` (9,321 bytes): `-f lavfi -i sine=frequency=440:sample_rate=44100:duration=0.5 -ac 2 -c:a alac -sample_fmt s16p`. ffprobe: `alac`, stereo, 44100 Hz, `s16p`, 16 bits.
- `mp4/alac_51_48k_24.mp4` (31,758 bytes): `-f lavfi -i sine=frequency=440:sample_rate=48000:duration=0.1 -ac 6 -channel_layout 5.1 -c:a alac -sample_fmt s32p`. ffprobe: `alac`, 5.1, 48000 Hz, `s32p`, 24 bits.

No video in any of them (audio-only, as planned). Goldens: `corpus/golden/fixtures-ffprobe/<name>.json` (script `make.py`). The reference build refused none of them.

## Further probe fixtures: HDR10, MP3 and FLAC
Made by `make.py` with the pinned reference build (`ffmpeg version 8.1.3-Jellyfin`), `-fflags +bitexact -flags:a +bitexact -flags:v +bitexact`. Goldens: `corpus/golden/fixtures-ffprobe/<name>.json` (J04 command).

- `hdr/hevc10_hdr10_mastering.mkv` (6,223 bytes): `libx265 -pix_fmt yuv420p10le -preset ultrafast -crf 50` from `testsrc2=s=64x36:d=0.5:r=10` with `hdr10=1:master-display=G(13250,34500)B(7500,3000)R(34000,16000)WP(15635,16450)L(10000000,50):max-cll=1000,400`, first into an MP4, then a decode/encode pass into Matroska. A single pass from a raw `.hevc` file failed to mux ("Can't write packet with unknown timestamp"), so the two-pass route is the one that works. ffprobe: `Mastering display metadata` (red_x 17/25, max_luminance 1000/1) and `Content light level metadata` (max_content 1000, max_average 400).
- `mp3/mp3_vbr_lame_stereo.mp3` (5,197 bytes): `sine=frequency=440:sample_rate=44100:duration=1 -ac 2 -c:a libmp3lame -q:a 4`, a VBR MP3 with the Xing/LAME header the encoder writes by default (bit_rate 41576 in ffprobe).
- `flac/flac_png_cover.flac` (14,927 bytes): `sine` 0.5 s mono 44.1 kHz `s16` FLAC, with `spikes`-made `cover.png` (32x32 `testsrc2`) muxed as `-c:v png -disposition:v attached_pic`. ffprobe: stream 1 is `png`, `attached_pic` 1.
- `mp3/mp3_id3v1.mp3` (3,304 bytes): the same encoder with `-write_id3v1 1` and the tags `title`, `artist`, `album`, `date`, `comment`, `track`, `genre`; then the leading ID3v2 header (189 bytes) is removed, so the file has an ID3v1 tag alone. Deviation from the card: with `-id3v2_version 0` the reference writes only the comment field, so the ID3v2 header was removed afterwards instead. ffprobe shows the seven tags.

## JPEG cover sampling
`h264_aac_covr_jpeg422.mp4`, `h264_aac_covr_jpeg444.mp4`: `testsrc2=s=64x36:d=0.4:r=10` H.264 + AAC with a 48x32 `testsrc2` JPEG cover (`-c:v mjpeg -pix_fmt yuvj422p` / `yuvj444p`) muxed with `-map 0 -map 1 -c copy -disposition:v:1 attached_pic`, pinned build. ffprobe: `yuvj422p` / `yuvj444p`.

## Further probe fixtures: HEVC, AV1 and others
Made by `make.py` with the pinned reference build (`ffmpeg version 8.1.3-Jellyfin`), `-fflags +bitexact -flags:a +bitexact -flags:v +bitexact`. Goldens: `corpus/golden/fixtures-ffprobe/<name>.json` (J04 command). The reference refused none of them (the MPEG-1 video needs 25 fps: 10 fps failed on the first try).

- `mov/pcm_s24le_stereo_48k.mov` (29,540 bytes), `mov/pcm_s32le_mono_44k.mov` (18,380), `mov/pcm_f32le_stereo_44k.mov` (36,020), `mov/pcm_u8_mono_8k.mov` (1,486): lavfi sine, 0.1 s, `-c:a pcm_*`. ffprobe: `pcm_s24le` `s32` 24 bits; `pcm_s32le` `s32` 32 bits; `pcm_f32le` `flt`; `pcm_u8` `u8`.
- `ps/mpeg2_ac3.vob` (12,288 bytes): `testsrc2` 64x36 at 10 fps with `mpeg2video` 300 kb/s, and AC-3 stereo 96 kb/s, `-f vob`. ffprobe: `mpeg2video` (width 64), `ac3` `fltp` 48 kHz stereo.
- `ps/mpeg1_mp2.mpg` (12,288 bytes): `testsrc2` 64x36 at 25 fps with `mpeg1video` 300 kb/s, MP2 stereo 64 kb/s, `-f mpeg`. ffprobe: `mpeg1video` with `bit_rate` 104857200 (the VBR marker, 262143 × 400), `mp2` `s16p` 44.1 kHz stereo.
- `mp3/mp3_id3v23_png_cover.mp3` (3,980 bytes): ID3v2.3 with a 32x32 PNG as `APIC` (`attached_pic`), title, artist, album, comment and the custom key `custom_key`. ffprobe: `mp3` plus `png` (attached).
- `mp3/mp3_id3v23_genre_rock.mp3`, `mp3/mp3_id3v23_genre_numeric.mp3`, `mp3/mp3_id3v24_genre_rock.mp3`, `mp3/mp3_id3v24_genre_numeric.mp3` (3,370 bytes each): the same tags with genre `Rock` (ID3v2.3 and v2.4 writers) and genre `(17)` (the `TCON` bytes hold `(17)`). ffprobe prints `genre` `Rock` for both genre forms, so the reader turns `(17)` into the name. Custom key (`TXXX`) prints as `custom_key`.
- `hdr/colour_*.mkv` (4.7 to 46.6 KB; the 13 served ones have goldens `corpus/golden/fixtures-ffprobe/colour_*.mkv.json`): written by the reference build (`testsrc2` 128x72 through libx264/libx265 into MP4, stream copy or a decode/encode pass into Matroska) and, for the cases a muxer cannot write, edited in place by a script (same sizes, only Colour children): `h264_hdr10`, `hevc10_hdr10`, `hevc10_cll_only`, `hevc10_mastering_only`, `hevc10_odd_floats` (mastering floats 0.70831, 0.31271234, 4000.5, 0.0001), `hevc10_no_primaries` (zero chromaticities), `h264_container_differs` and `hevc10_container_differs` (Colour disagrees with the VUI), `h264_siting` and `hevc_siting` (ChromaSitingHorz/Vert), `h264_full_range` and `hevc_full_range` (`yuvj420p`), `hevc_pyramid_aac` (B-pyramid and AAC, the HEVC timing); `h264_matrix_unnamed` (matrix 100) and `h264_444_rgb` (4:4:4 with matrix 0, `gbrp`) are left to ffprobe and have no golden.
- `mp4/range_*.mp4`, `mp4/range_h264_full.mov` (4.2 to 7.9 KB; goldens `corpus/golden/fixtures-ffprobe/range_*.json`, except `range_h264_444_colr_rgb.mp4`, which is left to ffprobe): `testsrc2` 128x72, 1 s, written by the reference build: full or limited range from the VUI only (`vui_full`), from `colr` only (`colr_full`, stream copy with colour options), `colr` and VUI disagreeing both ways (`colr_full_vui_limited`, `colr_limited_vui_full`, `hevc_colr_limited_vui_full`), 4:2:2 and 4:4:4 (`yuvj422p`, `yuvj444p`), 10-bit full range, HEVC full range, MOV; `444_colr_rgb` has `colr` matrix 0 (`gbrp`).
- `mp4/hevc_hvc1_hvcc_{vps_typed_sps,sps_typed_vps,swapped}.mp4` (3,985 bytes each; goldens `corpus/golden/fixtures-ffprobe/<name>.json`): `hevc_aac.mp4` stream-copied as `hvc1` with the in-band VPS/SPS/PPS removed (`filter_units`), so ffprobe has only the `hvcC`; then the array-type byte of the VPS and/or SPS array changed in place (`make.py`). ffprobe still reads the 64-wide `yuv420p` stream from them.

## FLAC and Ogg fixtures for card D
Made by `bash make.sh <reference folder> <output folder>` with the reference build (`ffmpeg`, 8.1.3-Jellyfin). Every file is under 40 KB. Goldens: `corpus/golden/fixtures-ffprobe/<name>.json` (J04 arguments, run in the fixture's folder). The reference accepted all of them.

- `flac/flac_stereo_48k_16.flac` (15,091 bytes): stereo 48 kHz, `s16`, 16 bits. ffprobe: `flac`, stereo, 48000 Hz, 16 bits.
- `flac/flac_stereo_48k_24.flac` (35,173 bytes): stereo 48 kHz, `s32` with `-bits_per_raw_sample 24`. ffprobe: `flac`, stereo, 24 bits.
- `flac/flac_tags_cover.flac` (14,995 bytes): mono 44.1 kHz `s16` FLAC with Vorbis comments (`title`, `artist`, `album`) and a 32x32 PNG (`testsrc2`) as `attached_pic`. ffprobe: `flac` plus `png` (stream 1), the three tags on the format.
- `ogg/ogg_vorbis_st_48k.ogg` (5,754 bytes): Vorbis, stereo 48 kHz, `-q:a 3`.
- `ogg/ogg_opus_st_48k.ogg` (5,491 bytes): Opus, stereo 48 kHz, 64 kb/s.
- `ogg/ogg_opus_51.ogg` (2,946 bytes): Opus, 5.1 (6 channels, `-mapping_family 1`), 160 kb/s. ffprobe: `channel_layout` `5.1`.
- `ogg/ogg_flac_st_48k24.ogg` (27,184 bytes): FLAC in Ogg, stereo 48 kHz, 24 bits.
- `ogg/ogg_chained_opus.ogg` (11,431 bytes): two Opus logical streams in one file (a stereo tone at 440 Hz, then one at 660 Hz), concatenated after each was written. The serials are random here. The reference decodes both halves (192,000 bytes of `s16le` against 96,000 for each half), and its probe reports only the first stream (`nb_streams` 1, duration 0.5065 s). The same-codec chain also decodes with `+bitexact`. The earlier failure in `ogg/README.md` joined an Opus and a Vorbis file: `upstream/ffmpeg/libavformat/oggdec.c` `ogg_replace_stream` returns EINVAL when the codec differs from the first stream (lines 237–238).

## audio-only DTS and TrueHD fixtures for card F
Made by `bash make.sh <reference folder> <output folder>` with the reference build (`ffmpeg`, 8.1.3-Jellyfin). Every input is `sine` 440 Hz at 48 kHz for 0.2 s, with `-strict -2` for `dca` and `truehd`. Goldens: `corpus/golden/fixtures-ffprobe/<name>.json` (J04 arguments). Every file is under 21 KB.

- The **encoders refuse** the layout name `5.1`: `Specified channel layout '5.1' is not supported by the dca encoder` (and the same for `truehd`, which lists `5.1(side)`). The 5.1 files use `-channel_layout '5.1(side)'`; ffprobe then reports `5.1(side)`.
- `dts/dts_st_48k.mkv` (20,139 bytes) and `dts/dts_st_48k.dts` (19,456 bytes): DTS core, stereo, 48 kHz. Golden durations are 0.200000 (MKV) and 0.202667 (raw).
- `dts/dts_51_48k.mkv` (20,139 bytes) and `dts/dts_51_48k.dts` (19,456 bytes): DTS core, 6 channels, `5.1(side)`, 48 kHz.
- `truehd/truehd_st_48k.mkv` (9,007 bytes): TrueHD, stereo, 48 kHz.
- `truehd/truehd_51_48k.mkv` (11,636 bytes): TrueHD, 6 channels, `5.1(side)`, 48 kHz.
- `truehd/truehd_51_48k.thd` (9,626 bytes): raw TrueHD (`-f truehd`), 6 channels, `5.1(side)`. The reference's probe reads it without a format option; its golden has no `duration` (raw format).
- `truehd/truehd_st_48k.thd` (7,012 bytes): raw TrueHD, stereo. **The reference refuses it** with its normal probe (`truehd_st_48k.thd: Invalid data found when processing input`, exit 1). It reads with `-f truehd` (`channels` 2), so the file is valid and only the automatic detection fails. No golden is written for it; it is listed here so the refusal is on record.

## card H fixtures (FLV, raw ADTS, WAV)
Made by `bash make.sh <reference folder> <output folder>` with the reference build (`ffmpeg`, 8.1.3-Jellyfin). Existing fixtures that card H uses (not regenerated): `flv/flv_h264_aac.flv`, `flv/flv_audio_only.flv`, `flv/flv_keyframe_index.flv`; `ac3/ac3_51.ac3`, `ac3/ac3_mono.ac3`, `ac3/eac3_51.eac3`, `ac3/eac3_mono.eac3`; `adts/aac_stereo_44k.aac`; `riff/wav_pcm_s16le.wav`, `riff/wav_pcm_f32le.wav`, `riff/wav_51_extensible.wav` (the WAV extensible 5.1 was already there, so it was not added again).

- `adts/aac_mono_48k.aac` (1,980 bytes): raw ADTS, AAC-LC, mono, 48 kHz, 64 kb/s. Reference: `aac`, 1 channel, mono, 48000 Hz.
- `adts/aac_51_48k.aac` (4,323 bytes): raw ADTS, AAC-LC, 5.1, 48 kHz, 256 kb/s (`-channel_layout 5.1`). Reference: `aac`, 6 channels, `5.1`, 48000 Hz.
- `riff/wav_pcm_s24le.wav` (28,902 bytes): 24-bit PCM, mono, 48 kHz (see `riff/README.md`).
- `flv/flv_pipe_meta_duration0.flv` and `flv/flv_meta_no_duration.flv` (2,989 bytes each): see `flv/README.md`.
- **E-AC-3 7.1: not made.** `-c:a eac3 -ac 8 -channel_layout 7.1` fails: `Specified channel layout '7.1' is not supported by the eac3 encoder` (exit 234; its list ends at `5.1`). The 5.1 E-AC-3 file already exists (`ac3/eac3_51.eac3`).

## Fixtures for AIFF, AIFC, WavPack, WMA v2 and WMV2
Made by `bash make.sh <reference folder> <output folder>` with the reference build (`ffmpeg`, 8.1.3-Jellyfin) on the CPU. Each input is `sine` 440 Hz at 48 kHz for 0.2 s. Goldens: `corpus/golden/fixtures-ffprobe/<name>.json` (J04 arguments). Every file is under 40 KB.

- `aiff/aiff_s16be_st_48k.aiff` (38,454 bytes): AIFF, `pcm_s16be`, stereo, 48 kHz. ffprobe: `aiff`, duration 0.2.
- `aiff/aiff_s24be_mono_48k.aiff` (28,854 bytes): AIFF, `pcm_s24be`, mono, 48 kHz, 24 bits (`bits_per_raw_sample` 24).
- `aiff/aifc_s16le_st_48k.aifc` (38,472 bytes): AIFC (the form type in the first bytes is `AIFC`), `pcm_s16le`, stereo, 48 kHz. ffprobe: `aiff`.
- `wavpack/wavpack_st_16.wv` (6,653 bytes), `wavpack/wavpack_st_24.wv` (15,455 bytes): raw WavPack (`-f wv`), stereo, 48 kHz, 16 and 24 bits (`-sample_fmt s32p -bits_per_raw_sample 24`).
- `wavpack/wavpack_51_16.wv` (9,139 bytes), `wavpack/wavpack_51_24.wv` (9,079 bytes): raw WavPack, 5.1, 16 and 24 bits.
- `asf/wma_v2_st_48k.wma` (6,944 bytes): WMA v2 (`wmav2`) audio only, ASF, stereo, 48 kHz.
- `asf/wmv2_wma2_st_48k.wmv` (7,295 bytes): `testsrc2` 64x36 at 10 fps as `wmv2` video with `wmav2` stereo audio, ASF. ffprobe: video `wmv2`, audio `wmav2`.

**Not written by the reference:** APE (`Requested output format 'ape' is not known`, exit 234: the build has no `ape` muxer) and VC-1 (no `vc1` or `wmv3` encoder in `ffmpeg -encoders`). No fixture for either.

## MPEG-TS fixtures

Made by `make-ts-fixtures.sh` with the reference build (jellyfin-ffmpeg 8.1.3-1). Each file is 0.5 s of `testsrc2`
(64x36, 10 fps) and `sine` (48 kHz), except where noted. Goldens: `<name>.ts.probe.jsonc` (ffprobe `-show_format
-show_streams -show_programs`, compacted, licence header).

| File | Streams (ffprobe) | Start time (s) | Note |
|---|---|---|---|
| `ts_mpeg2_mp2.ts` | mpeg2video, mp2 (2 ch) | 1.489978 | MPEG-2 with MP2 |
| `ts_ac3_only.ts` | ac3 (2 ch) | 1.400000 | audio only |
| `ts_h264_aac_resend.ts` | h264, aac | 1.400000 | `-mpegts_flags resend_headers`. **Byte-identical** to the same encode without the flag (`cmp`), also with `-pat_period 10` and 2 s of `-g 5`: the reference muxer gives the same bytes here, so this file does not show the flag's effect |
| `ts_h264_aac_offset10.ts` | h264, aac | 11.378667 | `-output_ts_offset 10` |
| `ts_two_programs.ts` | two programs, each h264 + aac (`-program program_num=1:st=0:st=1 -program program_num=2:st=2:st=3`) | 1.400000 | `nb_programs` 2 |

The existing TS fixtures are not repeated; `ts_h264_aac_resend.ts` and `ts_h264_aac_offset10.ts` are H.264+AAC
like `h264_aac.ts`, but made with the flag and the offset.

## audio-only HLS copy fixtures (Opus, 2026-10-30)

Made by the reference (jellyfin-ffmpeg 8.1.3-1) from a script (`FIXTURES`), each from
`-f lavfi -i sine=frequency=440:sample_rate=48000:duration=<d>`, mono; goldens `corpus/golden/fixtures-hls-audio/`.

| File | Bytes | Made with |
|------|-------|-----------|
| `audio_only_aac.m4a` | 16837 | duration 5, `-c:a aac -b:a 24k` |
| `audio_only_ac3.mp4` | 18782 | duration 4.5, `-c:a ac3 -b:a 32k` (the edit list starts 256 samples into the first frame) |
| `audio_only_eac3.mp4` | 18784 | duration 4.5, `-c:a eac3 -b:a 32k` |
| `audio_only_opus.mp4` | 12676 | duration 5, `-c:a libopus -b:a 16k` |
| `audio_only_aac44.m4a` | 25582 | `sample_rate=44100:duration=4.01`, `-c:a aac -ac 2 -b:a 48k` (the last 2 s segment is one short frame) |
| `audio_only_aac44_cover.m4a` | 27776 | the same with `-i cover.jpg` (a 64×64 `testsrc2` frame) `-map 0 -map 1 -c:v copy -disposition:v attached_pic` |
| `audio_only_aac44_edit_end.m4a` | 3493 | `sine=frequency=500:sample_rate=44100:duration=30` and `testsrc2=size=64x64:duration=1`, `-map 0 -map 1 -c:a aac -c:v mjpeg -frames:v 1 -disposition:v attached_pic`: two audio frames, the edit list ends inside the second |

## A3: MPEG-TS demuxer step 2 (Opus in TS, PMT version change, 2026-10-31)

Made by a script with the reference build (jellyfin-ffmpeg 8.1.3-1), `testsrc2` 64x64 at 10 fps.

| File | Size | Made with |
|---|---|---|
| `ts_h264_opus.ts` | 14476 | 0.6 s, `-c:v libx264 -bf 0 -c:a libopus -b:a 32k` (sine 48 kHz): the Opus PES carry control headers; the reference's `-map 0:a -c copy -f data` output has md5 `f815fbecba2ab47a35058dd5be03a2b9` (2736 bytes) |
| `ts_pmt_version_change.ts` | 25944 | two 0.5 s files joined with `cat`: H.264 + AAC with `-tables_version 0`, then H.264 + two AAC (PID 0x102 new) with `-tables_version 1 -output_ts_offset 1` |
