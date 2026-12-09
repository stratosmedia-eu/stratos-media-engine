// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Direct-stream remux to HLS with fMP4 segments (PROBE-04/05): the pipeline Jellyfin's direct-stream
//! command (CLI-01 R1.3 §6: `-codec copy -copyts -avoid_negative_ts disabled -f hls -hls_segment_type fmp4 …`) runs.
//!
//! ```text
//!  demuxer (mp4 / matroska)      segmenter               fMP4 writers (crate::fmp4)      sink
//!  PacketSource::next_packet ─▶ Segmenter::push ─▶ Cut? ─▶ write_init / write_moof+mdat ─▶ SegmentSink
//!                                                    └────▶ playlist (PROBE-05a writer) ─────▲
//! ```
//!
//! **Pieces and who builds them**
//! - [`session::Packet`] / [`session::PacketSource`]: one compressed sample with its timestamps and a byte range in the
//!   input (no copy per packet; the fragment builder reads the ranges when it writes `mdat`). The MP4 and Matroska
//!   readers implement the source (next cards after PROBE-02/03).
//! - [`segmenter::Segmenter`]: **where to cut** (implemented here, the FFmpeg HLS muxer's rule, see its docs).
//! - Fragment builder (next card): collects the packets of one segment per track into `fmp4::fragment::Sample`s
//!   and writes one `moof`+`mdat` per segment (`-hls_segment_options movflags=+frag_discont+skip_sidx`: no `sidx`,
//!   R-17); the init segment from the probe's sample entries (`fmp4::init::write_init`, `trex` defaults, empty sample
//!   tables, R-11).
//! - Playlist: the PROBE-05a writer from the segment list: `#EXT-X-MAP`, `#EXTINF` per segment, target
//!   duration, `#EXT-X-MEDIA-SEQUENCE` = `-start_number`, `#EXT-X-ENDLIST` for VOD.
//! - [`session::SegmentSink`]: where bytes go (files named by `-hls_fmp4_init_filename` and `-hls_segment_filename`,
//!   or memory in tests; the C ABI later). SME creates only these outputs and deletes nothing (security.md).
//!
//! **Timestamp rules** (the design notes, PROBE-05-hls-rules R-16, R-18)
//! - `-copyts`: packets keep the input timeline. A restart at `-ss` keeps its pts (`25600` at 2.0 s in 1/12800),
//!   it does not start again at 0; `tfdt.baseMediaDecodeTime` = the first sample's dts of the track in the segment.
//! - `-avoid_negative_ts disabled`: no shift; a negative dts (B-frame or AAC priming delay) is written as is (`tfdt`
//!   as a two's complement value, as `fmp4::fragment` does), a negative composition offset as a version-1 `trun`.
//! - Each track keeps its own time scale. MP4 input: the `mdhd` time scale unchanged. Matroska input (1/1000): the
//!   fMP4 track time scale the reference muxer picks must be read from the goldens before the fragment builder is
//!   written (open item).
//! - Sample duration = next dts − this dts of the same track; the last sample of the input takes the container's
//!   duration (or the previous sample's duration).
//! - Within one run `tfdt` is continuous per track (R-16); a seek restart is a new run with a new playlist
//!   (`-start_number`), and the server adds the discontinuity (R-18).
//!
//! **Limits** (security.md): a segment holds at most `limits::MAX_INDEX_ENTRIES` samples per track; a packet's size
//! must fit `u32` (the `trun` field); timestamps are checked `i64` arithmetic (an overflow is a malformed input).

//! **Next cards (in order):** (1) `PacketSource` for MP4 (from `stts`/`ctts`/`stsz`/`stco`/`stss`) and Matroska
//! (clusters, lacing split); (2) the fragment builder over `fmp4` with one `moof`+`mdat` per segment, compared by
//! packets with `tests/fixtures/hls/*` and `corpus/golden/hls/*/packets.json`; (3) the run loop with a file sink and
//! the PROBE-05a playlist, compared with the goldens' `index.m3u8`; (4) CLI-04 maps the command onto [`session::HlsConfig`].

pub mod ac3_transcode;
pub mod builder;
pub mod flac_source;
mod mkv_audio;
pub mod mkv_remux;
pub mod mkv_source;
pub mod mp3_source;
pub mod mp4_source;
pub mod progressive;
pub mod run;
pub mod segmenter;
pub mod session;
pub mod ts_run;
pub mod ts_source;
pub mod video_transcode;
pub mod wav;
pub mod wav_cut;
