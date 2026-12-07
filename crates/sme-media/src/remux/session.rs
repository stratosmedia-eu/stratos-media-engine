// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The types an HLS remux run is built from (skeleton): its settings from Jellyfin's command line, the packets
//! a demuxer hands over, the segments it produced, and where the bytes go. The run itself (demuxer → [`Segmenter`] →
//! fragment builder → sink) is the next card; see the module docs of [`crate::remux`].
//!
//! [`Segmenter`]: super::segmenter::Segmenter

use super::builder::FragmentMode;
use crate::probe::TimeValue;

/// `-hls_playlist_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistType {
    /// `vod`: the whole list, then `#EXT-X-ENDLIST`.
    Vod,
    /// `event`: the list grows; `#EXT-X-ENDLIST` only when the run ends.
    Event,
}

/// The settings of one run, from the direct-stream command (CLI-04 maps the parsed options onto it).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct HlsConfig {
    /// `-hls_time` in microseconds (Jellyfin: 6 s, or 3 s for some clients).
    pub hls_time_us: u64,
    /// `-start_number`: the number of the first segment and the playlist's media sequence.
    pub start_number: u64,
    /// `-hls_playlist_type`.
    pub playlist_type: PlaylistType,
    /// `-hls_fmp4_init_filename` (`init.mp4`, Jellyfin: `<hash>-1.mp4`).
    pub init_name: String,
    /// `-hls_segment_filename` with one `%d` (`seg%d.mp4`, Jellyfin: `<hash>%d.mp4`).
    pub segment_pattern: String,
    /// The input tracks mapped to the output (`-map 0:v:0 -map 0:a:0`), as indexes of the probe result's streams.
    pub tracks: Vec<usize>,
    /// `-output_ts_offset` in microseconds, added to every timestamp (0 when the option is absent).
    pub output_ts_offset_us: i64,
    /// The muxer's default `-avoid_negative_ts` (`make_non_negative`) is in effect: when the earliest timestamp of the
    /// first packets is negative, every track is shifted by that much. `false` for `-avoid_negative_ts disabled`.
    pub make_non_negative: bool,
    /// How the segments are fragmented (the `-hls_segment_options` movflags).
    pub fragment_mode: FragmentMode,
    /// `-hls_base_url`: written in front of every segment's name in the playlist (not the init segment's, as
    /// `hlsplaylist.c` writes it); empty without the option.
    pub base_url: String,
}

/// Where a packet's bytes are in the input: read when the fragment is written, so no packet data is copied before.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ByteRange {
    /// Offset in the input.
    pub offset: u64,
    /// Length in bytes (fits the `trun` sample size field).
    pub size: u32,
}

/// One compressed sample in muxing order.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Packet {
    /// Index of the stream in the probe result.
    pub stream: usize,
    /// Decode time in the stream's time base (may be negative: B-frame or priming delay, `-avoid_negative_ts
    /// disabled`).
    pub dts: i64,
    /// Presentation time in the stream's time base; `None` when the container gives none.
    pub pts: Option<i64>,
    /// Duration in the stream's time base; 0 when the container gives none (the builder then uses the next dts).
    pub duration: u32,
    /// A sync sample.
    pub keyframe: bool,
    /// The bytes. Matroska lacing is split by the demuxer, so one packet is one sample.
    pub data: ByteRange,
}

/// Packets from a demuxer, in the order the muxer interleaves them (non-decreasing dts across streams).
pub trait PacketSource {
    /// The next packet; `Ok(None)` at the end.
    ///
    /// # Errors
    ///
    /// The demuxer's malformed or I/O error.
    fn next_packet(&mut self) -> crate::malformed::Result<Option<Packet>>;
}

/// A finished segment: what the playlist writer needs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct SegmentInfo {
    /// The segment's number (`%d` of the pattern, and its position from `-start_number`).
    pub number: u64,
    /// Its duration as `#EXTINF` prints it (the reference track's time base, exact).
    pub duration: TimeValue,
}

/// Where a run writes. Files for the `sme` program, memory for tests, caller callbacks for the C ABI later.
pub trait SegmentSink {
    /// Writes the initialisation segment (`ftyp` + `moov`).
    ///
    /// # Errors
    ///
    /// The sink's I/O error.
    fn write_init(&mut self, name: &str, bytes: &[u8]) -> std::io::Result<()>;

    /// Writes one media segment from its parts (`moof`, the `mdat` header, the sample bytes), in order.
    ///
    /// # Errors
    ///
    /// The sink's I/O error.
    fn write_segment(&mut self, name: &str, parts: &[&[u8]]) -> std::io::Result<()>;

    /// Replaces the playlist with `text` (written after each segment for `event`, once at the end for `vod`).
    ///
    /// # Errors
    ///
    /// The sink's I/O error.
    fn write_playlist(&mut self, text: &str) -> std::io::Result<()>;
}

/// The name of segment `number` from a `-hls_segment_filename` pattern: the first `%d` replaced; `None` when the
/// pattern has no `%d` (the route sends such commands to the fallback).
pub fn segment_name(pattern: &str, number: u64) -> Option<String> {
    let (before, after) = pattern.split_once("%d")?;
    Some(format!("{before}{number}{after}"))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segment_name_replaces_the_first_placeholder() {
        assert_eq!(segment_name("seg%d.mp4", 0).as_deref(), Some("seg0.mp4"));
        assert_eq!(segment_name("/t/abc%d.mp4", 12).as_deref(), Some("/t/abc12.mp4"));
        assert_eq!(segment_name("a%d-%d.mp4", 3).as_deref(), Some("a3-%d.mp4"));
        assert_eq!(segment_name("seg.mp4", 1), None);
    }
}
