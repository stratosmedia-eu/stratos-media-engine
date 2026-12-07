<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# ffprobe goldens for the tiny fixtures

Output of the reference build's (jellyfin-ffmpeg 8.1.3-1) `ffprobe -v warning -threads 1 -print_format json -show_streams
-show_chapters -show_format -i <file name>`, run in the fixture's folder, re-indented to two spaces (`scripts/corpus/golden.py`,
`make_probe`). They were written by a spike script. Every fixture of `crates/sme-media/tests/fixtures/` that
had no golden and that the reference reads is here; the ones it refuses are listed at the end.

- `ac3_51.ac3.json`: `crates/sme-media/tests/fixtures/ac3/ac3_51.ac3` (reference exit 0)
- `ac3_mono.ac3.json`: `crates/sme-media/tests/fixtures/ac3/ac3_mono.ac3` (reference exit 0)
- `avi_audio_pcm.avi.json`: `crates/sme-media/tests/fixtures/riff/avi_audio_pcm.avi` (reference exit 0; audio only)
- `avi_h264_aac.avi.json`: `crates/sme-media/tests/fixtures/riff/avi_h264_aac.avi` (reference exit 0)
- `avi_mjpeg_pcm.avi.json`: `crates/sme-media/tests/fixtures/riff/avi_mjpeg_pcm.avi` (reference exit 0)
- `avi_mpeg4_bframes.avi.json`: `crates/sme-media/tests/fixtures/riff/avi_mpeg4_bframes.avi` (reference exit 0; seven B-frames, no audio)
- `avi_mpeg4_mp3.avi.json`: `crates/sme-media/tests/fixtures/riff/avi_mpeg4_mp3.avi` (reference exit 0)
- `avi_mpeg4_odd_rate.avi.json`: `crates/sme-media/tests/fixtures/riff/avi_mpeg4_odd_rate.avi` (reference exit 0; 30000/1001 with `-video_track_timescale 30000`)
- `avi_mpeg4_pcm.avi.json`: `crates/sme-media/tests/fixtures/riff/avi_mpeg4_pcm.avi` (reference exit 0)
- `eac3_51.eac3.json`: `crates/sme-media/tests/fixtures/ac3/eac3_51.eac3` (reference exit 0)
- `eac3_mono.eac3.json`: `crates/sme-media/tests/fixtures/ac3/eac3_mono.eac3` (reference exit 0)
- `flv_audio_only.flv.json`: `crates/sme-media/tests/fixtures/flv/flv_audio_only.flv` (reference exit 0)
- `flv_h264_aac.flv.json`: `crates/sme-media/tests/fixtures/flv/flv_h264_aac.flv` (reference exit 0)
- `flv_keyframe_index.flv.json`: `crates/sme-media/tests/fixtures/flv/flv_keyframe_index.flv` (reference exit 0)
- `h264_aac.ts.json`: `crates/sme-media/tests/fixtures/h264_aac.ts` (reference exit 0)
- `h264_aac_ebml_len_zero.mkv.json`: `crates/sme-media/tests/fixtures/hostile/h264_aac_ebml_len_zero.mkv` (reference exit 0)
- `h264_aac_fmp4_no_ftyp.mp4.json`: `crates/sme-media/tests/fixtures/hostile/h264_aac_fmp4_no_ftyp.mp4` (reference exit 0)
- `h264_aac_chromaloc6.mp4.json`: `crates/sme-media/tests/fixtures/h264_aac_chromaloc6.mp4` (reference exit 0; raw ffprobe output with four spaces as for `h264_aac.mp4`, which the probe parity test compares byte for byte)
- `h264_aac_gop.mp4.json`: `crates/sme-media/tests/fixtures/h264_aac_gop.mp4` (reference exit 0)
- `h264_aac_moov_len_huge.mp4.json`: `crates/sme-media/tests/fixtures/hostile/h264_aac_moov_len_huge.mp4` (reference exit 0)
- `h264_aac_moov_twice.mp4.json`: `crates/sme-media/tests/fixtures/hostile/h264_aac_moov_twice.mp4` (reference exit 0)
- `h264_aac_trunc_half.mkv.json`: `crates/sme-media/tests/fixtures/hostile/h264_aac_trunc_half.mkv` (reference exit 0)
- `h264_aac_trunc_half.ts.json`: `crates/sme-media/tests/fixtures/hostile/h264_aac_trunc_half.ts` (reference exit 0)
- `h264_dts.mkv.json`: `crates/sme-media/tests/fixtures/h264_dts.mkv` (reference exit 0)
- `h264_truehd.mkv.json`: `crates/sme-media/tests/fixtures/h264_truehd.mkv` (reference exit 0)
- `hevc_aac.mp4.json`: `crates/sme-media/tests/fixtures/mp4/hevc_aac.mp4` (reference exit 0)
- `mjpeg_aac.mkv.json`: `crates/sme-media/tests/fixtures/mjpeg_aac.mkv` (reference exit 0)
- `mjpeg_aac.mov.json`: `crates/sme-media/tests/fixtures/mjpeg_aac.mov` (reference exit 0)
- `mjpeg_aac.mp4.json`: `crates/sme-media/tests/fixtures/mjpeg_aac.mp4` (reference exit 0)
- `mp3_stereo.mp3.json`: `crates/sme-media/tests/fixtures/mp3/mp3_stereo.mp3` (reference exit 0)
- `mpeg2_aac.mkv.json`: `crates/sme-media/tests/fixtures/mpeg2_aac.mkv` (reference exit 0)
- `mpeg2_aac.ts.json`: `crates/sme-media/tests/fixtures/mpeg2_aac.ts` (reference exit 0)
- `ogg_flac.ogg.json`: `crates/sme-media/tests/fixtures/ogg/ogg_flac.ogg` (reference exit 0)
- `ogg_opus.ogg.json`: `crates/sme-media/tests/fixtures/ogg/ogg_opus.ogg` (reference exit 0)
- `ogg_theora.ogg.json`: `crates/sme-media/tests/fixtures/ogg/ogg_theora.ogg` (reference exit 0)
- `ogg_vorbis.ogg.json`: `crates/sme-media/tests/fixtures/ogg/ogg_vorbis.ogg` (reference exit 0)
- `ts_h264_ac3.ts.json`: `crates/sme-media/tests/fixtures/ts_h264_ac3.ts` (reference exit 0)
- `ts_hevc_aac.ts.json`: `crates/sme-media/tests/fixtures/ts_hevc_aac.ts` (reference exit 0)
- `vp9_opus_flips20.webm.json`: `crates/sme-media/tests/fixtures/hostile/vp9_opus_flips20.webm` (reference exit 0)
- `wav_51_extensible.wav.json`: `crates/sme-media/tests/fixtures/riff/wav_51_extensible.wav` (reference exit 0)
- `wav_pcm_f32le.wav.json`: `crates/sme-media/tests/fixtures/riff/wav_pcm_f32le.wav` (reference exit 0)
- `wav_pcm_s16le.wav.json`: `crates/sme-media/tests/fixtures/riff/wav_pcm_s16le.wav` (reference exit 0)
- `t78_flac_mono_44k16.mp4.json`: `crates/sme-media/tests/fixtures/mp4/t78_flac_mono_44k16.mp4` (reference exit 0)
- `t78_flac_st_48k24.mp4.json`: `crates/sme-media/tests/fixtures/mp4/t78_flac_st_48k24.mp4` (reference exit 0)
- `t78_flac_51_48k16.mp4.json`: `crates/sme-media/tests/fixtures/mp4/t78_flac_51_48k16.mp4` (reference exit 0)
- `t78_alac_st_44k16.m4a.json`: `crates/sme-media/tests/fixtures/mp4/t78_alac_st_44k16.m4a` (reference exit 0)
- `t78_alac_51_48k24.mp4.json`: `crates/sme-media/tests/fixtures/mp4/t78_alac_51_48k24.mp4` (reference exit 0)
- `t78_alac_71_48k16.m4a.json`: `crates/sme-media/tests/fixtures/mp4/t78_alac_71_48k16.m4a` (reference exit 0)
- `t78_h264_flac.mp4.json`: `crates/sme-media/tests/fixtures/mp4/t78_h264_flac.mp4` (reference exit 0)
- `t78_h264_alac.mp4.json`: `crates/sme-media/tests/fixtures/mp4/t78_h264_alac.mp4` (reference exit 0)

Not written (the reference refuses them, exit 1; their bytes are the hostile cases the parsers must refuse, not goldens):
`hostile/h264_aac_trunc16.mp4` (no `moov`); the HLS media segments (`hls/*/seg*.mp4`: fragments without a `moov`, they
need their `init.mp4`), and the playlists (`hls/playlists/*.m3u8`: not media). Text files (subtitles, `.ebml.txt` and
`.boxes.txt` dumps) are not media files and are not listed here.

Also: `h264_aac_bf_44k.mkv.json` and `h264_aac_srt.mkv.json` (the fixtures are in `crates/sme-media/tests/fixtures/`; the
second was made with `ffmpeg -f lavfi -i testsrc2=size=64x36:rate=25:duration=0.2 -f lavfi -i sine=frequency=440:sample_rate=8000:duration=0.3 -i s.srt -c:v libx264 -bf 2 -c:a aac -c:s srt -metadata:s:s:0 language=eng -disposition:s:0 forced`,
`s.srt` holding two cues). Same ffprobe command as above.

Added later:
- `h264_ac3.mp4.json`: `crates/sme-media/tests/fixtures/h264_ac3.mp4` (V01 command, reference exit 0)
- `h264_eac3.mp4.json`: `crates/sme-media/tests/fixtures/h264_eac3.mp4` (V01 command)
- `h264_opus.mp4.json`: `crates/sme-media/tests/fixtures/h264_opus.mp4` (V01 command)
- `h264_ac3.mkv.json`: `crates/sme-media/tests/fixtures/h264_ac3.mkv` (V01 command)
- `h264_eac3.mkv.json`: `crates/sme-media/tests/fixtures/h264_eac3.mkv` (V01 command)
- `h264_opus.mkv.json`: `crates/sme-media/tests/fixtures/h264_opus.mkv` (V01 command)
Also: `hevc_aac_probe.mp4.json`, `hevc_main10_crop.mp4.json`, `hevc_yuvj420p.mp4.json`. The fixtures (`crates/sme-media/tests/fixtures/`) were
made with the reference build: `hevc_aac_probe.mp4`: `ffmpeg -f lavfi -i testsrc2=size=64x64:rate=5 -f lavfi -i sine=frequency=440:sample_rate=8000 -t 1 -c:v libx265 -preset ultrafast -x265-params log-level=error:keyint=5:vui-timing-info=0:colorprim=bt709:transfer=bt709:colormatrix=bt709:range=limited -pix_fmt yuv420p -tag:v hvc1 -c:a aac -movflags +faststart`;
`hevc_main10_crop.mp4`: `-i testsrc2=size=64x64:rate=5 -t 1 -c:v libx265 -preset ultrafast -vf crop=62:60:0:0 -pix_fmt yuv420p10le -x265-params log-level=error:range=full:colorprim=bt2020:transfer=smpte2084:colormatrix=bt2020nc:vui-timing-info=0 -tag:v hvc1 -an`;
`hevc_yuvj420p.mp4`: the same source with `-x265-params log-level=error:range=full:vui-timing-info=0 -tag:v hvc1 -an`.
Also: `h264_only_n4.mkv.json` and `h264_later_n4.mkv.json` (fixtures in `crates/sme-media/tests/fixtures/`, made
by `scripts/ci/sweep-mkv-duration.py` as `video_only_n4.mkv` and `video_later_n4.mkv`; the commands are in the fixture
README). Same ffprobe command as above.

Added later: the seven MKV fixtures (10-bit and 23.976 HEVC, and
frame-rate H.264 + AAC) in `crates/sme-media/tests/fixtures/` (`hevc10_aac.mkv`, `hevc_aac_2997.mkv`,
`h264_aac_fps23976.mkv`, `h264_aac_fps24.mkv`, `h264_aac_fps2997.mkv`, `h264_aac_fps30.mkv`, `h264_aac_fps60.mkv`). The goldens come from the pinned reference (`tools/reference/jellyfin-ffmpeg-8.1.3-1/ffprobe`,
8.1.3-Jellyfin), with the V01 command above, run in the fixture folder. Exit 0 for all seven.

Added later, V01 command:
- `opus_51.mkv.json`: `crates/sme-media/tests/fixtures/opus_51.mkv` (reference exit 0)
- `opus_noedit.mp4.json`: `crates/sme-media/tests/fixtures/opus_noedit.mp4` (reference exit 0)

- `h264_ac3_51.mp4.json`, `h264_ac3_51.mkv.json`, `h264_eac3_51.mp4.json`, `h264_eac3_51.mkv.json`,
  `h264_ac3_51_mix.mp4.json` and `h264_ac3_51_mix.mkv.json` (6-channel AC-3 and E-AC-3, with and without mixing metadata);
  made by a spike script, the V01 command as above. Notes in `crates/sme-media/tests/fixtures/README.md`.

Added later:
- `av1_main_8bit_420.mp4.json`: `crates/sme-media/tests/fixtures/av1/av1_main_8bit_420.mp4` (reference exit 0)
- `vp9_profile0_8bit_420.mp4.json`: `crates/sme-media/tests/fixtures/vp9/vp9_profile0_8bit_420.mp4` (reference exit 0)
- `hevc_master_display_clli.mp4.json`: `crates/sme-media/tests/fixtures/hdr/hevc_master_display_clli.mp4` (reference exit 0)
- `stereo.mov.json`: `crates/sme-media/tests/fixtures/chan/stereo.mov` (reference exit 0)
- `surround51.mov.json`: `crates/sme-media/tests/fixtures/chan/surround51.mov` (reference exit 0)
- `mp3_mono_22050.mp3.json`: `crates/sme-media/tests/fixtures/mp3/mp3_mono_22050.mp3` (reference exit 0)
- `aac_stereo_44k.aac.json`: `crates/sme-media/tests/fixtures/adts/aac_stereo_44k.aac` (reference exit 0)
- `id3v2_3.mp3.json`: `crates/sme-media/tests/fixtures/id3v2_3.mp3` (reference exit 0)
- `id3v2_4.mp3.json`: `crates/sme-media/tests/fixtures/id3v2_4.mp3` (reference exit 0)
- `id3v2_4_footer.mp3.json`: `crates/sme-media/tests/fixtures/mp3/id3v2_4_footer.mp3` (reference exit 0; v2.4 footer)
- `h264_mp3.mp4.json`: `crates/sme-media/tests/fixtures/h264_mp3.mp4` (reference exit 0)
- `h264_two_audio_aac.mp4.json`: `crates/sme-media/tests/fixtures/h264_two_audio_aac.mp4` (reference exit 0)
Refused files: none (all 11 target fixtures parsed successfully by the reference with exit code 0).

Added later:
- `av1_bt709_full.mp4.json`: `crates/sme-media/tests/fixtures/av1/av1_bt709_full.mp4` (reference exit 0)
- `av1_pq_nocolr.mp4.json`: `crates/sme-media/tests/fixtures/av1/av1_pq_nocolr.mp4` (reference exit 0)
- `vp9_bt709_full.mp4.json`: `crates/sme-media/tests/fixtures/vp9/vp9_bt709_full.mp4` (reference exit 0)
- `vp9_pq10.mp4.json`: `crates/sme-media/tests/fixtures/vp9/vp9_pq10.mp4` (reference exit 0)
- `h264_dts_51.mkv.json`: `crates/sme-media/tests/fixtures/h264_dts_51.mkv` (reference exit 0)
- `h264_truehd_51.mkv.json`: `crates/sme-media/tests/fixtures/h264_truehd_51.mkv` (reference exit 0)
- `flac_mono_44k_16.mp4.json`: `crates/sme-media/tests/fixtures/mp4/flac_mono_44k_16.mp4` (reference exit 0)
- `flac_stereo_48k_24.mp4.json`: `crates/sme-media/tests/fixtures/mp4/flac_stereo_48k_24.mp4` (reference exit 0)
- `alac_stereo_44k_16.m4a.json`: `crates/sme-media/tests/fixtures/mp4/alac_stereo_44k_16.m4a` (reference exit 0)
- `alac_51_48k_24.mp4.json`: `crates/sme-media/tests/fixtures/mp4/alac_51_48k_24.mp4` (reference exit 0)
- `hevc10_hdr10_mastering.mkv.json`: `crates/sme-media/tests/fixtures/hdr/hevc10_hdr10_mastering.mkv` (reference exit 0)
- `mp3_vbr_lame_stereo.mp3.json`: `crates/sme-media/tests/fixtures/mp3/mp3_vbr_lame_stereo.mp3` (reference exit 0)
- `flac_png_cover.flac.json`: `crates/sme-media/tests/fixtures/flac/flac_png_cover.flac` (reference exit 0)
- `mp3_id3v1.mp3.json`: `crates/sme-media/tests/fixtures/mp3/mp3_id3v1.mp3` (reference exit 0)
- `h264_aac_covr_jpeg422.mp4.json`, `h264_aac_covr_jpeg444.mp4.json`: `crates/sme-media/tests/fixtures/` (reference exit 0)
- `pcm_s24le_stereo_48k.mov.json`: `crates/sme-media/tests/fixtures/mov/pcm_s24le_stereo_48k.mov` (reference exit 0)
- `pcm_s32le_mono_44k.mov.json`: `crates/sme-media/tests/fixtures/mov/pcm_s32le_mono_44k.mov` (reference exit 0)
- `pcm_f32le_stereo_44k.mov.json`: `crates/sme-media/tests/fixtures/mov/pcm_f32le_stereo_44k.mov` (reference exit 0)
- `pcm_u8_mono_8k.mov.json`: `crates/sme-media/tests/fixtures/mov/pcm_u8_mono_8k.mov` (reference exit 0)
- `mpeg2_ac3.vob.json`: `crates/sme-media/tests/fixtures/ps/mpeg2_ac3.vob` (reference exit 0)
- `mpeg1_mp2.mpg.json`: `crates/sme-media/tests/fixtures/ps/mpeg1_mp2.mpg` (reference exit 0)
- `mp3_id3v23_png_cover.mp3.json`: `crates/sme-media/tests/fixtures/mp3/mp3_id3v23_png_cover.mp3` (reference exit 0)
- `mp3_id3v23_genre_rock.mp3.json`, `mp3_id3v23_genre_numeric.mp3.json`: `crates/sme-media/tests/fixtures/mp3/` (reference exit 0)
- `mp3_id3v24_genre_rock.mp3.json`, `mp3_id3v24_genre_numeric.mp3.json`: `crates/sme-media/tests/fixtures/mp3/` (reference exit 0)

Added later (Matroska colour and HDR): `colour_h264_hdr10.mkv.json`, `colour_hevc10_hdr10.mkv.json`, `colour_hevc10_cll_only.mkv.json`, `colour_hevc10_mastering_only.mkv.json`, `colour_hevc10_odd_floats.mkv.json`, `colour_hevc10_no_primaries.mkv.json`, `colour_h264_container_differs.mkv.json`, `colour_hevc10_container_differs.mkv.json`, `colour_h264_siting.mkv.json`, `colour_hevc_siting.mkv.json`, `colour_h264_full_range.mkv.json`, `colour_hevc_full_range.mkv.json`, `colour_hevc_pyramid_aac.mkv.json`: `crates/sme-media/tests/fixtures/hdr/<same name>` (reference exit 0).

Added later (full-range pixel formats in MP4/MOV): `range_h264_vui_full.mp4.json`, `range_h264_colr_full.mp4.json`, `range_h264_colr_full_vui_limited.mp4.json`, `range_h264_colr_limited_vui_full.mp4.json`, `range_h264_422_full.mp4.json`, `range_h264_444_full.mp4.json`, `range_h264_10bit_full.mp4.json`, `range_h264_full.mov.json`, `range_hevc_full.mp4.json`, `range_hevc_colr_limited_vui_full.mp4.json`: `crates/sme-media/tests/fixtures/mp4/<same name>` (reference exit 0).

Added later: `hevc_hvc1_hvcc_vps_typed_sps.mp4.json`, `hevc_hvc1_hvcc_sps_typed_vps.mp4.json`, `hevc_hvc1_hvcc_swapped.mp4.json`: `crates/sme-media/tests/fixtures/mp4/<same name>` (reference exit 0).

Added later: `flac_stereo_48k_16.flac.json`, `flac_stereo_48k_24.flac.json`, `flac_tags_cover.flac.json` (`crates/sme-media/tests/fixtures/flac/`), `ogg_vorbis_st_48k.ogg.json`, `ogg_opus_st_48k.ogg.json`, `ogg_opus_51.ogg.json`, `ogg_flac_st_48k24.ogg.json`, `ogg_chained_opus.ogg.json` (`crates/sme-media/tests/fixtures/ogg/`). The chained file's probe shows one stream (the reference's choice; the second stream is decoded, not listed).

Added later: `dts_st_48k.mkv.json`, `dts_51_48k.mkv.json`, `dts_st_48k.dts.json`, `dts_51_48k.dts.json` (`crates/sme-media/tests/fixtures/dts/`), `truehd_st_48k.mkv.json`, `truehd_51_48k.mkv.json`, `truehd_51_48k.thd.json` (`crates/sme-media/tests/fixtures/truehd/`). Refused by the reference's probe, no golden: `truehd/truehd_st_48k.thd` (exit 1; read only with `-f truehd`).

Added later: `flv_pipe_meta_duration0.flv.json`, `flv_meta_no_duration.flv.json` (`crates/sme-media/tests/fixtures/flv/`), `aac_mono_48k.aac.json`, `aac_51_48k.aac.json` (`adts/`), `wav_pcm_s24le.wav.json` (`riff/`). The E-AC-3 7.1 case was refused by the encoder and has no file.

Added later: `avi_mpeg4_aspect169.avi.json` (`crates/sme-media/tests/fixtures/riff/avi_mpeg4_aspect169.avi`, reference exit 0).

Added later: `aiff_s16be_st_48k.aiff.json`, `aiff_s24be_mono_48k.aiff.json`, `aifc_s16le_st_48k.aifc.json` (`crates/sme-media/tests/fixtures/aiff/`), `wavpack_st_16.wv.json`, `wavpack_st_24.wv.json`, `wavpack_51_16.wv.json`, `wavpack_51_24.wv.json` (`wavpack/`), `wma_v2_st_48k.wma.json`, `wmv2_wma2_st_48k.wmv.json` (`asf/`). Refused by the reference (no file, no golden): APE and VC-1.

TS-01 (2026-11-19, reference build jellyfin-ffmpeg 8.1.3-2, same command): `ac3_st_192k.ac3`, `ac3_51_640k.ac3`,
`ac3_quad.ac3`, `ac3_21.ac3`, `ac3_30.ac3`, `eac3_st_192k.eac3`, `ts01_ac3_mono32k_3s.ac3`, `ts01_ac3_mono32k_cut.ac3`,
`ts01_eac3_mono32k_3s.eac3` (all `crates/sme-media/tests/fixtures/ac3/`, reference exit 0).
