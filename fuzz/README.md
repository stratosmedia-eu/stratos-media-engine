<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Fuzz targets (security.md "Fuzzing")

`cargo fuzz` needs a **nightly** toolchain and libFuzzer, so this crate is **outside** the main workspace (its own
`[workspace]`, `exclude = ["fuzz"]` in the root `Cargo.toml`): the stable build, `cargo test` and `check-all.sh`
never build it. `cargo check --manifest-path fuzz/Cargo.toml` on stable checks that the targets compile.

| Target | Code under test | Seeds |
|---|---|---|
| `mp4_boxes` | `sme_media::mp4::boxes::walk` and `sme_media::mp4::probe::probe` | the MP4 fixtures and the hostile MP4 fixtures |
| `ebml` | `sme_media::matroska::ebml::walk` | the MKV/WebM fixtures and the hostile MKV/WebM fixtures |
| `subtitles` | `srt::parse_srt`, `webvtt::parse_webvtt`, `ass::parse_ass` + `ass_to_cues` | `crates/sme-media/tests/fixtures/subtitles/` |
| `h264_sps` | `h264_sps::parse_sps_nal`, `sps_of_avcc` + `video_signal::h264` | the `avcC` records of the H.264 fixtures (`crates/sme-media/tests/mutations.rs` lists them) |
| `mpeg4audio` | `mpeg4audio::parse` | the AudioSpecificConfigs of the AAC fixtures |
| `http_response` | `sme_cli::input::read_response_head`, the loopback HTTP client's header reader | a valid `206` header (`crates/sme-cli/tests/http_response.rs` `GOOD`) |
| `hevc_sps` | `hevc_sps::parse_sps_nal`, `sps_of_hvcc` + `video_signal::hevc` | the `hvcC` records of the HEVC fixtures (`crates/sme-media/tests/mutations.rs` lists them) |
| `cli_args` | `route::route_args`, `args::parse_with_program`, `remux_mode::plan` on NUL-separated arguments | Jellyfin's and Stratos's commands (`crates/sme-cli/tests/cli_mutations.rs` `COMMANDS`, joined with NUL) |
| `mkv_packets` | `remux::mkv_source::MatroskaPacketSource` | the Matroska/WebM fixtures up to 64 KiB |
| `mkv_cues` | `matroska::cues::parse_cues` on a `Cues` payload | the `Cues` payloads of the Matroska/WebM fixtures (`fuzz/corpus/` is git-ignored) |
| `mp4_fragments` | `mp4::probe::probe` on the input, and on the input after the `ftyp` + `moov` of `frag_keyframe_empty_moov.mp4` (the fragment sums: `trex`, `tfhd`, `trun`) | the `moof`…end of the `frag_*.mp4` fixtures and the whole files (`crates/sme-media/tests/mutations.rs` lists them) |
| `fmp4_init_boxes` | `fmp4::init::mp4a_object_type` and `fmp4::init::with_es_id`: the child-box walk that finds `esds` in an fMP4 audio sample entry | the `mp4a` sample entries of the fMP4 fixtures (`crates/sme-media/tests/fixtures/frag_*.mp4`, `h264_aac_fmp4.mp4`; extracted by hand, `fuzz/corpus/` is git-ignored) |
| `ac3_header` | `ac3_header::parse` on AC-3/E-AC-3 frame headers | `crates/sme-media/tests/fixtures/ac3/*.ac3` and `*.eac3`, plus `fuzz/seeds/ac3/` (truncated and byte-flipped variants, see its README) |
| `ac3_frame_header` | `ac3::header::find_syncword` and `ac3::header::parse_header` on the AC-3 / E-AC-3 frame header | `fuzz/seeds/ac3/` (truncated and byte-flipped frames), and the fixtures in `crates/sme-media/tests/fixtures/ac3/` |
| `ac3_crc` | `ac3_crc::frame_crc_ok` on AC-3 / E-AC-3 frames, and from the first sync word | `fuzz/seeds/ac3/` (truncated and byte-flipped frames), and the fixtures in `crates/sme-media/tests/fixtures/ac3/` |
| `dca_decode` | `dca::DcaDecoder::decode`: a packet, then the same decoder again | the frames of `crates/sme-media/tests/fixtures/dca/*.dts` (`fuzz/corpus/` is git-ignored) |
| `mlp_decode` | `mlp::Decoder::decode` on consecutive TrueHD and MLP access units, plus the TrueHD major-sync parser | `crates/sme-media/tests/fixtures/truehd/*.thd`; copy to `fuzz/corpus/mlp_decode/` |
| `mp3_decode` | `mp3::Decoder::decode` on consecutive MPEG Layer III packets and reservoir restarts | generated 8–48 kHz mono and stereo MP3, including groups of consecutive frames starting at a seek |
| `mp3_packets` | `Mp3PacketSource::open` and `seek`: MP3 tags, frame sync and the packet index | short MP3 files with Xing/Info, ID3 and APE tags plus raw Layer III frames |
| `lrc` | `subtitles::lrc::parse_lrc` | the 16 hand-made files (under 200 bytes each) |
| `realtext` | `subtitles::realtext` (`probe`, `parse`, `event_to_ass`; A4) | the 13 hand-written files of `crates/sme-media/tests/fixtures/realtext/` |
| `scc` | `subtitles::scc` (`probe`, `parse`; A5) | the 12 hand-written files of `crates/sme-media/tests/fixtures/scc/` |
| `voc_header` | `voc_header::probe_score` and `voc_header::parse` on the Creative Voice header | `crates/sme-media/tests/fixtures/voc/*.voc` (made with `ffmpeg -f voc`, see `crates/sme-media/tests/voc_header.rs`) |
| `voc_probe` | `voc_probe::probe` on the Creative Voice file header and the block walk (the served path over `voc_header`) | `fuzz/seeds/voc_probe/` (`h277b_u8_8k.voc` and `h277b_s16_st.voc`, copied from `crates/sme-media/tests/fixtures/voc/`) |
| `mmf_header` | `mmf_header::probe_score` and `mmf_header::parse` on the Yamaha SMAF header | `crates/sme-media/tests/fixtures/smaf/*.mmf` (made with `ffmpeg -c:a adpcm_yamaha -f mmf`, see `crates/sme-media/tests/mmf_header.rs`) |
| `codec2_header` | `codec2_header::probe_score` and `codec2_header::parse` on the codec2 `.c2` header | `crates/sme-media/tests/fixtures/codec2/*.c2` (hand-built headers; see `crates/sme-media/tests/codec2_header.rs`) |
| `pvf_header` | `pvf_header::probe_score` and `pvf_header::parse` on the PVF text header | `crates/sme-media/tests/fixtures/pvf/*.pvf` (hand-written headers; the reference has no PVF muxer, see `crates/sme-media/tests/pvf_header.rs`) |
| `argo_cvg_header` | `argo_cvg_header::probe_score` and `argo_cvg_header::parse` on the Argonaut CVG header | `crates/sme-media/tests/fixtures/cvg/*.CVG` and `*.cvg` (hand-built around the reader's header; see `crates/sme-media/tests/argo_cvg_header.rs`) |
| `alp_header` | `alp_header::probe_score` and `alp_header::parse` on the LEGO Racers ALP header | `crates/sme-media/tests/fixtures/alp/*.alp` (made with `ffmpeg -f alp -c:a adpcm_ima_alp`; see `crates/sme-media/tests/alp_header.rs`) |
| `apm_header` | `apm_header::probe_score` and `apm_header::parse` on the Ubisoft APM header | `crates/sme-media/tests/fixtures/apm/*.apm` (made with `ffmpeg -f apm -c:a adpcm_ima_apm`; see `crates/sme-media/tests/apm_header.rs`) |
| `apm_probe` | `apm_probe::probe` on the APM header and the data size (the served path over `apm_header`) | `fuzz/seeds/apm_probe/` (`h284_mono_22k.apm` and `h284_st_22k.apm`, copied from `crates/sme-media/tests/fixtures/apm/`) |
| `au_probe` | `au_probe::probe` on the Sun AU header and PCM data (the served path over `au_header`) | `fuzz/seeds/au_probe/` (`s16_8k.au` and `tagged.au`, copied from `crates/sme-media/tests/fixtures/au/`) |
| `wsaud_header` | `wsaud_header::probe_score` and `wsaud_header::parse` on the Westwood AUD header | `crates/sme-media/tests/fixtures/wsaud/*.aud` (hand-built: one header and one chunk each; see `crates/sme-media/tests/wsaud_header.rs`) |
| `wsaud_probe` | `wsaud_probe::probe` on the Westwood AUD header and its chunk walk (the served path over `wsaud_header`) | `fuzz/seeds/wsaud_probe/` (`h283_mono_22k.aud` and `h283_st_22k.aud`, copied from `crates/sme-media/tests/fixtures/wsaud/`) |
| `rso_header` | `rso_header::parse` on the Lego Mindstorms RSO header | `crates/sme-media/tests/fixtures/rso/*.rso` (made with `ffmpeg -f rso`, plus three hand-built headers; see `crates/sme-media/tests/rso_header.rs`) |
| `ast_header` | `ast_header::probe_score` and `ast_header::parse` on the Audio Stream (AST) header | `crates/sme-media/tests/fixtures/ast/*.ast` (made with `ffmpeg -f ast`, plus three hand-built headers; see `crates/sme-media/tests/ast_header.rs`) |
| `ast_probe` | `ast_probe::probe` on the AST header and its sample count (the served path over `ast_header`) | `fuzz/seeds/ast_probe/` (`h282_mono_22k.ast` and `h282_st_22k.ast`, copied from `crates/sme-media/tests/fixtures/ast/`) |
| `ircam_header` | `ircam_header::probe_score` and `ircam_header::parse` on the IRCAM header | `crates/sme-media/tests/fixtures/ircam/*.ircam` (made with `ffmpeg -f ircam`; the big-endian one by hand, see `crates/sme-media/tests/ircam_header.rs`) |
| `ircam_probe` | `ircam_probe::probe` on the IRCAM header in either byte order and the data (the served path over `ircam_header`) | `fuzz/seeds/ircam_probe/` (`h279_s16le_8k.sf` and `h279_be_s16_8k.sf`, copied from `crates/sme-media/tests/fixtures/ircam/`) |
| `dtshd_header` | `dtshd_header::probe_score` and `dtshd_header::parse` on the DTS-HD chunk list (S32) | `crates/sme-media/tests/fixtures/dtshd/*.dtshd` (hand-built around the reference `dca` encoder's DTS data) |
| `w64_header` | `w64_header::probe_score` and `w64_header::parse` on the Wave64 header (S33) | `crates/sme-media/tests/fixtures/w64/*.w64` (made with `ffmpeg -f w64`) |
| `w64_probe` | `w64_probe::probe` on the Wave64 header and PCM data (the served path over `w64_header`) | `fuzz/seeds/w64_probe/` (`s16_8k.w64` and `tagged.w64`, copied from `crates/sme-media/tests/fixtures/w64/`) |
| `sol_header` | `sol_header::probe_score` and `sol_header::parse` on the Sierra SOL header | none: the 24 magic and flag combinations are built in the unit tests of `crates/sme-media/src/sol_header.rs`; checked against reference ffprobe output on generated files |
| `apc_header` | `apc_header::probe_score` and `apc_header::parse` on the CRYO APC header | none: the headers are built in the unit tests of `crates/sme-media/src/apc_header.rs`; hand-built mono and stereo files were checked with the reference ffprobe |
| `avi_probe` | RIFF AVI headers, legacy and OpenDML indexes, and the first packet of each indexed stream | `crates/sme-media/tests/fixtures/riff/*.avi` |
| `concat_script` | `file`, `duration`, quoted tokens and portable filenames in both safe modes, with no file opens | `fuzz/seeds/concat_script/` |
| `rf64_ds64` | `ds64::probe_score` and `ds64::parse` on the RF64 and BW64 `ds64` header | none: the inputs are built in the unit tests of `crates/sme-media/src/riff/ds64.rs`; reference-written RF64 files were checked by hand (`ffmpeg -rf64 always`) |
| `ogg_speex` | `ogg_speex::is_speex_packet` and `ogg_speex::parse_identification` on the Speex identification packet | none: the packets are built in the unit tests of `crates/sme-media/src/ogg_speex.rs`; hand-built Ogg Speex files were checked with the reference (no Speex encoder in the reference) |
| `kvag_header` | `kvag_header::probe_score` and `kvag_header::parse` on the KVAG header | none: the headers are built in the unit tests of `crates/sme-media/src/kvag_header.rs`; reference-written mono and stereo files (`ffmpeg -f kvag`) were checked by hand |
| `kvag_probe` | `kvag_probe::probe` on the KVAG header and the data size (the served path over `kvag_header`) | `fuzz/seeds/kvag_probe/` (`h280_mono_22k.vag` and `h280_st_22k.vag`, copied from `crates/sme-media/tests/fixtures/kvag/`) |
| `adx_probe` | `adx_probe::is_adx` and `adx_probe::probe` on the ADX header and the audio size (the served path over `adx_header`) | `fuzz/seeds/adx_probe/` (`h288_mono_22k.adx` and `h288_st_cut_block.adx`, copied from `crates/sme-media/tests/fixtures/adx/`) |
| `alp_probe` | `alp_probe::probe` on the ALP header and the audio size (the served path over `alp_header`) | `fuzz/seeds/alp_probe/` (`h289_tun_mono.tun` and `h289_pcm_st_22k.pcm`, copied from `crates/sme-media/tests/fixtures/alp/`) |
| `derf_probe` | `derf_header::probe_score` and `derf_probe::probe` on the DERF header and the data size (the served path over `derf_header`) | `fuzz/seeds/derf_probe/` (`mono_4096.adp` and `stereo_4096.adp`, copied from `crates/sme-media/tests/fixtures/derf/`) |
| `svag_probe` | `svag_header::probe_score` and `svag_probe::probe` on the SVAG header and the data size (the served path over `svag_header`) | `fuzz/seeds/svag_probe/` (`mono_22050.svag` and `stereo_22050.svag`, copied from `crates/sme-media/tests/fixtures/svag/`) |
| `sol_probe` | `sol_header::probe_score` and `sol_probe::probe` on the SOL header and the data size (the served path over `sol_header`) | `fuzz/seeds/sol_probe/` (`m0c0d_t10.sol` and `m0c8d_t14.sol`, copied from `crates/sme-media/tests/fixtures/sol/`) |
| `nist_probe` | `nist_header::probe_score` and `nist_probe::probe` on the NIST SPHERE header and the data size (the served path over `nist_header`) | `fuzz/seeds/nist_probe/` (`mono16_1000.nist` and `stereo16_rem2.nist`, copied from `crates/sme-media/tests/fixtures/nist/`) |
| `epaf_probe` | `epaf_header::probe_score` and `epaf_probe::probe` on the EPAF header and the audio size (the served path over `epaf_header`) | `fuzz/seeds/epaf_probe/` (`epaf_le_s16_mono_8000.epaf` and `epaf_be_s16_stereo_11025.epaf`, copied from `crates/sme-media/tests/fixtures/epaf/`) |
| `pvf_probe` | `pvf_header::probe_score` and `pvf_probe::probe` on the PVF header and the data size (the served path over `pvf_header`) | `fuzz/seeds/pvf_probe/` (`pvf_mono_8000_16.pvf` and `pvf_stereo_22050_16.pvf`, copied from `crates/sme-media/tests/fixtures/pvf/`) |
| `msf_probe` | `msf_header::probe_score` and `msf_probe::probe` on the MSF header and the audio size (the served path over `msf_header`) | `fuzz/seeds/msf_probe/` (`pcm_s16be_mono_22k.msf` and `mp3_stereo_44k.msf`, copied from `crates/sme-media/tests/fixtures/msf/`) |
| `codec2_probe` | `codec2_header::probe_score` and `codec2_probe::probe` on the codec2 header and the audio size (the served path over `codec2_header`) | `fuzz/seeds/codec2_probe/` (`m0_10.c2` and `m3_cut_2.c2`, copied from `crates/sme-media/tests/fixtures/codec2/`) |
| `mmf_probe` | `mmf_header::probe_score` and `mmf_probe::probe` on the SMAF chunks and the data size (the served path over `mmf_header`) | `fuzz/seeds/mmf_probe/` (`r22k.mmf` and `st22k.mmf`, copied from `crates/sme-media/tests/fixtures/mmf/`) |
| `apc_probe` | `apc_header::probe_score` and `apc_probe::probe` on the APC header and the audio size (the served path over `apc_header`) | `fuzz/seeds/apc_probe/` (`mono_22050.apc` and `stereo_22050.apc`, copied from `crates/sme-media/tests/fixtures/apc/`) |
| `xa_probe` | `xa_header::probe_score` and `xa_probe::probe` on the Maxis XA header and the audio size (the served path over `xa_header`) | `fuzz/seeds/xa_probe/` (`xa_mono_22050_xa00.xa` and `xa_stereo_44100_xai0.xa`, copied from `crates/sme-media/tests/fixtures/xa/`) |
| `rsd_probe` | `rsd_header::probe_score` and `rsd_probe::probe` on the GameCube RSD header and the audio size (the served path over `rsd_header`) | `fuzz/seeds/rsd_probe/` (`pcm_s16le_stereo_44k.rsd` and `adpcm_thp_stereo_32k.rsd`, copied from `crates/sme-media/tests/fixtures/rsd/`) |
| `dsf_probe` | `dsf_header::probe` and `dsf_probe::probe` on the DSF chunks, channel layouts and durations (the served path over `dsf_header`) | `fuzz/seeds/dsf_probe/` (`lsbf_mono.dsf` and `half_us_16k.dsf`, copied from `crates/sme-media/tests/fixtures/dsf/`) |
| `xwma_probe` | `xwma_header::parse` and `xwma_probe::probe` on the xWMA RIFF chunks, the `dpds` table and the durations (the served path over `xwma_header`) | `fuzz/seeds/xwma_probe/` (`wmav2_stereo_44k.xwma` and `wmapro_6ch_dpds.xwma`, copied from `crates/sme-media/tests/fixtures/xwma/`) |
| `daud_header` | `daud_header::next_packet` on the D-Cinema audio packets | `crates/sme-media/tests/fixtures/daud/*.daud` (made with `ffmpeg -f daud`, plus a copy with a short last packet) |
| `dfpwm_header` | `dfpwm_header::header` on pairs of 32-bit words as (sample rate, channels) | none: the option values are the input; the reference-probed pairs are in the unit tests of `crates/sme-media/src/dfpwm_header.rs` |
| `msf_header` | `msf_header::probe_score` and `msf_header::parse` on the Sony PS3 MSF header | `crates/sme-media/tests/fixtures/msf/*.msf` (hand-built around a reference-made MP3 for codec 7; the other codecs are built in the tests) |
| `svag_header` | `svag_header::probe_score` and `svag_header::parse` on the Konami SVAG header | none: the files are built in `crates/sme-media/tests/svag_header.rs` (the reference has no SVAG muxer) |
| `derf_header` | `derf_header::probe_score` and `derf_header::parse` on the Xilam DERF header | none: the files are built in `crates/sme-media/tests/derf_header.rs` (the reference has no DERF muxer) |
| `xwma_header` | `xwma_header::probe_score` and `xwma_header::parse` on the xWMA header | none in `fuzz/corpus`: the parser's inputs are built in the unit tests of `crates/sme-media/src/xwma_header.rs` (`file()` helper) |
| `rsd_header` | `rsd_header::probe_score` and `rsd_header::parse` on the RSD header | none: the parser's inputs are built in the unit tests of `crates/sme-media/src/rsd_header.rs` (`file()` helper) |
| `epaf_header` | `epaf_header::probe_score` and `epaf_header::parse` on the Ensoniq PAF header | `crates/sme-media/tests/fixtures/epaf/*.epaf` (hand-built headers; the reference has no EPAF muxer, see `crates/sme-media/tests/epaf_header.rs`) |
| `qcp_header` | `qcp_header::probe_score` and `qcp_header::parse` on the QCP header | `crates/sme-media/tests/fixtures/qcp/*.qcp` (hand-built headers; the reference has no QCP muxer, see `crates/sme-media/tests/qcp_header.rs`) |
| `qcp_probe` | `qcp_header::parse` and `qcp_probe::probe` on the QCP header, codec GUIDs, rate map and size estimate (the served path over `qcp_header`) | `fuzz/seeds/qcp_probe/` (`qcelp_fixed_8k.qcp` and `evrc_fixed_8k.qcp`, copied from `crates/sme-media/tests/fixtures/qcp/`) |
| `mpc_probe` | `mpc_header::parse` and `mpc_probe::probe` on the Musepack SV7 header, frame count and end-of-file tags (the served path over `mpc_header`) | `fuzz/seeds/mpc_probe/` (`sv7_44100_100_frames.mpc` and `sv7_one_frame.mpc`, copied from `crates/sme-media/tests/fixtures/mpc_probe/`) |
| `mpc8_probe` | `mpc8_header::parse` and `mpc8_probe::probe` on the SV8 chunks, stream header and APE footer (the served path over `mpc8_header`) | `fuzz/seeds/mpc8_probe/` (`sv8_44100_stereo.mpc` and `sv8_no_packets.mpc`, copied from `crates/sme-media/tests/fixtures/mpc8_probe/`) |
| `ape_probe` | `ape_header::parse` and `ape_probe::probe` on the Monkey's Audio header, descriptor, seek table and APE footer (the served path over `ape_header`) | `fuzz/seeds/ape_probe/` (`modern_3990_stereo_44k.ape` and `legacy_3970_stereo.ape`, copied from `crates/sme-media/tests/fixtures/ape_probe/`) |
| `tak_probe` | `tak_header::parse` and `tak_probe::probe` on the TAK metadata blocks, STREAMINFO and frame header (the served path over `tak_header`) | `fuzz/seeds/tak_probe/` (`tak_51_48000_24_layout.tak` and `tak_frames_three.tak`, copied from `crates/sme-media/tests/fixtures/tak/`) |
| `brstm_header` | `brstm_header::parse` on the BRSTM and BFSTM sections, HEAD and INFO fields, ADPCM THP tables and ADPC (header port, not wired) | `fuzz/seeds/brstm_header/` (`pcm16_be.brstm`, a hand-built 16-bit big-endian BRSTM) |
| `genh_header` | `genh_header::parse` on the GENH fixed fields, codec numbers and ADPCM THP coefficient tables (header port, not wired) | `fuzz/seeds/genh_header/` (`pcm16_be.genh`, a hand-built 16-bit big-endian GENH header) |
| `mca_header` | `mca_header::parse` on the MCA fixed fields, the version rules, the data offset and the coefficient tables (header port, not wired) | `fuzz/seeds/mca_header/` (`v5_mono.mca`, a hand-built version 5 mono MCA header) |
| `ads_header` | `ads_header::parse` on the Sony PS2 ADS magics, fields and the PlayStation ADPCM duration (header port, not wired) | `fuzz/seeds/ads_header/` (`psx_stereo.ads`, a hand-built stereo PlayStation ADPCM ADS header) |
| `pp_bnk_header` | `pp_bnk_header::parse` and `probe_score` on the Pro Pinball BNK bank and track headers (header port, not wired) | `fuzz/seeds/pp_bnk_header/` (`two_tracks.bnk`, a hand-built two-track bank) |
| `apac_header` | `apac_header::probe_score` and `apac_header::parse` on the APAC prefix, the PFMT and PAD chunks (header port, not wired) | `fuzz/seeds/apac_header/` (`stereo_44k.apc`, a hand-built stereo 44100 Hz APAC header) |
| `bonk_header` | `bonk_header::probe_score` and `bonk_header::parse` (header port, not wired) | `fuzz/seeds/bonk_header/` (`stereo_22k.bonk`, a hand-built stereo 22050 Hz Bonk header) |
| `dss_header` | `dss_header::probe_score` and `dss_header::parse` (header port, not wired) | `fuzz/seeds/dss_header/` (`sp_11k.dss`, a hand-built DSS SP header) |
| `fwse_header` | `fwse_header::probe_score` and `fwse_header::parse` (header port, not wired) | `fuzz/seeds/fwse_header/` (`stereo_22k.fwse`, a hand-built stereo 22050 Hz FWSE header) |
| `hca_header` | `hca_header::probe_score` and `hca_header::parse` (header port, not wired) | `fuzz/seeds/hca_header/` (`stereo_48k.hca`, a hand-built stereo 48000 Hz HCA header) |
| `musx_header` | `musx_header::probe_score` and `musx_header::parse` (header port, not wired) | `fuzz/seeds/musx_header/` (`ps2_v10.musx`, a hand-built version 10 PS2 MUSX header) |
| `vpk_header` | `vpk_header::probe_score` and `vpk_header::parse` (header port, not wired) | `fuzz/seeds/vpk_header/` (`ps2_22k.vpk`, a hand-built stereo 22050 Hz VPK header with the bytes the reader probes) |
| `wady_header` | `wady_header::probe_score` and `wady_header::parse` (header port, not wired) | `fuzz/seeds/wady_header/` (`stereo_22k.way`, a hand-built stereo 22050 Hz WADY header) |
| `xvag_header` | `xvag_header::probe_score` and `xvag_header::parse` (header port, not wired) | `fuzz/seeds/xvag_header/` (`stereo_32k_psx.xvag`, a hand-built little-endian stereo 32000 Hz PSX XVAG header) |
| `osq_header` | `osq_header::probe_score` and `osq_header::parse` (header port, not wired) | `fuzz/seeds/osq_header/` (`stereo_44k.osq`, a hand-built stereo 44100 Hz OSQ block with RIFF, fmt and data chunks) |
| `bit_header` | `bit_header::probe_score` and `bit_header::parse` (the BIT demuxer, not wired) | `fuzz/seeds/bit_header/` (`frames5.bit`, written by the reference's bit muxer from five 10-byte G.729 frames) |
| `iss_header` | `iss_header::probe_score` and `iss_header::parse` (header port, not wired) | `fuzz/seeds/iss_header/` (`stereo_div2_64.iss`, a hand-built ISS file: ten tokens, five 64-byte packets) |
| `lvf_header` | `lvf_header::probe_score` and `lvf_header::parse` (header port, not wired) | `fuzz/seeds/lvf_header/` (`audio_mp3.lvf`, a hand-built LVF file with one mp3 audio chunk) |
| `wsd_header` | `wsd_header::probe_score` and `wsd_header::parse` (header port, not wired; the text metadata is not read) | `fuzz/seeds/wsd_header/` (`stereo_dsd64.wsd`, a hand-built WSD header: stereo, 2822400 Hz) |
| `ilbc_header` | `ilbc_header::probe_score` and `ilbc_header::parse` (header port, not wired) | `fuzz/seeds/ilbc_header/` (`m20_4pkt.lbc`, written by the reference's iLBC muxer from the reader's input) |
| `cdg_header` | `cdg_header::probe_score` and `cdg_header::parse` (header port, not wired) | `fuzz/seeds/cdg_header/` (`mixed_8packets.cdg`, a hand-built CDG file of eight 24-byte packets) |
| `dfa_header` | `dfa_header::probe_score` and `dfa_header::parse` (header port, not wired) | `fuzz/seeds/dfa_header/` (`320x200_10frames.dfa`, a hand-built DFA header: 320 by 200, ten frames at 100 ms) |
| `mvi_header` | `mvi_header::parse` on the MVI header (header port, not wired; the file has no probe) | `fuzz/seeds/mvi_header/` (`320x200_100frames.mvi`, a hand-built MVI header with 100 frames) |
| `tmv_header` | `tmv_header::probe_score` and `tmv_header::parse` (header port, not wired) | `fuzz/seeds/tmv_header/` (`mono_8k_40x25.tmv`, a hand-built 8088flex TMV header: 40 by 25 cells, 8000 Hz) |
| `yop_header` | `yop_header::probe_score` and `yop_header::parse` (header port, not wired) | `fuzz/seeds/yop_header/` (`320x200_25fps.yop`, a hand-built YOP header: 320 by 200 at 25 frames a second) |
| `wavarc_header` | `wavarc_header::probe_score` and `wavarc_header::parse` (header port, not wired) | `fuzz/seeds/wavarc_header/` (`stereo_22k.wa`, a generated stereo 22050 Hz WavArc file, the reference's own layout) |
| `mtaf_header` | `mtaf_header::probe_score` and `mtaf_header::parse` (header port, not wired) | `fuzz/seeds/mtaf_header/` (`stereo_96k.mtaf`, a generated one-pair MTAF header with the data at 0x800) |
| `dcstr_header` | `dcstr_header::probe_score` and `dcstr_header::parse` (header port, not wired) | `fuzz/seeds/dcstr_header/` (`aica_stereo_22k.str`, `pcm16_mono_44k.str`, generated Sega DC STR headers) |
| `fsb_header` | `fsb_header::probe_score` and `fsb_header::parse` (header port, not wired) | `fuzz/seeds/fsb_header/` (`pcm16_stereo_22k.fsb`, `thp_stereo_48k.fsb`, generated FSB 3 and 4 headers) |
| `svs_header` | `svs_header::probe_score` and `svs_header::parse` (header port, not wired) | `fuzz/seeds/svs_header/` (`pitch4096_352.svs`, a generated Square SVS file of 352 bytes, pitch 4096 = 48000 Hz) |
| `xmd_header` | `xmd_header::probe_score` and `xmd_header::parse` (header port, not wired) | `fuzz/seeds/xmd_header/` (`stereo_44k.xmd`, a generated stereo 44100 Hz XMD header) |
| `aea_header` | `aea_header::probe_score` and `aea_header::parse` (header port, not wired) | `fuzz/seeds/aea_header/` (`mono_titled.aea`, a generated one-channel AEA with a title and three units) |
| `boa_header` | `boa_header::probe_score` and `boa_header::parse` (header port, not wired) | `fuzz/seeds/boa_header/` (`stereo_44k.boa`, a generated stereo 44100 Hz Black Ops Audio header) |
| `acm_header` | `acm_header::probe_score` and `acm_header::parse` (header port, not wired) | `fuzz/seeds/acm_header/` (`stereo_44k.acm`, a generated stereo 44100 Hz Interplay ACM header) |
| `siff_header` | `siff_header::probe_score` and `siff_header::parse` (header port, not wired) | `fuzz/seeds/siff_header/` (`vbv1_audio_22k.siff`, a generated VBV1 file with audio; `soun_22k.siff`, a generated audio-only file) |
| `afc_header` | `afc_header::parse` on the AFC header (header port, not wired; the reader has no probe) | `fuzz/seeds/afc_header/` (`stereo_22k.afc`, a hand-built AFC header with two chunks) |
| `hcom_header` | `hcom_header::probe_score` and `hcom_header::parse` (header port, not wired) | `fuzz/seeds/hcom_header/` (`div1_16entries.hcom`, a hand-built HCOM file from the reader) |
| `ace_header` | `ace_header::probe_score` and `ace_header::parse` (header port, not wired) | `fuzz/seeds/ace_header/` (`codec4_stereo_44k.ace`, a hand-built tri-Ace file from the reader) |
| `aix_header` | `aix_header::probe_score` and `aix_header::parse` (header port, not wired) | `fuzz/seeds/aix_header/` (`stereo_44k.aix`, a hand-built CRI AIX file with a valid ADX header) |
| `rka_header` | `rka_header::probe_score` and `rka_header::parse` (header port, not wired; the frame index included) | `fuzz/seeds/rka_header/` (`stereo16_44k.rka`, a hand-built RKA file with three frames and its size table) |
| `adp_header` | `adp_header::probe_score` and `adp_header::parse` (header port, not wired) | `fuzz/seeds/adp_header/` (`pattern_4096.adp`, a hand-built ADP file with the 32-byte block pattern) |
| `txd_header` | `txd_header::probe_score` and `txd_header::parse` (header port, not wired) | `fuzz/seeds/txd_header/` (`two_big_info.txd`, a hand-built RenderWare TXD chunk stream with two info packets) |
| `mods_header` | `mods_header::probe_score` and `mods_header::parse` (header port, not wired) | `fuzz/seeds/mods_header/` (`320x240_3frames.mods`, a hand-built MobiClip MODS file: 320 by 240, 15 fps, three frames) |
| `frm_header` | `frm_header::probe_score` and `frm_header::parse` (header port, not wired) | `fuzz/seeds/frm_header/` (`rgb24_10x6.frm`, a hand-built Megalux Frame file: RGB24, 10 by 6) |
| `filmstrip_header` | `filmstrip_header::parse` on the Filmstrip trailer and packet walk (header port, not wired; the file has no probe) | `fuzz/seeds/filmstrip_header/` (`16x8_three_frames.flm`, a hand-built Filmstrip file with three RGBA frames and its trailer) |
| `mgsts_header` | `mgsts_header::probe_score` and `mgsts_header::parse` (header port, not wired, not served) | `fuzz/seeds/mgsts_header/` (`mjpg_25fps.mgsts`, a hand-built MGSTS file: three chunks, 25 fps float) |
| `avr_header` | `avr_header::probe_score` and `avr_header::parse` (header port, not wired) | `fuzz/seeds/avr_header/` (`mono_16bit.avr`, a hand-built AVR file: mono, signed 16-bit big-endian, 22050 Hz) |
| `nsp_header` | `nsp_header::probe_score` and `nsp_header::parse` (header port, not wired; the chunk walk included) | `fuzz/seeds/nsp_header/` (`note_hedr_stereo.nsp`, a hand-built NSP file: a NOTE, a HEDR at 44100 Hz and SDAB) |
| `sds_header` | `sds_header::probe_score` and `sds_header::parse` (header port, not wired) | `fuzz/seeds/sds_header/` (`depth16_44100.sds`, a hand-built SDS file: 16 bits, period for 44101 Hz, three packets) |
| `sdx_header` | `sdx_header::probe_score` and `sdx_header::parse` (header port, not wired) | `fuzz/seeds/sdx_header/` (`depth16_22050.sdx`, a hand-built SDX file: 16 bits, 22050 Hz) |
| `nist_header` | `nist_header::probe_score` and `nist_header::parse` on the NIST SPHERE text header | `crates/sme-media/tests/fixtures/nist/*.nist` (hand-written headers; the reference has no NIST muxer, see `crates/sme-media/tests/nist_header.rs`) |
| `sox_header` | `sox_header::probe_score` and `sox_header::parse` on the SoX native header | `crates/sme-media/tests/fixtures/sox/*.sox` (made with `ffmpeg -c:a pcm_s32le\|pcm_s32be -f sox`, see `crates/sme-media/tests/sox_header.rs`) |
| `sox_probe` | `sox_probe::probe` on the SoX native header (both byte orders), comment and data (the served path over `sox_header`) | `fuzz/seeds/sox_probe/` (`h278_s32le_8k.sox` and `h278_s32le_comment.sox`, copied from `crates/sme-media/tests/fixtures/sox/`) |
| `xa_header` | `xa_header::probe_score` and `xa_header::parse` on the Maxis XA header | `crates/sme-media/tests/fixtures/xa/*.xa` (hand-built headers; the reference has no XA muxer, see `crates/sme-media/tests/xa_header.rs`) |
| `tak_header` | `tak_header::probe_score`, `parse`, `parse_streaminfo`, `decode_frame_header` and `check_crc` on the TAK header and frame header (B1) | `crates/sme-media/tests/fixtures/tak/*.tak` (hand-built; the reference has no TAK encoder, see `crates/sme-media/tests/tak_header.rs`) |
| `vqf_header` | `vqf_header::probe_score` and `vqf_header::parse` on the VQF header (B2) | `crates/sme-media/tests/fixtures/vqf/*.vqf` (hand-built; the reference has no VQF encoder, see `crates/sme-media/tests/vqf_header.rs`) |
| `vqf_probe` | `vqf_header::parse` and `vqf_probe::probe` on the TwinVQ chunks, tags and the duration estimate (the served path over `vqf_header`) | `fuzz/seeds/vqf_probe/` (`mono_22050_32k.vqf` and `tags_title_author.vqf`, copied from `crates/sme-media/tests/fixtures/vqf/`) |
| `adx_header` | `adx_header::probe_score` and `adx_header::parse` on the CRI ADX header | `crates/sme-media/tests/fixtures/adx/*.adx` (made with `ffmpeg -c:a adpcm_adx -f adx`, see `crates/sme-media/tests/adx_header.rs`) |
| `sbc_header` | `sbc_header::parse` on the SBC and mSBC frame header | `crates/sme-media/tests/fixtures/sbc/*.sbc` (made with `ffmpeg -c:a sbc -f sbc`, `-msbc 1` for mSBC; see `crates/sme-media/tests/sbc_header.rs`) |
| `au_header` | `au_header::probe_score` and `au_header::parse` on the Sun AU header | `crates/sme-media/tests/fixtures/au/*.au` (made with `ffmpeg -f au`, see `crates/sme-media/tests/au_header.rs`) |
| `aqtitle_stl` | `subtitles::aqtitle::parse_aqtitle` and `subtitles::stl::parse_stl` | the 22 hand-made files (text, under 200 bytes each) |
| `mpsub` | `subtitles::mpsub::parse_mpsub` | the 29 hand-made files (text, under 200 bytes each) |
| `jacosub` | `subtitles::jacosub::parse_jacosub` | the 29 hand-made files (text, under 200 bytes each) |
| `subviewer` | `subtitles::subviewer::parse_subviewer` (SubViewer 2) and `parse_subviewer1` (SubViewer 1) | the 23 hand-made files (text, a few hundred bytes each) |
| `subtitles_timed` | `subtitles::{mpl2, vplayer, pjs}` parsers | the 34 hand-made files (text, under 100 bytes each) |
| `ac3_decode` | `ac3::decoder::Ac3Decoder::decode` on up to 6 frames, float and fixed, no downmix / stereo / mono; AC-3 (AC3-02) and E-AC-3 with AHT, spectral extension and dependent frames (AC3-03) | `crates/sme-media/tests/fixtures/ac3/*.ac3` and `*.eac3` (the noise files are 0.5 to 5 KB; the `eac3_synth_*` files carry the AHT, SPX and dependent-frame syntax) |
| `ac3_encode` | `ac3::encoder::Ac3Encoder::encode_frame`: 3 frames, AC-3 fixed and float and E-AC-3, every layout, rate and bit rate, coupling and cutoff options; the first 6 bytes choose the setup, the rest is PCM (AC3-04) | `crates/sme-media/tests/fixtures/ac3/enc_*.s16` with a 6-byte setup prefix (none committed; libFuzzer starts from small random inputs) |
| `opus_head` | `opus_head::parse` on OpusHead extradata | OpusHead packets extracted from `ogg/ogg_opus.ogg` and Opus Matroska fixtures |
| `wave_format` | `riff::wave_format::parse` on WAVEFORMATEX payloads | `fmt ` payloads extracted from `riff/wav_pcm_s16le.wav` and `riff/wav_51_extensible.wav` |
| `adts_header` | `adts_header::parse` on ADTS (AAC) frame headers | `crates/sme-media/tests/fixtures/adts/*.aac` |
| `mpeg_audio_header` | `mpeg_audio_header::parse` on MPEG-1/2/2.5 audio frame headers | `crates/sme-media/tests/fixtures/mp3/*.mp3` and `audio_mp3.mp3` |
| `vorbis_header` | `vorbis_header::parse` on Vorbis identification headers | `crates/sme-media/tests/fixtures/ogg/ogg_vorbis.ogg` |
| `dts_header` | `dts_header::parse` on DTS core frame headers | the first 64 KiB of `h264_dts.mkv` and `h264_dts_51.mkv` (no raw DTS file in the fixtures) |
| `mlp_header` | `mlp_header::parse` on MLP and TrueHD access-unit headers | the first 64 KiB of `h264_truehd.mkv` and `h264_truehd_51.mkv` (no raw TrueHD file in the fixtures) |
| `id3v2` | `id3v2::parse` on ID3v2 tags at the start of MP3 files | `id3v2_3.mp3`, `id3v2_4.mp3`, `mp3/mp3_id3v23_png_cover.mp3` |
| `av1_config` | `av1_config::parse_av1_config_record` on `av1C` payloads | the `av1C` payloads of `crates/sme-media/tests/fixtures/av1/*.mp4` (extracted by a stdlib scan of the box tree; `fuzz/corpus/` is git-ignored) |
| `vpcc` | `vpcc::parse_vpcc_record` on `vpcC` payloads | the `vpcC` payloads of the VP9 MP4 fixtures (same extraction) |
| `dovi_config` | `dovi_config::parse_dovi_config` on `dvcC`/`dvvC` payloads | the `dvcC` payload of `dovi/hevc_dovi.mp4` (same extraction) |
| `mp4_hdr_boxes` | `mp4::hdr_boxes::parse_hdr_box`: the first four bytes are the box type | the `mdcv` and `clli` boxes of the HDR MP4 fixtures, with their type prepended |
| `mp4_chan` | `mp4::chan::parse_chan_box`: the first byte picks the declared channel count, the rest is the payload | the first 64 KiB of `h264_aac.mp4` and `vp9/vp9_pq10.mp4` (no `chan` box in the fixtures) |
| `hevc_sei` | `hevc_sei::decode_mastering_display_info` and `decode_content_light_info` | the first 64 KiB of `hdr/hevc_master_display_clli.mp4` and `hdr/hevc10_hdr10_mastering.mkv` |
| `ogg_page` | `ogg_page::parse_page` on Ogg pages | `crates/sme-media/tests/fixtures/ogg/*.ogg` (first 64 KiB) |
| `ts_psi` | `ts_psi::parse_pat` and `parse_pmt` | the first 64 KiB of `h264_aac.ts`, `mpeg2_aac.ts`, `ts_h264_ac3.ts`, `ts_hevc_aac.ts` |
| `ts_pes` | `ts_pes::parse_pes_header` | the same four TS seeds |
| `ts_demux` | `ts_demux::TsDemuxer` (packet size, resync, PAT/PMT scan, PES reassembly; A2) | the same four TS seeds and the A2 files, whole files |
| `ts_demux_stream` | `ts_demux::TsStreamDemuxer` against `TsDemuxer` (A3): two bytes pick random chunk sizes, the packets must be equal | two zero bytes + the `ts_demux` seeds |
| `avc_annexb` | `avc_annexb::to_length_prefixed` and `avcc_from_annexb` | the same four TS seeds (Annex B NAL units inside the PES payloads) |
| `flv_tag` | `flv_tag::parse` on the FLV header and tags | `crates/sme-media/tests/fixtures/flv/*.flv` (first 64 KiB) |
| `flv_amf` | `flv_amf::parse_on_metadata` on `onMetaData` payloads | the same FLV seeds |
| `theora_header` | `theora_header::parse` on Theora identification headers | `crates/sme-media/tests/fixtures/ogg/ogg_theora.ogg` |

Next target: the Matroska probe.

## Run by hand

```bash
rustup toolchain install nightly
cargo install cargo-fuzz
mkdir -p fuzz/corpus/mp4_boxes
cp crates/sme-media/tests/fixtures/*.mp4 crates/sme-media/tests/fixtures/hostile/*.mp4 fuzz/corpus/mp4_boxes/
cargo +nightly fuzz run mp4_boxes -- -max_total_time=600 -timeout=10 -rss_limit_mb=512
```

The other targets the same way, with their seeds in `fuzz/corpus/<target>/` (the table above). The three header targets
can be run for a smoke interval with:

```bash
cargo +nightly fuzz run ac3_header -- -max_total_time=60 -timeout=10 -rss_limit_mb=512
cargo +nightly fuzz run opus_head -- -max_total_time=60 -timeout=10 -rss_limit_mb=512
cargo +nightly fuzz run wave_format -- -max_total_time=60 -timeout=10 -rss_limit_mb=512
```

The corpus, `artifacts/` and `target/` are git-ignored. A finding (`fuzz/artifacts/mp4_boxes/crash-*`) is minimised
(`cargo +nightly fuzz tmin mp4_boxes <file>`), committed as a regression fixture under
`crates/sme-media/tests/fixtures/hostile/` with a test that fails before the fix, then fixed (security.md).

## The weekly run (CI-04, E-27)

One script runs every target one after the other, for a fixed time each, and writes a summary:

```bash
python3 -I scripts/ci/fuzz-run.py --list                       # the targets and the time each gets, runs nothing
python3 -I scripts/ci/fuzz-run.py                              # all targets, an 8-hour budget split over them (162 s each for 177)
python3 -I scripts/ci/fuzz-run.py --seconds 60 --only mp4_boxes,ebml   # a short run of two targets
```

- **When:** locally, at night, once a week, in one session with nothing else building (E-27; a GitHub job comes with step 9
  once the repository is public). The script **refuses to start** when the 1-minute load average is above `--max-load`
  (default 4.0) or another cargo, rustc, linker or rust-analyzer process runs; `--force` overrides it.
- **Needs** the nightly toolchain and `cargo-fuzz` (`rustup toolchain install nightly`, `cargo install cargo-fuzz`).
  Each target runs as `cargo +nightly fuzz run <target> -- -max_total_time=<N>`; the corpus grows in `fuzz/corpus/<target>/`.
- **Output** in `fuzz/runs/<UTC date>/` (git-ignored): `summary.md` (per target: runs, new corpus files, crashes, seconds, exit
  code), `logs/<target>.log`, and for each crash, hang (`timeout-*`) or out-of-memory input (`oom-*`) the original and a
  minimised copy (`cargo fuzz tmin`, 60 s) under `crashes/<target>/`. The exit code is 1 when there was one.
- **A crash is a card:** the minimised input is committed as a regression fixture with a test that fails before the fix
  (security.md "Fuzzing"), as above.
- The script's own tests (`scripts/ci/test_fuzz_run.py`) run in the gate; the fuzzing does not.

## Miri on `sme-ffi` (manual)

```bash
rustup component add --toolchain nightly miri rust-src   # once
cargo +nightly miri test -p sme-ffi -- --skip unsafe_blocks_live_only_in_raw
```

Run by hand before a release or after a change to `crates/sme-ffi`. It takes about 30 s and is not part of the gate.
`unsafe_blocks_live_only_in_raw` is skipped because it reads the source tree, which Miri's isolation blocks. It checks
text, not memory, and runs in the ordinary tests. Expect three "integer-to-pointer cast" warnings: the caller's
`user_data` is kept as an exposed address (`with_exposed_provenance_mut` in `log.rs` and `stream.rs`) so the handles stay
`Send`. That is allowed, but Miri checks those three uses less strictly. Any other warning or error is a finding.
Results go in the report of the card that ran it.

**First run (2026-11-27, nightly miri 2026-10-22):** 29 unit and 15 integration tests passed, no undefined
behaviour. It found one leak, in a test only: `stream_free_during_read_waits_and_stops_callbacks` used `Box::leak` for
its input. That input is now a local, and the run is clean.

**CI:** CI-04 runs each target for a short time on manual runs; longer runs are a CI-epic task.

## Dependencies (E-01: a test tool, never shipped)

`fuzz/Cargo.lock` (committed): libfuzzer-sys 0.4.13 `(MIT OR Apache-2.0) AND NCSA` (NCSA is LLVM's libFuzzer
licence); arbitrary 1.5.0, cc 1.9.0, cfg-if 1.0.5, find-msvc-tools 0.1.15, getrandom 0.4.3, jobserver 0.1.35,
libc 0.2.191, shlex 2.0.1: `MIT OR Apache-2.0`; r-efi 6.0.0: `MIT OR Apache-2.0 OR LGPL-2.1-or-later` (from
`cargo info`, 2026-10-23). `cargo deny` covers the main workspace only; the NCSA licence needs an E-01
check.
