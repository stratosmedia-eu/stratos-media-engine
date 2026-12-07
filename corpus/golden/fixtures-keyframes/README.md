<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->
# Keyframes of the tiny fixtures

Keyframe probe (MENG-R1-R1.3.md §5.2 arguments, reference build) of the five tiny fixtures in crates/sme-media/tests/fixtures/. One JSON per fixture here (`<file>.keyframes.json`), not next to the media, because JSON under the fixtures folder fails the header check (corpus/golden is exempt). Each has format and stream duration, the count of video packets (2 for every fixture: 0.2 s at 10 fps) and the keyframe pts_time (one keyframe at the first packet; the MPEG-TS fixture starts at 1.528 s, the MPEG-TS input timestamp).

## K07: the K04–K06 fixtures (DAY K07)

Six more files, same probe (`ffprobe` arguments of `scripts/corpus/golden.py`, `KEYFRAME_ARGS`) and same fields, card K07:
`mp4_bframes.mp4`, `mp4_editlist.mp4`, `mov_qt.mov`, `mkv_multi.mkv`, `ts_h264_ac3.ts`, `ts_hevc_aac.ts`. Each has two
video packets. Keyframe pts_time: 0.000000 for the B-frame, QuickTime and Matroska files; 0.128027 for the edit-list file
(made by `-ss 0.1` with `-c copy`, the first keyframe is shown at the edit's media time, as the reference ffprobe prints it);
1.408000 for the AC-3 TS and 1.528000 for the HEVC TS (the MPEG-TS input timestamps).

## K21: the RIFF, Ogg and FLV fixtures (DAY K21)

Eleven files with the same arguments (`KEYFRAME_ARGS`), card K21. Video files: `avi_mpeg4_mp3.avi` (2 video packets, key at
0.000000), `ogg_theora.ogg` (2, key at 0.000000), `flv_h264_aac.flv` and `flv_keyframe_index.flv` (2, key at 0.128000).
Audio-only files (`wav_*`, `wav_51_extensible.wav`, `ogg_opus.ogg`, `ogg_vorbis.ogg`, `ogg_flac.ogg`, `flv_audio_only.flv`)
have no video stream: the list is empty by the golden's definition. Packet lists of the same files are in
`corpus/golden/fixtures-packets/`.
