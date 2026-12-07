<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Tiny HLS goldens

Direct-stream HLS remux (Jellyfin's skeleton, MENG-R1-R1.3.md §6: video and audio copy, fMP4 segments, `-hls_time 6`) of the
tiny fixtures, made with the reference build (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`). Each folder has the playlist
`index.m3u8`; the packet list is `corpus/golden/fixtures-hls/<name>/packets.json` (a JSON file, so it sits in the golden folder,
which the header check exempts). Each folder also holds the reference `init.mp4` and `seg0.mp4` (1.3 KB and 2.7 KB, made from our own synthetic fixtures with the command below as the expected output of the fMP4 writers).

Folders: `h264_aac_mp4/` (from `h264_aac.mp4`), `h264_aac_mkv/` (from `h264_aac.mkv`), `h264_aac_fmp4/` (from `h264_aac_fmp4.mp4`).
K08 adds `mp4_bframes_mp4/` (from `mp4_bframes.mp4`), `mp4_editlist_mp4/` (from `mp4_editlist.mp4`), `mov_qt_mov/`
(from `mov_qt.mov`) and `mkv_multi_mkv/` (from `mkv_multi.mkv`, the first audio track `eng` only: `-map 0:a:0`). Same
command, same playlist layout. Their packet lists are in `corpus/golden/fixtures-hls/<folder>/packets.json`. Each has
5 packets (2 video, 3 audio), like the others. The other tiny fixtures (MPEG-TS, WebM, RIFF, Ogg, FLV) are in the section below.

Command (in the work folder): `ffmpeg -nostdin -y -v error -i <fixture> -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename seg%d.mp4 -hls_segment_options movflags=+frag_discont+skip_sidx -start_number 0 -hls_playlist_type vod -hls_list_size 0 index.m3u8`

Each playlist is one segment (0.2 s of media). Each packet list holds the packets of the init and segment concatenated, 5 packets
per file (2 video and 3 audio).

## the other tiny fixtures and the reference's refusals

Same command as above (the README command, `-v error`, `-start_number 0`), run with the reference build
(`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`, `ffmpeg version 8.1.3-Jellyfin`) on every tiny fixture under `fixtures/`
(MP4, MOV, MKV, WebM, TS, `riff/`, `ogg/`, `flv/`) that had no HLS golden. Run by `python3 -I hls_reference.py`
(the input is the fixture's absolute path; segments and init files go to the git-ignored `out/<name>/`).

Each golden folder under `corpus/golden/fixtures-hls/<name>/` holds `result.json` (the input, the command, the exit code,
the last stderr line; for a success also the segment and packet counts). A success also holds `index.m3u8` (the playlist)
and `packets.json` (the packets of the init and segment concatenated, as the existing goldens). Segments are not
committed, as in `corpus/golden/`.

| Input | Golden folder | Exit | Segments | Packets | Last stderr line (refusals) |
|---|---|---|---|---|---|
| `flv/flv_audio_only.flv` | `flv_audio_only_flv/` | 234 | — | — | `Error opening output files: Invalid argument` |
| `flv/flv_h264_aac.flv` | `flv_h264_aac_flv/` | 0 | 1 | 5 | |
| `flv/flv_keyframe_index.flv` | `flv_keyframe_index_flv/` | 0 | 1 | 5 | |
| `h264_aac.ts` | `h264_aac_ts/` | 255 | — | — | `Error writing trailer: Operation not permitted` |
| `ogg/ogg_flac.ogg` | `ogg_flac_ogg/` | 234 | — | — | `Error opening output files: Invalid argument` |
| `ogg/ogg_opus.ogg` | `ogg_opus_ogg/` | 234 | — | — | `Error opening output files: Invalid argument` |
| `ogg/ogg_theora.ogg` | `ogg_theora_ogg/` | 234 | — | — | `Error opening output files: Invalid argument` |
| `ogg/ogg_vorbis.ogg` | `ogg_vorbis_ogg/` | 234 | — | — | `Error opening output files: Invalid argument` |
| `riff/avi_mpeg4_mp3.avi` | `avi_mpeg4_mp3_avi/` | 234 | — | — | `Could not write header (incorrect codec parameters ?): Invalid argument` |
| `riff/wav_51_extensible.wav` | `wav_51_extensible_wav/` | 234 | — | — | `Error opening output files: Invalid argument` |
| `riff/wav_pcm_f32le.wav` | `wav_pcm_f32le_wav/` | 234 | — | — | `Error opening output files: Invalid argument` |
| `riff/wav_pcm_s16le.wav` | `wav_pcm_s16le_wav/` | 234 | — | — | `Error opening output files: Invalid argument` |
| `ts_h264_ac3.ts` | `ts_h264_ac3_ts/` | 0 | 1 | 7 | |
| `ts_hevc_aac.ts` | `ts_hevc_aac_ts/` | 255 | — | — | `Error writing trailer: Operation not permitted` |
| `vp9_opus.webm` | `vp9_opus_webm/` | 0 | 1 | 13 | |

Exit 234 is `-22` (`AVERROR(EINVAL)`) as the shell shows it. For the 234 rows the first stderr line is
`Stream map '' matches no streams.` (the `-map 0:v:0` or `-map 0:a:0` of an input without that stream) or, for
`avi_mpeg4_mp3.avi`, `muxing mp3 at 8000hz is not standard`. The two 255 TS rows say
`Malformed AAC bitstream detected: use the audio bitstream filter 'aac_adtstoasc'` first. Adding
`-bsf:a aac_adtstoasc` to the command makes `h264_aac.ts` mux (checked once, not stored: exit 0).
Jellyfin adds that filter for AAC from TS (R1.3 §6), so these two refusals are a gap in this command, not the
expected fallback case.

## Matroska with reordering, 44.1 kHz audio and three segments

`h264_aac_bf_44k_mkv_hls1/` (from `h264_aac_bf_44k.mkv`, 24 KB, made by `ffmpeg -f lavfi -i testsrc2=size=128x72:rate=25:duration=3 -f lavfi -i sine=frequency=440:sample_rate=44100:duration=3 -c:v libx264 -bf 2 -g 25 -crf 40 -c:a aac -b:a 24k -ac 1 -metadata:s:a:0 language=eng`) with the README command and `-hls_time 1`: three segments, the audio times jittering by whole milliseconds in the file. Init segment, three segments and playlist.
