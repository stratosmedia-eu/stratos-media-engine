<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Upstream provenance

Every file in this repository that is ported or adapted from upstream code has one row here (see the licence
rules in CONTRIBUTING.md). The header check (`scripts/ci/check-headers.py`) fails when a row and the
file's `Derived from:` lines disagree, or when the commit is not the pin in `upstream/README.md`.

Columns: our file · upstream folder (`upstream/<folder>`) · source paths (backticks; `a/{B,C}.c` allowed) · commit · licence of the source file(s).

| Our file | Upstream | Source path(s) | Commit | Licence |
|----------|----------|----------------|--------|---------|
| `crates/sme-media/src/remux/wav.rs` | upstream/ffmpeg | `libavformat/{wavenc,riffenc,mux}.c` (PCM RIFF/WAVE header, encoder identification and trailer sizes) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/remux/wav_cut.rs` | upstream/ffmpeg | `libavfilter/trim.c`, `fftools/ffmpeg_enc.c` (audio trim and recording time) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/resample.rs` | upstream/ffmpeg | `libswresample/{resample.c,resample_template.c,swresample.c,options.c,audioconvert.c}`, `libavfilter/af_aresample.c` (Kaiser filter, exact rational float resampling and delay-adjusted timestamps) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/concat.rs` | upstream/ffmpeg | `libavformat/concatdec.c` (list grammar and safe filenames), `libavformat/demux.c` (format bit-rate estimate), `libavutil/avstring.c` (`av_get_token`), `libavutil/parseutils.c` (`av_parse_time`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-cli/src/remux_mode.rs` | upstream/ffmpeg | `libavformat/concatdec.c` (`concat_read_packet` timestamp offset) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-cli/src/concat_input.rs` | upstream/ffmpeg | `libavformat/concatdec.c` (`concat_read_header`, `open_file`, `copy_stream_props`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-cli/src/job_control.rs` | upstream/jellyfin-ffmpeg | `fftools/ffmpeg.c` (`read_key`, `check_keyboard_interaction`, `print_report`), `fftools/ffmpeg_sched.c` (`send_to_mux`, `trailing_dts`), `debian/patches/0028-add-pause-support-for-ffmpeg-cli.patch` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/fwse_header.rs` | upstream/ffmpeg | `libavformat/fwse.c` (`fwse_probe`, `fwse_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/hca_header.rs` | upstream/ffmpeg | `libavformat/hca.c` (`hca_probe`, `hca_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/apac_header.rs` | upstream/ffmpeg | `libavformat/apac.c` (`apac_probe`, `apac_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/bonk_header.rs` | upstream/ffmpeg | `libavformat/bonk.c` (`bonk_probe`, `bonk_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dss_header.rs` | upstream/ffmpeg | `libavformat/dss.c` (`dss_probe`, `dss_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/webvtt.rs` | upstream/ffmpeg | `libavcodec/webvttdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/ass.rs` | upstream/ffmpeg | `libavcodec/{ass_split,webvttenc,srtenc}.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/reencode.rs` | upstream/ffmpeg | `libavformat/webvttenc.c`, `libavformat/srtenc.c`, `libavformat/assenc.c`, `libavformat/matroskadec.c`, `libavcodec/ass.c`, `libavcodec/assdec.c`, `libavcodec/assenc.c`, `libavcodec/htmlsubtitles.c`, `libavcodec/srtdec.c`, `libavcodec/srtenc.c`, `libavcodec/webvttdec.c`, `libavcodec/ass_split.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/charset.rs` | upstream/jellyfin-ffmpeg | `libavformat/subtitles.c` (text BOM detection), `libavcodec/decode.c` (`recode_subtitle` packet boundary) | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/to_srt.rs` | upstream/ffmpeg | `libavformat/srtdec.c`, `libavformat/srtenc.c`, `libavformat/subtitles.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/probe.rs` | upstream/ffmpeg | `libavformat/format.c`, `libavformat/subtitles.h`, `libavformat/assdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/sami.rs` | upstream/ffmpeg | `libavformat/samidec.c`, `libavformat/subtitles.c`, `libavcodec/samidec.c`, `libavcodec/htmlsubtitles.c`, `libavutil/parseutils.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/realtext.rs` | upstream/ffmpeg | `libavformat/realtextdec.c`, `libavformat/subtitles.c`, `libavcodec/realtextdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/scc.rs` | upstream/ffmpeg | `libavformat/sccdec.c`, `libavformat/subtitles.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/html_colors.rs` | upstream/ffmpeg | `libavutil/parseutils.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/bitmap.rs` | upstream/jellyfin-ffmpeg | `libavformat/supenc.c`, `libavcodec/pgssubdec.c`, `libavcodec/dvdsubdec.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/extract.rs` | upstream/ffmpeg | `libavformat/assenc.c`, `libavformat/srtenc.c`, `libavformat/aviobuf.c`, `libavcodec/movtextdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/microdvd.rs` | upstream/ffmpeg | `libavformat/microdvddec.c`, `libavcodec/microdvddec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/subviewer.rs` | upstream/ffmpeg | `libavformat/subviewerdec.c`, `libavformat/subviewer1dec.c`, `libavcodec/subviewerdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/mpl2.rs` | upstream/ffmpeg | `libavformat/mpl2dec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/vplayer.rs` | upstream/ffmpeg | `libavformat/vplayerdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/pjs.rs` | upstream/ffmpeg | `libavformat/pjsdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/lrc.rs` | upstream/ffmpeg | `libavformat/lrcdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/aqtitle.rs` | upstream/ffmpeg | `libavformat/aqtitledec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/stl.rs` | upstream/ffmpeg | `libavformat/stldec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/mpsub.rs` | upstream/ffmpeg | `libavformat/mpsubdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/subtitles/jacosub.rs` | upstream/ffmpeg | `libavformat/jacosubdec.c`, `libavcodec/jacosubdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/remux/mkv_remux.rs` | upstream/ffmpeg | `libavutil/mathematics.c`, `libavformat/movenc.c` (`find_compressor`, Pascal string), `libavformat/matroskadec.c` (seek skipping for discarded tracks) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/hevc_sps.rs` | upstream/ffmpeg | `libavcodec/hevc/{ps,parse}.c`, `libavcodec/h2645_parse.c`, `libavutil/imgutils.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/frame_rate.rs` | upstream/ffmpeg | `libavutil/rational.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/rfps.rs` | upstream/ffmpeg | `libavformat/demux.c` (`get_std_framerate`, `ff_rfps_add_frame`, `ff_rfps_calculate`, `avformat_find_stream_info` average-rate search), `libavformat/mov.c` (`mov_build_index`'s first 99 decode times, `mov_read_header`'s call) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/probe.rs` | upstream/jellyfin-ffmpeg | `libavformat/mov.c` (`mov_read_hdlr` subtitle handlers), `libavformat/isom.c` (`ff_mp4_obj_type` DVD subtitle mapping) | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/tags.rs` | upstream/ffmpeg | `libavformat/mov.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/tag_list.rs` | upstream/ffmpeg | `libavutil/dict.c`, `libavformat/utils.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/matroska/attachments.rs` | upstream/jellyfin-ffmpeg | `libavformat/matroskadec.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/matroska/probe.rs` | upstream/jellyfin-ffmpeg | `libavformat/matroskadec.c`, `libavformat/demux.c`, `libavformat/demux_utils.c`, `libavcodec/pngdec.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/matroska/content_encoding.rs` | upstream/jellyfin-ffmpeg | `libavformat/matroskadec.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/matroska/header_strip.rs` | upstream/ffmpeg | `libavformat/matroskadec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/matroska/colour_hdr.rs` | upstream/ffmpeg | `libavformat/matroskadec.c`, `libavformat/matroska.h`, `libavutil/rational.c`, `libavutil/mastering_display_metadata.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/matroska/block_additions.rs` | upstream/ffmpeg | `libavformat/matroskadec.c`, `libavformat/matroska.h`, `libavformat/dovi_isom.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/matroska/probe_score.rs` | upstream/ffmpeg | `libavformat/matroskadec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/matroska/tags.rs` | upstream/ffmpeg | `libavformat/matroskadec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/mac_language.rs` | upstream/ffmpeg | `libavformat/isom.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mpeg4audio.rs` | upstream/ffmpeg | `libavcodec/mpeg4audio.c`, `libavcodec/mpeg4audio.h`, `libavcodec/mpeg4audio_sample_rates.h`, `libavcodec/profiles.c`, `libavcodec/aac/aacdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/h264_sps.rs` | upstream/ffmpeg | `libavcodec/{h264_ps,h2645_vui,h2645data,h264_parse,h2645_parse,golomb}.c`, `libavcodec/{golomb,get_bits,h2645_parse}.h`, `libavutil/imgutils.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/video_signal.rs` | upstream/ffmpeg | `libavutil/pixdesc.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/codec_long_name.rs` | upstream/ffmpeg | `libavcodec/codec_desc.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/riff/wave_format.rs` | upstream/ffmpeg | `libavformat/riffdec.c`, `libavformat/riff.c`, `libavformat/riff.h`, `libavformat/utils.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/asf_header.rs` | upstream/ffmpeg | `libavformat/asfdec_f.c`, `libavformat/asf_tags.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/adts_probe.rs` | upstream/jellyfin-ffmpeg | `libavformat/aacdec.c`, `libavcodec/aac/aacdec_tab.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/dts_probe.rs` | upstream/jellyfin-ffmpeg | `libavformat/dtsdec.c`, `libavformat/rawdec.c`, `libavformat/options.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/raw_audio_probe.rs` | upstream/jellyfin-ffmpeg | `libavformat/demux.c`, `libavcodec/aac_ac3_parser.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/adts_header.rs` | upstream/ffmpeg | `libavcodec/adts_header.c`, `libavcodec/mpeg4audio_sample_rates.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/aiff_header.rs` | upstream/ffmpeg | `libavformat/aiffdec.c`, `libavformat/aiff.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/aiff_probe.rs` | upstream/ffmpeg | `libavformat/aiffdec.c` (`aiff_probe`, `aiff_read_header`, `get_meta`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ac3_header.rs` | upstream/ffmpeg | `libavcodec/ac3_parser.c`, `libavcodec/ac3_parser_internal.h`, `libavcodec/ac3defs.h`, `libavcodec/ac3tab.c`, `libavcodec/ac3_channel_layout_tab.h`, `libavutil/channel_layout.h`, `libavutil/channel_layout.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/eac3_layout.rs` | upstream/ffmpeg | `libavcodec/ac3dec.c`, `libavcodec/ac3tab.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/remux/mkv_audio.rs` | upstream/ffmpeg | `libavformat/movenc.c` (`mov_write_ac3_tag`, `mov_write_eac3_tag`, `handle_eac3`, `mov_write_dops_tag`, `mov_write_audio_tag`), `libavcodec/ac3_parser.c` (`eac3_parse_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/opus_head.rs` | upstream/ffmpeg | `libavcodec/opus/{parse.c,opus.h}`, `libavcodec/vorbis_data.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mpc8_header.rs` | upstream/ffmpeg | `libavformat/mpc8.c`, `libavformat/aviobuf.c` (`ffio_read_varlen`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/png_ihdr.rs` | upstream/ffmpeg | `libavcodec/pngdec.c`, `libavutil/imgutils.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mpc_header.rs` | upstream/ffmpeg | `libavformat/mpc.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mpeg_audio_header.rs` | upstream/ffmpeg | `libavcodec/mpegaudiodecheader.c`, `libavcodec/mpegaudiodecheader.h`, `libavcodec/mpegaudiotabs.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/nal_split.rs` | upstream/ffmpeg | `libavcodec/h2645_parse.c`, `libavcodec/h2645_parse.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vorbis_header.rs` | upstream/ffmpeg | `libavformat/oggparsevorbis.c`, `libavcodec/vorbis_parser.c` | `1041abdc962f` | MIT and LGPL-2.1-or-later |
| `crates/sme-media/src/vorbis_setup.rs` | upstream/ffmpeg | `libavcodec/vorbis_parser.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mjpeg_sof.rs` | upstream/ffmpeg | `libavcodec/mjpegdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/theora_header.rs` | upstream/ffmpeg | `libavformat/oggparsetheora.c`, `libavcodec/vp3.c`, `libavutil/imgutils.c` | `1041abdc962f` | LGPL-2.1-or-later (MIT notice of oggparsetheora.c kept) |
| `crates/sme-media/src/ogg_page.rs` | upstream/ffmpeg | `libavformat/oggdec.c` (+ `checksum_ok`: `ogg_read_page`'s CRC) | `1041abdc962f` | MIT |
| `crates/sme-media/src/dts_header.rs` | upstream/ffmpeg | `libavcodec/dca.c`, `libavcodec/dca.h`, `libavcodec/dca_core.h`, `libavcodec/dca_syncwords.h`, `libavcodec/dca_sample_rate_tab.h`, `libavcodec/dcadata.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dts_profile.rs` | upstream/ffmpeg | `libavcodec/dca_parser.c`, `libavcodec/dca_core.c`, `libavcodec/dca_syncwords.h`, `libavcodec/profiles.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dts_exss.rs` | upstream/ffmpeg | `libavcodec/dca_exss.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mlp/mod.rs` | upstream/ffmpeg | `libavcodec/mlpdec.c`, `libavcodec/mlp_parse.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mlp/substream.rs` | upstream/ffmpeg | `libavcodec/mlpdec.c`, `libavcodec/mlpdsp.c`, `libavcodec/mlp.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mlp/syntax.rs` | upstream/ffmpeg | `libavcodec/mlp.c`, `libavcodec/mlp_parse.c`, `libavcodec/mlpdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/remux/ac3_transcode/truehd.rs` | upstream/ffmpeg | `libswresample/audioconvert.c` (scalar S32 to float) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mlp_header.rs` | upstream/ffmpeg | `libavcodec/mlp_parse.c`, `libavcodec/mlp_parse.h`, `libavcodec/mlp.c`, `libavcodec/mlpdec.c`, `libavutil/channel_layout.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mpeg2_sequence.rs` | upstream/ffmpeg | `libavcodec/mpeg12dec.c`, `libavcodec/mpeg12data.c`, `libavcodec/mpeg12framerate.c`, `libavcodec/profiles.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/truehd_restart.rs` | upstream/ffmpeg | `libavcodec/mlpdec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/av1_config.rs` | upstream/ffmpeg | `libavformat/av1.c`, `libavcodec/av1_parse.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vp8_frame_header.rs` | upstream/ffmpeg | `libavcodec/vp8_parser.c` (`parse`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vp9_header.rs` | upstream/ffmpeg | `libavcodec/vp9.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vpcc.rs` | upstream/ffmpeg | `libavformat/vpcc.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dovi_config.rs` | upstream/ffmpeg | `libavformat/dovi_isom.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dsf_header.rs` | upstream/ffmpeg | `libavformat/dsfdec.c` (`dsf_probe`, `dsf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dsf_probe.rs` | upstream/ffmpeg | `libavformat/dsfdec.c` (`dsf_probe`, `dsf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/qcp_probe.rs` | upstream/ffmpeg | `libavformat/qcp.c` (`qcp_read_header`, the duration estimate) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vqf_probe.rs` | upstream/ffmpeg | `libavformat/vqf.c` (`vqf_read_header`, the duration estimate) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mpc_probe.rs` | upstream/ffmpeg | `libavformat/mpc.c` (`mpc_read_header`, the duration) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mpc8_probe.rs` | upstream/ffmpeg | `libavformat/mpc8.c` (`mpc8_read_header`, the duration) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ape_probe.rs` | upstream/ffmpeg | `libavformat/ape.c` (`ape_read_header`, the duration and the frame count) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/tak_probe.rs` | upstream/ffmpeg | `libavformat/takdec.c` (`tak_read_header`, the stream duration and parameters) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/brstm_header.rs` | upstream/ffmpeg | `libavformat/brstm.c` (`probe`, `probe_bfstm`, `read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/genh_header.rs` | upstream/ffmpeg | `libavformat/genh.c` (`genh_probe`, `genh_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mca_header.rs` | upstream/ffmpeg | `libavformat/mca.c` (`probe`, `read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ads_header.rs` | upstream/ffmpeg | `libavformat/ads.c` (`ads_probe`, `ads_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/pp_bnk_header.rs` | upstream/ffmpeg | `libavformat/pp_bnk.c` (`pp_bnk_probe`, `pp_bnk_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/xwma_probe.rs` | upstream/ffmpeg | `libavformat/xwma.c` (`xwma_probe`, `xwma_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/voc_probe.rs` | upstream/ffmpeg | `libavformat/voc_dec.c` (`voc_probe`, `voc_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/voc_header.rs` | upstream/ffmpeg | `libavformat/{vocdec,voc_packet,voc}.c` (`voc_probe`, `voc_read_header`, `ff_voc_get_packet`, the codec tags) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/au_header.rs` | upstream/ffmpeg | `libavformat/au.c` (`au_probe`, `au_read_annotation`, `au_read_header`, `codec_au_tags`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mmf_header.rs` | upstream/ffmpeg | `libavformat/mmf.c` (`mmf_probe`, `mmf_read_header`, `mmf_rates`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mmf_probe.rs` | upstream/ffmpeg | `libavformat/mmf.c` (`mmf_probe`, `mmf_read_header`, `mmf_read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/codec2_header.rs` | upstream/ffmpeg | `libavformat/codec2.c` (`codec2_probe`, `codec2_read_header`, the mode helpers), `libavcodec/codec2utils.h` (the extradata layout) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/codec2_probe.rs` | upstream/ffmpeg | `libavformat/codec2.c` (`codec2_probe`, `codec2_read_header`, the frame and block tables) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/pvf_header.rs` | upstream/ffmpeg | `libavformat/pvfdec.c` (`pvf_probe`, `pvf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/pvf_probe.rs` | upstream/ffmpeg | `libavformat/pvfdec.c` (`pvf_probe`, `pvf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/argo_cvg_header.rs` | upstream/ffmpeg | `libavformat/argo_cvg.c` (`argo_cvg_probe`, `argo_cvg_read_checksum`, `argo_cvg_read_header`, known-file table) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/alp_header.rs` | upstream/ffmpeg | `libavformat/alp.c` (`alp_probe`, `alp_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/alp_probe.rs` | upstream/ffmpeg | `libavformat/alp.c` (`alp_probe`, `alp_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/apm_probe.rs` | upstream/ffmpeg | `libavformat/apm.c` (`apm_probe`, `apm_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/apm_header.rs` | upstream/ffmpeg | `libavformat/apm.c` (`apm_probe`, `apm_read_header`, `apm_parse_extradata`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/wsaud_probe.rs` | upstream/ffmpeg | `libavformat/westwood_aud.c` (`wsaud_probe`, `wsaud_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/wsaud_header.rs` | upstream/ffmpeg | `libavformat/westwood_aud.c` (`wsaud_probe`, `wsaud_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/rso_header.rs` | upstream/ffmpeg | `libavformat/rsodec.c` (`rso_read_header`); codec tags `libavformat/rso.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ast_probe.rs` | upstream/ffmpeg | `libavformat/astdec.c` (`ast_probe`, `ast_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ast_header.rs` | upstream/ffmpeg | `libavformat/astdec.c` (`ast_probe`, `ast_read_header`); codec tags `libavformat/ast.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ac3_crc.rs` | upstream/ffmpeg | `libavcodec/aac_ac3_parser.c` (the `av_crc` frame check), `libavcodec/ac3dec.c` (the same check, `AV_CRC_16_ANSI`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ircam_probe.rs` | upstream/ffmpeg | `libavformat/ircamdec.c` (`ircam_probe`, `ircam_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ircam_header.rs` | upstream/ffmpeg | `libavformat/ircamdec.c` (`ircam_probe`, `ircam_read_header`, the magic table), `libavformat/ircam.c` (the codec tags) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/epaf_header.rs` | upstream/ffmpeg | `libavformat/epafdec.c` (`epaf_probe`, `epaf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/epaf_probe.rs` | upstream/ffmpeg | `libavformat/epafdec.c` (`epaf_probe`, `epaf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/qcp_header.rs` | upstream/ffmpeg | `libavformat/qcp.c` (`qcp_probe`, `qcp_read_header`, the codec GUIDs, the rate-map table) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/nist_header.rs` | upstream/ffmpeg | `libavformat/nistspheredec.c` (`nist_probe`, `nist_read_header`), `libavformat/utils.c` (`ff_get_pcm_codec_id`, the signed PCM mapping) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/sox_probe.rs` | upstream/ffmpeg | `libavformat/soxdec.c` (`sox_probe`, `sox_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/sox_header.rs` | upstream/ffmpeg | `libavformat/soxdec.c` (`sox_probe`, `sox_read_header`), `libavformat/sox.h` (`SOX_TAG`, `SOX_FIXED_HDR`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/xa_header.rs` | upstream/ffmpeg | `libavformat/xa.c` (`xa_probe`, `xa_read_header`, the tags) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/xa_probe.rs` | upstream/ffmpeg | `libavformat/xa.c` (`xa_probe`, `xa_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/tak_header.rs` | upstream/ffmpeg | `libavcodec/tak.c` (`ff_tak_check_crc`, `tak_parse_streaminfo`, `avpriv_tak_parse_streaminfo`, `ff_tak_decode_frame_header`, `tak_get_nb_samples`, the channel layout and frame duration tables), `libavcodec/tak.h` (the field widths and constants), `libavformat/takdec.c` (`tak_probe`, `tak_read_header`), `libavutil/crc.c` (`av_crc` for `AV_CRC_24_IEEE`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vqf_header.rs` | upstream/ffmpeg | `libavformat/vqf.c` (`vqf_probe`, `vqf_read_header`, `add_metadata`, `vqf_metadata_conv`, the rate and frame size tables), `libavformat/metadata.c` (`ff_metadata_conv`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/adx_header.rs` | upstream/ffmpeg | `libavformat/adxdec.c` (`adx_probe`, `adx_read_header`), `libavcodec/adxdec.c` (`adx_decode_header`, the header checks) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/sbc_header.rs` | upstream/ffmpeg | `libavcodec/sbc_parser.c` (`sbc_parse_header`, the frame length, the mSBC frame) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/hdr_boxes.rs` | upstream/ffmpeg | `libavformat/mov.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/chan.rs` | upstream/ffmpeg | `libavformat/mov_chan.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/chan_tags.rs` | upstream/ffmpeg | `libavformat/mov_chan.c`, `libavformat/mov_chan.h`, `libavutil/channel_layout.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/dfla.rs` | upstream/ffmpeg | `libavformat/mov.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/ddts.rs` | upstream/ffmpeg | `libavformat/mov.c` (`mov_read_ddts`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/channel_layout.rs` | upstream/ffmpeg | `libavutil/channel_layout.c`, `libavutil/channel_layout.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ts_psi.rs` | upstream/ffmpeg | `libavformat/mpegts.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ts_stream_types.rs` | upstream/ffmpeg | `libavformat/mpegts.c`, `libavformat/mpegts.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ts_descriptors.rs` | upstream/ffmpeg | `libavformat/mpegts.c`, `libavformat/mpegts.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ts_pes.rs` | upstream/ffmpeg | `libavformat/mpegts.c`, `libavformat/mpeg.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ts_demux.rs` | upstream/ffmpeg | `libavformat/mpegts.c`, `libavcodec/opus/parser.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ts_mux.rs` | upstream/ffmpeg | `libavformat/mpegtsenc.c`, `libavcodec/utils.c` (`avpriv_find_start_code`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4toannexb.rs` | upstream/ffmpeg | `libavcodec/bsf/{h264_mp4toannexb,hevc_mp4toannexb}.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/avc_annexb.rs` | upstream/ffmpeg | `libavformat/{avc,nal}.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/flv_tag.rs` | upstream/ffmpeg | `libavformat/{flvdec.c,flv.h}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/flv_probe.rs` | upstream/ffmpeg | `libavformat/flvdec.c` (header, metadata, codecs, timestamp and end duration), `libavformat/demux.c` (stream analysis and timing fields) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/flv_amf.rs` | upstream/ffmpeg | `libavformat/{flvdec.c,flv.h}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/id3v2.rs` | upstream/ffmpeg | `libavformat/id3v2.c`, `libavformat/id3v2.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/id3v1.rs` | upstream/ffmpeg | `libavformat/id3v1.c`, `libavformat/id3v1.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/flac_streaminfo.rs` | upstream/ffmpeg | `libavcodec/flac.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/flac_picture.rs` | upstream/ffmpeg | `libavformat/flac_picture.c`, `libavformat/id3v2.c` (MIME and picture-type tables) (`ff_flac_parse_picture`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/flac_metadata.rs` | upstream/ffmpeg | `libavformat/flacdec.c` (`flac_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ogg_opus.rs` | upstream/ffmpeg | `libavformat/oggparseopus.c` (`opus_header`, `opus_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ogg_flac.rs` | upstream/ffmpeg | `libavformat/oggparseflac.c` (`flac_header`), `libavcodec/flac.c` (`flac_channel_layouts`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/alac_config.rs` | upstream/ffmpeg | `libavformat/mov.c`, `libavcodec/alac.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/caf_header.rs` | upstream/ffmpeg | `libavformat/cafdec.c`, `libavformat/caf.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/caf_probe.rs` | upstream/ffmpeg | `libavformat/cafdec.c` (`probe`, `read_desc_chunk`, `read_kuki_chunk`, `read_pakt_chunk`, `read_info_chunk`, `read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/apetag.rs` | upstream/ffmpeg | `libavformat/apetag.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/wavpack_header.rs` | upstream/ffmpeg | `libavformat/wvdec.c` (`wv_read_block_header`), `libavformat/wv.c` (`ff_wv_parse_header`), `libavformat/wv.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/wavpack_probe.rs` | upstream/ffmpeg | `libavformat/wvdec.c` (`wv_probe`, `wv_read_header`), `libavformat/apetag.c` (`ff_ape_parse_tag`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ape_header.rs` | upstream/ffmpeg | `libavformat/ape.c` (`ape_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/amr_header.rs` | upstream/ffmpeg | `libavformat/amr.c` (`amr_probe`, `amrnb_probe`, `amrwb_probe`, `amr_read_header`, frame-size tables) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/rm_header.rs` | upstream/ffmpeg | `libavformat/rmdec.c` (`rm_probe`, `rm_read_header`, `rm_read_metadata`), `libavformat/rm.c` (metadata keys) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ivf_header.rs` | upstream/ffmpeg | `libavformat/ivfdec.c`, `libavformat/riff.c` (codec tag table) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ivf_probe.rs` | upstream/ffmpeg | `libavformat/ivfdec.c` (`ivf_probe`, `ivf_read_header`, `ivf_read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/au_probe.rs` | upstream/ffmpeg | `libavformat/au.c` (`au_probe`, `au_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/adx_probe.rs` | upstream/ffmpeg | `libavformat/adxdec.c` (`adx_probe`, `adx_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-cli/src/probe_mode.rs` | upstream/jellyfin-ffmpeg | `libavutil/eval.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/analysis/mod.rs` | upstream/ffmpeg | `libavformat/demux.c` (`avformat_find_stream_info`'s loop: the stop rules, `read_size`, the DTS checks, the analysed time, `ff_rfps_add_frame` interval count) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/analysis/limits.rs` | upstream/ffmpeg | `libavformat/demux.c` (the analyze durations, `fps_analyze_framecount`), `libavformat/options_table.h` (`probesize`, `analyzeduration`, `max_ts_probe`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/analysis/timings.rs` | upstream/ffmpeg | `libavformat/demux.c` (`estimate_timings`, `estimate_timings_from_bit_rate`, `fill_all_stream_timings`, `update_stream_timings`), `libavutil/mathematics.c` (`av_rescale_rnd`, `av_rescale_q`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/analysis/timings/pts.rs` | upstream/jellyfin-ffmpeg | `libavformat/demux.c` (`estimate_timings_from_pts`) | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/ac3_raw_probe.rs` | upstream/ffmpeg | `libavformat/ac3dec.c` (`ac3_eac3_probe`, the demuxers), `libavformat/rawdec.c` (`ff_raw_audio_read_header`), `libavcodec/aac_ac3_parser.c` (the running bit rate) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/tta_header.rs` | upstream/ffmpeg | `libavformat/tta.c` (`tta_probe`, `tta_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/tta_probe.rs` | upstream/ffmpeg | `libavformat/tta.c` (`tta_probe`, `tta_read_header`), `libavcodec/tta.c` (`tta_decode_init`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/hevc_sei.rs` | upstream/ffmpeg | `libavcodec/h2645_sei.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/cover.rs` | upstream/ffmpeg | `libavformat/mov.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp3_vbr_tag.rs` | upstream/ffmpeg | `libavformat/mp3dec.c` (`mp3_parse_info_tag`, `mp3_parse_vbri_tag`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vorbis_comment.rs` | upstream/ffmpeg | `libavformat/oggparsevorbis.c` (`ff_vorbis_comment`, MIT), `libavformat/vorbiscomment.c` (`ff_vorbiscomment_metadata_conv`) | `1041abdc962f` | LGPL-2.1-or-later (combined; MIT notice kept) |
| `crates/sme-media/src/riff/avi_header.rs` | upstream/ffmpeg | `libavformat/avidec.c` (`avi_read_header`), `libavformat/riffdec.c` (BITMAPINFOHEADER fields) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/riff/avi_index.rs` | upstream/ffmpeg | `libavformat/avidec.c` (`avi_read_idx1`, `read_odml_index`, `calculate_bitrate`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/avi_probe.rs` | upstream/ffmpeg | `libavformat/avidec.c` (`avi_read_header`, `get_duration`), `libavcodec/bsf/extract_extradata.c` (MPEG-4 Part 2 and H.264 configuration), `libavcodec/h2645_parse.c` (raw NAL bounds) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/fragment_samples.rs` | upstream/ffmpeg | `libavformat/mov.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ps_pes.rs` | upstream/ffmpeg | `libavformat/mpeg.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ps_probe.rs` | upstream/jellyfin-ffmpeg | `libavformat/mpeg.c`, `libavformat/demux.c`, `libavcodec/pcm-dvd.c`, `libavcodec/dvdsub_parser.c`, `libavcodec/utils.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/ps_probe/score.rs` | upstream/jellyfin-ffmpeg | `libavformat/mpeg.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/ps_probe/video.rs` | upstream/jellyfin-ffmpeg | `libavcodec/mpeg12dec.c`, `libavcodec/bsf/extract_extradata.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/clap.rs` | upstream/ffmpeg | `libavformat/mov.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/id3v2_apic.rs` | upstream/ffmpeg | `libavformat/id3v2.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vc1_seq.rs` | upstream/ffmpeg | `libavcodec/vc1.c` (`ff_vc1_decode_sequence_header`, `decode_sequence_header_adv`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mpeg4_vol.rs` | upstream/ffmpeg | `libavcodec/mpeg4videodec.c`, `libavcodec/h263data.c`, `libavcodec/profiles.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mp3/dct.rs` | upstream/ffmpeg | `libavcodec/dct32_template.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mp3/dequant.rs` | upstream/ffmpeg | `libavcodec/mpegaudiodec_template.c`, `libavcodec/mpegaudio_tablegen.h`, `libavcodec/mpegaudiodec_common_tablegen.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/remux/mp3_source.rs` | upstream/ffmpeg | `libavformat/{mp3dec,seek}.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mp3/huffman.rs` | upstream/ffmpeg | `libavcodec/mpegaudiodec_template.c`, `libavcodec/vlc.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mp3/huffman_tables.rs` | upstream/ffmpeg | `libavcodec/mpegaudiodec_common.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mp3/mod.rs` | upstream/ffmpeg | `libavcodec/mpegaudiodec_template.c`, `libavcodec/mpegaudiodecheader.c`, `libavcodec/mpegaudiodata.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mp3/syntax.rs` | upstream/ffmpeg | `libavcodec/mpegaudiodec_template.c`, `libavcodec/mpegaudiodec_common.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/mp3/synth.rs` | upstream/ffmpeg | `libavcodec/dct32_template.c`, `libavcodec/mpegaudiodsp.c`, `libavcodec/mpegaudiodsp_data.c`, `libavcodec/mpegaudiodsp_template.c`, `libavcodec/mpegaudiodec_float.c`, `libavcodec/mpegaudiodec_template.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp3/mod.rs` | upstream/ffmpeg | `libavformat/mp3dec.c` (`mp3_read_header`, `mp3_parse_vbr_tags`, `check`), `libavformat/demux.c` (`update_stream_timings`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp3/id3.rs` | upstream/ffmpeg | `libavformat/id3v2.c` (`id3v2_parse`, `read_ttag`, `read_comment`, `decode_str`, `merge_date`), `libavformat/metadata.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp3/scan.rs` | upstream/ffmpeg | `libavformat/mp3dec.c` (`mp3_read_probe`), `libavformat/format.c` (`av_probe_input_format3`, `av_probe_input_buffer2`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mp4/lpcm.rs` | upstream/ffmpeg | `libavformat/isom.h`, `libavformat/mov.c`, `libavformat/utils.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/flac_probe.rs` | upstream/ffmpeg | `libavformat/flacdec.c` (`flac_read_header`, `flac_probe`), `libavformat/demux.c` (`update_stream_timings`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ogg_probe.rs` | upstream/ffmpeg | `libavformat/oggdec.c` (`ogg_read_page`, `ogg_packet`, `ogg_get_length`, `ogg_read_header`), `libavformat/oggparsevorbis.c` (`vorbis_header`, `vorbis_packet`, `fixup_vorbis_headers`), `libavformat/oggparseopus.c` (`opus_header`, `opus_packet`), `libavformat/oggparseflac.c` (`flac_header`), `libavformat/oggparsespeex.c` (`speex_header`, `speex_packet`), `libavformat/oggparsetheora.c` (`theora_header`, `theora_packet`) | `1041abdc962f` | LGPL-2.1-or-later (combined; MIT notices kept) |
| `crates/sme-media/src/ogg_vorbis.rs` | upstream/ffmpeg | `libavformat/oggparsevorbis.c` (`vorbis_header`, `vorbis_packet` granule timestamps and EOS trim) | `1041abdc962f` | LGPL-2.1-or-later (MIT notice kept; reuses LGPL parser modules) |
| `crates/sme-media/src/ogg_theora.rs` | upstream/ffmpeg | `libavformat/oggparsetheora.c` (`theora_header`, `theora_gptopts`, `theora_packet`) | `1041abdc962f` | LGPL-2.1-or-later (MIT notice kept; reuses Theora header and Vorbis comment parsers) |
| `crates/sme-media/src/wav_probe.rs` | upstream/ffmpeg | `libavformat/wavdec.c` (`wav_probe`, `wav_read_header`), `libavformat/riffdec.c` (`ff_get_wav_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/riff/info.rs` | upstream/ffmpeg | `libavformat/avidec.c` (`avi_metadata_conv`), `libavformat/riffdec.c` (`ff_read_riff_info`), `libavformat/riff.c` (`ff_riff_info_conv`), `libavformat/metadata.c` (`ff_metadata_conv`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/defs.rs` | upstream/ffmpeg | `libavcodec/ac3defs.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/tab.rs` | upstream/ffmpeg | `libavcodec/{ac3tab.c,ac3tab.h,ac3_channel_layout_tab.h}`, `libavutil/channel_layout.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/eac3_data.rs` | upstream/ffmpeg | `libavcodec/eac3_data.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/bit_alloc_tab.rs` | upstream/ffmpeg | `libavcodec/ac3.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/bit_alloc.rs` | upstream/ffmpeg | `libavcodec/ac3.c`, `libavcodec/ac3.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/header.rs` | upstream/ffmpeg | `libavcodec/ac3_parser.c`, `libavcodec/ac3_parser_internal.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/dsp.rs` | upstream/ffmpeg | `libavcodec/ac3dsp.c`, `libavcodec/ac3dsp.h` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/tx.rs` | upstream/ffmpeg | `libavutil/tx_template.c`, `libavutil/tx_priv.h`, `libavutil/tx.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/decoder.rs` | upstream/ffmpeg | `libavcodec/{ac3dec.c,ac3dec.h,ac3dec_float.c,ac3dec_fixed.c,fmtconvert.c}`, `libavutil/{float_dsp.c,fixed_dsp.c}` | `1041abdc962f` | LGPL-2.1-or-later; ac3dec_fixed.c and fixed_dsp.c also BSD-3-Clause (MIPS Technologies) |
| `crates/sme-audio/src/ac3/dec_data.rs` | upstream/ffmpeg | `libavcodec/{ac3dec_data.c,ac3dec_data.h}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/flac.rs` | upstream/jellyfin-ffmpeg | `libavcodec/{flac,flacdata,flacdec,flacdsp_template}.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-audio/src/crc.rs` | upstream/jellyfin-ffmpeg | `libavutil/crc.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/encoder.rs` | upstream/ffmpeg | `libavcodec/{ac3enc.c,ac3enc.h,ac3enc_template.c,ac3enc_fixed.c,ac3enc_float.c,eac3enc.c,eac3enc.h}`, `libavutil/{float_dsp.c,fixed_dsp.c}` | `1041abdc962f` | LGPL-2.1-or-later; fixed_dsp.c also BSD-3-Clause (MIPS Technologies) |
| `crates/sme-audio/src/ac3/decoder/eac3.rs` | upstream/ffmpeg | `libavcodec/eac3dec.c`, `libavcodec/ac3dec.c`, `libavcodec/ac3dec_data.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/ac3/kbd.rs` | upstream/ffmpeg | `libavcodec/kbdwin.c`, `libavutil/mathematics.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/rematrix.rs` | upstream/ffmpeg | `libswresample/rematrix_template.c` (`mix6to2`, `sum2`), `libswresample/rematrix.c` (`build_matrix`, `auto_matrix`, `swri_rematrix`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/lfg.rs` | upstream/ffmpeg | `libavutil/{lfg.c,lfg.h}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dtshd_header.rs` | upstream/ffmpeg | `libavformat/dtshddec.c` (`dtshd_probe`, `dtshd_read_header`), `libavcodec/dca.h` (`ff_dca_count_chs_for_mask`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/w64_probe.rs` | upstream/ffmpeg | `libavformat/wavdec.c` (`w64_probe`, `w64_read_header`), `libavformat/w64.c` (the GUIDs) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/w64_header.rs` | upstream/ffmpeg | `libavformat/wavdec.c` (`w64_probe`, `w64_read_header`), `libavformat/w64.c` (the GUIDs) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/sol_header.rs` | upstream/ffmpeg | `libavformat/sol.c` (`sol_probe`, `sol_read_header`, `sol_codec_id`, `sol_codec_type`, `sol_channels`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/sol_probe.rs` | upstream/ffmpeg | `libavformat/sol.c` (`sol_probe`, `sol_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/nist_probe.rs` | upstream/ffmpeg | `libavformat/nistspheredec.c` (`nist_read_header`: the duration, the sample sizes, the metadata lines) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/apc_header.rs` | upstream/ffmpeg | `libavformat/apc.c` (`apc_probe`, `apc_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/apc_probe.rs` | upstream/ffmpeg | `libavformat/apc.c` (`apc_probe`, `apc_read_header`, `apc_read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/riff/ds64.rs` | upstream/ffmpeg | `libavformat/wavdec.c` (`wav_read_header`: the RF64 and BW64 `ds64` branch and the duration rule) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ogg_speex.rs` | upstream/ffmpeg | `libavformat/oggparsespeex.c` (`speex_header`, `speex_packet`, MIT upstream), `libavcodec/speexdec.c` (`parse_speex_extradata`, `speex_decode_init`) | `1041abdc962f` | LGPL-2.1-or-later (combined; MIT and BSD-3-Clause notices kept) |
| `crates/sme-media/src/kvag_probe.rs` | upstream/ffmpeg | `libavformat/kvag.c` (`kvag_probe`, `kvag_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/kvag_header.rs` | upstream/ffmpeg | `libavformat/kvag.c` (`kvag_probe`, `kvag_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/derf_header.rs` | upstream/ffmpeg | `libavformat/derf.c` (`derf_probe`, `derf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/derf_probe.rs` | upstream/ffmpeg | `libavformat/derf.c` (`derf_probe`, `derf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/daud_header.rs` | upstream/ffmpeg | `libavformat/dauddec.c` (`daud_header`, `daud_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dfpwm_header.rs` | upstream/ffmpeg | `libavformat/dfpwmdec.c` (`dfpwm_read_header`: defaults, block align, bits per sample) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/msf_header.rs` | upstream/ffmpeg | `libavformat/msf.c` (`msf_probe`, `msf_read_header`, `msf_read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/msf_probe.rs` | upstream/ffmpeg | `libavformat/msf.c` (`msf_probe`, `msf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/svag_header.rs` | upstream/ffmpeg | `libavformat/svag.c` (`svag_probe`, `svag_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/osq_header.rs` | upstream/ffmpeg | `libavformat/osq.c` (`osq_probe`, `osq_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/cdg_header.rs` | upstream/ffmpeg | `libavformat/cdg.c` (`read_probe`, `read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dfa_header.rs` | upstream/ffmpeg | `libavformat/dfa.c` (`dfa_probe`, `dfa_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mvi_header.rs` | upstream/ffmpeg | `libavformat/mvi.c` (`read_header`, `read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/tmv_header.rs` | upstream/ffmpeg | `libavformat/tmv.c` (`tmv_probe`, `tmv_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/yop_header.rs` | upstream/ffmpeg | `libavformat/yop.c` (`yop_probe`, `yop_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/wavarc_header.rs` | upstream/ffmpeg | `libavformat/wavarc.c` (`wavarc_probe`, `wavarc_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mtaf_header.rs` | upstream/ffmpeg | `libavformat/mtaf.c` (`mtaf_probe`, `mtaf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/dcstr_header.rs` | upstream/ffmpeg | `libavformat/dcstr.c` (`dcstr_probe`, `dcstr_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/fsb_header.rs` | upstream/ffmpeg | `libavformat/fsb.c` (`fsb_probe`, `fsb_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/svs_header.rs` | upstream/ffmpeg | `libavformat/svs.c` (`svs_probe`, `svs_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/xmd_header.rs` | upstream/ffmpeg | `libavformat/xmd.c` (`xmd_probe`, `xmd_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/aea_header.rs` | upstream/ffmpeg | `libavformat/aeadec.c` (`aea_read_probe`, `aea_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/boa_header.rs` | upstream/ffmpeg | `libavformat/boadec.c` (`probe`, `read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/acm_header.rs` | upstream/ffmpeg | `libavformat/acm.c` (`acm_probe`, `acm_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/adp_header.rs` | upstream/ffmpeg | `libavformat/adp.c` (`adp_probe`, `adp_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/txd_header.rs` | upstream/ffmpeg | `libavformat/txd.c` (`txd_probe`, `txd_read_header`, `txd_read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mods_header.rs` | upstream/ffmpeg | `libavformat/mods.c` (`mods_probe`, `mods_read_header`, `mods_read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/frm_header.rs` | upstream/ffmpeg | `libavformat/frmdec.c` (`frm_read_probe`, `frm_read_header`, `frm_read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/filmstrip_header.rs` | upstream/ffmpeg | `libavformat/filmstripdec.c` (`read_header`, `read_packet`, `read_seek`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/mgsts_header.rs` | upstream/ffmpeg | `libavformat/mgsts.c` (`read_probe`, `read_header`, `read_packet`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/avr_header.rs` | upstream/ffmpeg | `libavformat/avr.c` (`avr_probe`, `avr_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/nsp_header.rs` | upstream/ffmpeg | `libavformat/nspdec.c` (`nsp_probe`, `nsp_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/sds_header.rs` | upstream/ffmpeg | `libavformat/sdsdec.c` (`sds_probe`, `sds_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/sdx_header.rs` | upstream/ffmpeg | `libavformat/sdxdec.c` (`sdx_probe`, `sdx_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/siff_header.rs` | upstream/ffmpeg | `libavformat/siff.c` (`siff_probe`, `siff_parse_vbv1`, `siff_parse_soun`, `siff_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/afc_header.rs` | upstream/ffmpeg | `libavformat/afc.c` (`afc_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/hcom_header.rs` | upstream/ffmpeg | `libavformat/hcom.c` (`hcom_probe`, `hcom_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ilbc_header.rs` | upstream/ffmpeg | `libavformat/ilbc.c` (`ilbc_probe`, `ilbc_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/bit_header.rs` | upstream/ffmpeg | `libavformat/bit.c` (demuxer: `probe`, `read_header`, `read_packet`; the muxer is not ported) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/iss_header.rs` | upstream/ffmpeg | `libavformat/iss.c` (`iss_probe`, `iss_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/lvf_header.rs` | upstream/ffmpeg | `libavformat/lvfdec.c` (`lvf_probe`, `lvf_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/wsd_header.rs` | upstream/ffmpeg | `libavformat/wsddec.c` (`wsd_probe`, `wsd_read_header`, `wsd_to_av_channel_layoyt`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ace_header.rs` | upstream/ffmpeg | `libavformat/acedec.c` (`ace_probe`, `ace_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/aix_header.rs` | upstream/ffmpeg | `libavformat/aixdec.c` (`aix_probe`, `aix_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/rka_header.rs` | upstream/ffmpeg | `libavformat/rka.c` (`rka_probe`, `rka_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/xvag_header.rs` | upstream/ffmpeg | `libavformat/xvag.c` (`xvag_probe`, `xvag_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/wady_header.rs` | upstream/ffmpeg | `libavformat/wady.c` (`wady_probe`, `wady_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/vpk_header.rs` | upstream/ffmpeg | `libavformat/vpk.c` (`vpk_probe`, `vpk_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/musx_header.rs` | upstream/ffmpeg | `libavformat/musx.c` (`musx_probe`, `musx_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/svag_probe.rs` | upstream/ffmpeg | `libavformat/svag.c` (`svag_probe`, `svag_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/xwma_header.rs` | upstream/ffmpeg | `libavformat/xwma.c` (`xwma_probe`, `xwma_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/rsd_header.rs` | upstream/ffmpeg | `libavformat/rsd.c` (`rsd_probe`, `rsd_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/rsd_probe.rs` | upstream/ffmpeg | `libavformat/rsd.c` (`rsd_probe`, `rsd_read_header`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/video/scale.rs` | upstream/ffmpeg | `libswscale/{utils.c,swscale.c,output.c}` (`initFilter`, `hScale8To15_c`, `yuv2planeX_8_c`, `yuv2plane1_8_c`; the C path only) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/video/y4m.rs` | upstream/ffmpeg | `libavformat/{yuv4mpegdec.c,yuv4mpegenc.c}`, `libavutil/imgutils.c` (`av_image_check_sar`) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_dec/mod.rs` | upstream/jellyfin-ffmpeg | `libavcodec/aac/aacdec.c` (raw block, program configuration, fill) | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_dec/frame.rs` | upstream/jellyfin-ffmpeg | `libavcodec/aac/{aacdec,aacdec_dsp_template}.c`, `libavcodec/aactab.c`, `libavcodec/lpc_functions.h` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_dec/spectral.rs` | upstream/jellyfin-ffmpeg | `libavcodec/aac/{aacdec_proc_template,aacdec_tab}.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_dec/synthesis.rs` | upstream/jellyfin-ffmpeg | `libavcodec/aac/{aacdec,aacdec_dsp_template}.c`, `libavutil/float_dsp.c` | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_enc/mod.rs` | upstream/ffmpeg | `libavcodec/{aacenc.c,aacenc.h,aacenctab.h,aactab.c,sinewin_tablegen.h,audio_frame_queue.c}` (the C paths) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_enc/coder.rs` | upstream/ffmpeg | `libavcodec/{aaccoder.c,aaccoder_twoloop.h,aaccoder_trellis.h,aacenctab.h}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_enc/quant.rs` | upstream/ffmpeg | `libavcodec/{aaccoder.c,aacenc_utils.h,aacencdsp.h,aacenc_quantization.h,aacenc_quantization_misc.h}` (aacencdsp.h: the C reference functions only, nothing from x86) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_enc/libm.rs` | upstream/glibc | `sysdeps/ieee754/flt-32/s_cbrtf.c` (`cbrtf`) | `ef321e23c20e` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_enc/psy.rs` | upstream/ffmpeg | `libavcodec/{aacpsy.c,psymodel.c,psymodel.h}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_enc/tns.rs` | upstream/ffmpeg | `libavcodec/{aacenc_tns.c,lpc.c,lpc_functions.h,aacenctab.h}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_enc/is.rs` | upstream/ffmpeg | `libavcodec/aacenc_is.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/aac_enc/tables.rs` | upstream/ffmpeg | `libavcodec/{aactab.c,aacenctab.c}` (generated by a table-generator script) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/gpl/sme-x264/src/lib.rs` | upstream/ffmpeg | `libavcodec/libx264.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/video/scale_expr.rs` | upstream/ffmpeg | `libavutil/eval.c`, `libavfilter/{vf_scale,scale_eval}.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/video/filter_text.rs` | upstream/ffmpeg | `libavutil/{avstring,opt}.c`, `libavfilter/{graphparser,avfilter}.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/remux/ac3_transcode.rs` | upstream/jellyfin-ffmpeg | `libavformat/mux.c`, `libavcodec/decode.c`, `libavcodec/mlp_parser.c` (first timestamp after resynchronization), `libavformat/movenc.c` (`handle_eac3`), `fftools/ffmpeg_demux.c` (accurate-seek trim), `libavfilter/avfiltergraph.c` (nearest advertised encoder rate) | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/remux/video_transcode.rs` | upstream/ffmpeg | `fftools/{ffmpeg_dec,ffmpeg_filter,ffmpeg_enc,ffmpeg_mux_init}.c`, `libavformat/{avformat,movenc}.c`, `libavfilter/vf_scale.c` | `1041abdc962f` | LGPL-2.1-or-later |

## Third-party notices

Some ported FFmpeg files carry a BSD-3-Clause or MIT notice besides the LGPL. Binary distributions of `sme` (this file is in every release archive) reproduce them here.

**MIPS Technologies** (`crates/sme-audio/src/ac3/decoder.rs`, from `libavcodec/ac3dec_fixed.c` and `libavutil/fixed_dsp.c`; `crates/sme-audio/src/ac3/encoder.rs`, from `libavutil/fixed_dsp.c`):

```text
Copyright (c) 2012
     MIPS Technologies, Inc., California.

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:
1. Redistributions of source code must retain the above copyright
   notice, this list of conditions and the following disclaimer.
2. Redistributions in binary form must reproduce the above copyright
   notice, this list of conditions and the following disclaimer in the
   documentation and/or other materials provided with the distribution.
3. Neither the name of the MIPS Technologies, Inc., nor the names of its
   contributors may be used to endorse or promote products derived from
   this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE MIPS TECHNOLOGIES, INC. ``AS IS'' AND
ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT LIMITED TO, THE
IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR A PARTICULAR PURPOSE
ARE DISCLAIMED.  IN NO EVENT SHALL THE MIPS TECHNOLOGIES, INC. BE LIABLE
FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL, EXEMPLARY, OR CONSEQUENTIAL
DAMAGES (INCLUDING, BUT NOT LIMITED TO, PROCUREMENT OF SUBSTITUTE GOODS
OR SERVICES; LOSS OF USE, DATA, OR PROFITS; OR BUSINESS INTERRUPTION)
HOWEVER CAUSED AND ON ANY THEORY OF LIABILITY, WHETHER IN CONTRACT, STRICT
LIABILITY, OR TORT (INCLUDING NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY
OUT OF THE USE OF THIS SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF
SUCH DAMAGE.
```

**Michael Ahlberg, Måns Rullgård** (MIT; the Ogg code: `crates/sme-media/src/ogg_page.rs`, `ogg_probe.rs`, `ogg_vorbis.rs`, `vorbis_header.rs`, `vorbis_comment.rs`, from `libavformat/oggdec.c` and `libavformat/oggparsevorbis.c`):

```text
Copyright (C) 2005  Michael Ahlberg, Måns Rullgård

Permission is hereby granted, free of charge, to any person
obtaining a copy of this software and associated documentation
files (the "Software"), to deal in the Software without
restriction, including without limitation the rights to use, copy,
modify, merge, publish, distribute, sublicense, and/or sell copies
of the Software, and to permit persons to whom the Software is
furnished to do so, subject to the following conditions:

The above copyright notice and this permission notice shall be
included in all copies or substantial portions of the Software.

THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND,
EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND
NONINFRINGEMENT. IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT
HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY,
WHETHER IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM,
OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE OR OTHER
DEALINGS IN THE SOFTWARE.
```

**Matthieu Castet, Alex Beregszaszi** (MIT; `crates/sme-media/src/ogg_theora.rs`, `crates/sme-media/src/ogg_probe.rs`, from `libavformat/oggparsetheora.c`): the same MIT text as above, with this copyright line:

```text
Copyright (C) 2005  Matthieu CASTET, Alex Beregszaszi
```

**Reimar Döffinger** (MIT; `crates/sme-media/src/ogg_speex.rs`, `crates/sme-media/src/ogg_probe.rs`, from `libavformat/oggparsespeex.c`): the same MIT text as above, with this copyright line:

```text
Copyright (C) 2008  Reimar Döffinger
```

**Xiph.org Foundation and contributors** (BSD-3-Clause; `crates/sme-media/src/ogg_speex.rs`, from `libavcodec/speexdec.c`):

```text
Copyright 2002-2008  Xiph.org Foundation
Copyright 2002-2008  Jean-Marc Valin
Copyright 2005-2007  Analog Devices Inc.
Copyright 2005-2008  Commonwealth Scientific and Industrial Research Organisation (CSIRO)
Copyright 1993, 2002, 2006 David Rowe
Copyright 2003       EpicGames
Copyright 1992-1994  Jutta Degener, Carsten Bormann

Redistribution and use in source and binary forms, with or without
modification, are permitted provided that the following conditions
are met:
- Redistributions of source code must retain the above copyright
notice, this list of conditions and the following disclaimer.
- Redistributions in binary form must reproduce the above copyright
notice, this list of conditions and the following disclaimer in the
documentation and/or other materials provided with the distribution.
- Neither the name of the Xiph.org Foundation nor the names of its
contributors may be used to endorse or promote products derived from
this software without specific prior written permission.

THIS SOFTWARE IS PROVIDED BY THE COPYRIGHT HOLDERS AND CONTRIBUTORS
``AS IS'' AND ANY EXPRESS OR IMPLIED WARRANTIES, INCLUDING, BUT NOT
LIMITED TO, THE IMPLIED WARRANTIES OF MERCHANTABILITY AND FITNESS FOR
A PARTICULAR PURPOSE ARE DISCLAIMED.  IN NO EVENT SHALL THE FOUNDATION OR
CONTRIBUTORS BE LIABLE FOR ANY DIRECT, INDIRECT, INCIDENTAL, SPECIAL,
EXEMPLARY, OR CONSEQUENTIAL DAMAGES (INCLUDING, BUT NOT LIMITED TO,
PROCUREMENT OF SUBSTITUTE GOODS OR SERVICES; LOSS OF USE, DATA, OR
PROFITS; OR BUSINESS INTERRUPTION) HOWEVER CAUSED AND ON ANY THEORY OF
LIABILITY, WHETHER IN CONTRACT, STRICT LIABILITY, OR TORT (INCLUDING
NEGLIGENCE OR OTHERWISE) ARISING IN ANY WAY OUT OF THE USE OF THIS
SOFTWARE, EVEN IF ADVISED OF THE POSSIBILITY OF SUCH DAMAGE.
```

| `crates/sme-audio/src/dca/core.rs` | upstream/ffmpeg | `libavcodec/{dca_core.c,dca_core.h,dca.c,dcadec.c,dcaadpcm.h,dcamath.h}` (the core substream, float output; no extensions) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/dca/dsp.rs` | upstream/ffmpeg | `libavcodec/{dcadsp.c,synth_filter.c}` (the float C paths) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/dca/vlc.rs` | upstream/ffmpeg | `libavcodec/{dcahuff.c,vlc.c}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/dca/tables.rs` | upstream/ffmpeg | `libavcodec/{dcadata.c,dcahuff.c}` (generated) | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-audio/src/dca/mod.rs` | upstream/ffmpeg | `libavcodec/dcadec.c` | `1041abdc962f` | LGPL-2.1-or-later |
| `scripts/gen/dca_tables.py` | upstream/ffmpeg | `libavcodec/{dcadata.c,dcahuff.c}` | `1041abdc962f` | LGPL-2.1-or-later |
| `crates/sme-media/src/ts_probe.rs` | upstream/jellyfin-ffmpeg | `libavformat/mpegts.c` (`mpegts_probe`, private PES probing, DVB descriptors), `libavcodec/dvbsub_parser.c` (segment framing), `libavcodec/{h264_parser,hevc/parser}.c` (access-unit emission), `libavformat/aacdec.c` (ADTS probe threshold) | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-cli/src/probe_json.rs` | upstream/jellyfin-ffmpeg | `fftools/textformat/tf_default.c` and `fftools/ffprobe.c` (default section layout and optional values) | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/ts_probe/video.rs` | upstream/jellyfin-ffmpeg | `libavcodec/bsf/extract_extradata.c` (`extract_extradata_h2645`, `extract_extradata_mpeg12`), `libavformat/demux.c` (parsed frame duration) | `7250de8375a4` | LGPL-2.1-or-later |
| `crates/sme-media/src/remux/ts_source.rs` | upstream/jellyfin-ffmpeg | `libavformat/mpegts.c` (timestamp seek), `libavformat/hevc.c` (HEVC sample entry), `fftools/ffmpeg_demux.c` (decode-time seek adjustment), `libavformat/demux.c` and `libavutil/mathematics.c` (audio timestamp interpolation) | `7250de8375a4` | LGPL-2.1-or-later |

### Unicode subtitle mapping data

`crates/sme-media/src/subtitles/charset_tables.in` is generated data. The sources are the
[Windows code page mappings](https://www.unicode.org/Public/MAPPINGS/VENDORS/MICSFT/WINDOWS/) and
[ISO 8859 mappings](https://www.unicode.org/Public/MAPPINGS/ISO8859/) under Unicode-3.0. The table records each input
file’s SHA-256 digest. The generator is `scripts/gen/charset_tables.py`. The Unicode notice travels with
this file in release archives.

```text
UNICODE LICENSE V3

COPYRIGHT AND PERMISSION NOTICE

Copyright © 1991-2026 Unicode, Inc.

NOTICE TO USER: Carefully read the following legal agreement. BY
DOWNLOADING, INSTALLING, COPYING OR OTHERWISE USING DATA FILES, AND/OR
SOFTWARE, YOU UNEQUIVOCALLY ACCEPT, AND AGREE TO BE BOUND BY, ALL OF THE
TERMS AND CONDITIONS OF THIS AGREEMENT. IF YOU DO NOT AGREE, DO NOT
DOWNLOAD, INSTALL, COPY, DISTRIBUTE OR USE THE DATA FILES OR SOFTWARE.

Permission is hereby granted, free of charge, to any person obtaining a
copy of data files and any associated documentation (the "Data Files") or
software and any associated documentation (the "Software") to deal in the
Data Files or Software without restriction, including without limitation
the rights to use, copy, modify, merge, publish, distribute, and/or sell
copies of the Data Files or Software, and to permit persons to whom the
Data Files or Software are furnished to do so, provided that either (a)
this copyright and permission notice appear with all copies of the Data
Files or Software, or (b) this copyright and permission notice appear in
associated Documentation.

THE DATA FILES AND SOFTWARE ARE PROVIDED "AS IS", WITHOUT WARRANTY OF ANY
KIND, EXPRESS OR IMPLIED, INCLUDING BUT NOT LIMITED TO THE WARRANTIES OF
MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT OF
THIRD PARTY RIGHTS.

IN NO EVENT SHALL THE COPYRIGHT HOLDER OR HOLDERS INCLUDED IN THIS NOTICE
BE LIABLE FOR ANY CLAIM, OR ANY SPECIAL INDIRECT OR CONSEQUENTIAL DAMAGES,
OR ANY DAMAGES WHATSOEVER RESULTING FROM LOSS OF USE, DATA OR PROFITS,
WHETHER IN AN ACTION OF CONTRACT, NEGLIGENCE OR OTHER TORTIOUS ACTION,
ARISING OUT OF OR IN CONNECTION WITH THE USE OR PERFORMANCE OF THE DATA
FILES OR SOFTWARE.

Except as contained in this notice, the name of a copyright holder shall
not be used in advertising or otherwise to promote the sale, use or other
dealings in these Data Files or Software without prior written
authorization of the copyright holder.
```
