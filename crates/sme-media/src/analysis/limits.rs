// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: the analysis limits as named constants, TS-01, 2026-11-19.
// Derived from: ffmpeg/libavformat/demux.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/options_table.h @ 1041abdc962f

//! The limits of `avformat_find_stream_info` with their defaults (A7 §1.1). Each names the line it comes from in the
//! pinned FFmpeg checkout (`upstream/README.md`).

/// Microseconds per second (`AV_TIME_BASE`).
pub const TIME_BASE_US: i64 = 1_000_000;

/// `probesize`: packet bytes counted in `read_size` before the loop gives up (`options_table.h:39`, checked at
/// `demux.c:2790`).
pub const PROBESIZE: u64 = 5_000_000;

/// Packet-analysis options, in the same units as FFmpeg's `AVFormatContext` fields.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Budget {
    /// Packet bytes that the analysis loop counts, excluding attached pictures.
    pub probesize: u64,
    /// Microseconds to analyse. Zero selects the format's default limits.
    pub analyzeduration: i64,
}

impl Default for Budget {
    fn default() -> Self {
        Self {
            probesize: PROBESIZE,
            analyzeduration: 0,
        }
    }
}

/// The minimum value `libavformat` accepts for `-probesize`.
pub const MIN_PROBESIZE: u64 = 32;

/// The analyze duration once every stream is done, and the per-stream limit of most formats: 5 s
/// (`demux.c:2639-2641`, `analyzeduration` 0 meaning the default, `options_table.h:56`).
pub const ANALYZE_US: i64 = 5 * TIME_BASE_US;

/// The per-stream analyze duration of `mpeg` and `mpegts` (`demux.c:2645-2646`).
pub const STREAM_ANALYZE_US_MPEG: i64 = 7 * TIME_BASE_US;

/// The per-stream analyze duration of `flv` (`demux.c:2643-2644`).
pub const STREAM_ANALYZE_US_FLV: i64 = 90 * TIME_BASE_US;

/// The analyze duration of subtitle streams (`demux.c:2642`).
pub const SUBTITLE_ANALYZE_US: i64 = 30 * TIME_BASE_US;

/// `max_ts_probe`: packets a stream without a first DTS is waited for (`options_table.h:94`, used at
/// `demux.c:2769-2775`).
pub const MAX_TS_PROBE: u64 = 50;

/// Frames of a video stream the frame-rate guess waits for (`fps_analyze_framecount`, `demux.c:2736`); doubled for a
/// time base coarser than 0.5 ms (`demux.c:2742-2743`), 0 for a reliable time base (`demux.c:2744-2745`).
pub const FPS_FRAMES: u64 = 20;

/// After this many frames without summed durations, the analysed time falls back to last DTS - first DTS
/// (`demux.c:2890`).
pub const DTS_SPAN_FRAMES: u64 = 30;

/// The per-stream analyze limit for a format (`demux.c:2636-2646`, with the default `analyzeduration`).
#[must_use]
pub fn stream_analyze_us(format: &str) -> i64 {
    match format {
        "flv" => STREAM_ANALYZE_US_FLV,
        "mpeg" | "mpegts" => STREAM_ANALYZE_US_MPEG,
        _ => ANALYZE_US,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn stream_analyze_us_names_the_three_format_limits() {
        assert_eq!(stream_analyze_us("flv"), 90_000_000);
        assert_eq!(stream_analyze_us("mpegts"), 7_000_000);
        assert_eq!(stream_analyze_us("mpeg"), 7_000_000);
        assert_eq!(stream_analyze_us("ac3"), 5_000_000);
    }
}
