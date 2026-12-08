// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The media core of SME (E-07): probing, demuxing and muxing of MP4/MOV, Matroska/WebM, fragmented MP4 and HLS,
//! and text subtitles, in safe Rust. Every byte from a file is hostile: limits on
//! everything, explicit stacks instead of recursion, malformed input is a normal result, never a panic.
//!
//! The public contract is [`probe()`] (PROBE-01) with its model in [`probe`], codec names in [`codec`], errors in
//! [`malformed`] and the input in [`source`]. Container modules (`mp4`, later `matroska`) arrive with the PROBE epic;
//! the C ABI (`sme-ffi`) and the `sme` program (`sme-cli`) call this crate.

#![forbid(unsafe_code)]
// security.md "no panic on file data", enforced for the library code; tests may unwrap.
#![cfg_attr(not(test), deny(clippy::unwrap_used, clippy::expect_used, clippy::panic))]
// No index or slice that can panic in library code (D07 S5): `get(..)` and the crate's malformed result.
#![cfg_attr(not(test), deny(clippy::indexing_slicing))]

pub use sme_audio::{aac_enc, ac3, dca, lfg, md5, rematrix, tx, volume};

pub mod ac3_crc;
pub mod ac3_header;
pub mod ac3_raw_probe;
pub mod ace_header;
pub mod acm_header;
pub mod adp_header;
pub mod ads_header;
/// AAC Audio Data Transport Stream headers.
pub mod adts_header;
mod adts_probe;
pub mod adx_header;
pub mod adx_probe;
pub mod aea_header;
pub mod afc_header;
pub mod aiff_header;
pub mod aiff_probe;
pub mod aix_header;
pub mod alac_config;
pub mod alp_header;
pub mod alp_probe;
pub mod amr_header;
pub mod analysis;
pub mod apac_header;
pub mod apc_header;
pub mod apc_probe;
pub mod ape_header;
pub mod ape_probe;
pub mod apetag;
pub mod apm_header;
pub mod apm_probe;
pub mod argo_cvg_header;
pub mod asf_header;
pub mod ast_header;
pub mod ast_probe;
pub mod au_header;
pub mod au_probe;
pub mod av1_config;
pub mod avc_annexb;
pub mod avi_probe;
pub mod avr_header;
pub mod bit_header;
pub mod boa_header;
pub mod bonk_header;
pub mod brstm_header;
/// Core Audio Format stream headers and bounded chunks.
pub mod caf_header;
pub mod caf_probe;
pub mod cdg_header;
pub mod channel_layout;
pub mod codec;
pub mod codec2_header;
pub mod codec2_probe;
pub mod codec_config;
pub mod codec_long_name;
pub mod concat;
pub mod daud_header;
pub mod dcstr_header;
pub mod derf_header;
pub mod derf_probe;
pub mod dfa_header;
pub mod dfpwm_header;
pub mod dovi_config;
/// DSD Stream File headers and DSD codec selection.
pub mod dsf_header;
pub mod dsf_probe;
pub mod dss_header;
pub mod dts_exss;
pub mod dts_header;
mod dts_probe;
pub mod dts_profile;
pub mod dtshd_header;
pub mod eac3_layout;
pub mod epaf_header;
pub mod epaf_probe;
pub mod filmstrip_header;
pub mod flac_metadata;
pub mod flac_picture;
pub mod flac_probe;
pub mod flac_streaminfo;
pub mod flv_amf;
pub mod flv_probe;
pub mod flv_tag;
pub mod fmp4;
pub mod frame_rate;
pub mod frm_header;
pub mod fsb_header;
pub mod fwse_header;
pub mod genh_header;
pub mod h264_sps;
pub mod hca_header;
pub mod hcom_header;
pub mod hevc_sei;
pub mod hevc_sps;
pub mod hls_playlist;
pub mod id3v1;
pub mod id3v2;
pub mod id3v2_apic;
pub mod ilbc_header;
pub mod ircam_header;
pub mod ircam_probe;
pub mod iss_header;
pub mod ivf_header;
pub mod ivf_probe;
pub mod kvag_header;
pub mod kvag_probe;
pub mod limits;
pub mod lvf_header;
pub mod malformed;
pub mod matroska;
pub mod mca_header;
pub mod mgsts_header;
pub mod mjpeg_sof;
pub mod mlp_header;
pub mod mmf_header;
pub mod mmf_probe;
pub mod mods_header;
pub mod mp3;
pub mod mp3_vbr_tag;
pub mod mp4;
pub mod mp4toannexb;
pub mod mpc8_header;
pub mod mpc8_probe;
pub mod mpc_header;
pub mod mpc_probe;
pub mod mpeg2_sequence;
pub mod mpeg4_vol;
pub mod mpeg4audio;
pub mod mpeg_audio_header;
pub mod msf_header;
pub mod msf_probe;
pub mod mtaf_header;
/// The MUSX header: Eurocom MUSX (`musx.c`), header only.
pub mod musx_header;
pub mod mvi_header;
pub mod nal_split;
pub mod nist_header;
pub mod nist_probe;
pub mod nsp_header;
pub mod ogg_flac;
pub mod ogg_opus;
pub mod ogg_page;
pub mod ogg_probe;
pub mod ogg_speex;
pub mod ogg_theora;
pub mod ogg_vorbis;
pub mod opus_head;
/// The raw OSQ header: `osq.c`, header only.
pub mod osq_header;
pub mod png_ihdr;
pub mod pp_bnk_header;
pub mod probe;
pub mod ps_pes;
mod ps_probe;
pub mod pvf_header;
pub mod pvf_probe;
pub mod qcp_header;
pub mod qcp_probe;
mod raw_audio_probe;
pub mod remux;
pub mod rfps;
pub mod riff;
pub mod rka_header;
pub mod rm_header;
pub mod rsd_header;
pub mod rsd_probe;
pub mod rso_header;
pub mod sbc_header;
pub mod sds_header;
pub mod sdx_header;
pub mod siff_header;
pub mod sol_header;
pub mod sol_probe;
pub mod source;
pub mod sox_header;
pub mod sox_probe;
pub mod subtitles;
pub mod svag_header;
pub mod svag_probe;
pub mod svs_header;
pub mod tag_list;
pub mod tak_header;
pub mod tak_probe;
pub mod theora_header;
pub mod tmv_header;
pub mod truehd_restart;
pub mod ts_demux;
pub mod ts_descriptors;
pub mod ts_mux;
pub mod ts_pes;
mod ts_probe;
pub mod ts_psi;
pub mod ts_stream_types;
/// True Audio stream header and frame table fields.
pub mod tta_header;
pub mod tta_probe;
pub mod txd_header;
pub mod vc1_seq;
pub mod video;
pub mod video_signal;
pub mod voc_header;
pub mod voc_probe;
pub mod vorbis_comment;
pub mod vorbis_header;
pub mod vorbis_setup;
pub mod vp8_frame_header;
pub mod vp9_header;
pub mod vpcc;
/// The VPK header: Sony PS2 VPK audio (`vpk.c`), header only.
pub mod vpk_header;
pub mod vqf_header;
pub mod vqf_probe;
pub mod w64_header;
pub mod w64_probe;
/// The Marble WADY header: `wady.c`, header only.
pub mod wady_header;
pub mod wav_probe;
pub mod wavarc_header;
pub mod wavpack_header;
pub mod wavpack_probe;
pub mod wsaud_header;
pub mod wsaud_probe;
pub mod wsd_header;
pub mod xa_header;
pub mod xa_probe;
pub mod xmd_header;
/// The Sony PS3 XVAG header: `xvag.c`, header only.
pub mod xvag_header;
pub mod xwma_header;
pub mod xwma_probe;
pub mod yop_header;

pub use malformed::{Error, Malformed};
pub use probe::{ProbeResult, probe, probe_reader};
