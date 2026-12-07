// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Named limits for the probe and demux code (security.md: every limit is a named constant with its reason; exceeding one
//! is a normal malformed-file result). Values are those of the design notes and
//! `corpus/golden/specs/limits.json`; the ones marked "proposal" have no source in the repository yet.

/// A metadata box or element read whole (moov, Info, Tracks, Tags, stsd, CodecPrivate, ftyp) may not be larger: it
/// would be loaded into memory (security.md "64 MB").
pub const MAX_METADATA_BOX_SIZE: u64 = 64 * 1024 * 1024;

/// Nesting of boxes and master elements; FFmpeg's own EBML limit is 16 (PROBE-R4 §3.3), its MOV limit 10.
pub const MAX_CONTAINER_DEPTH: usize = 16;

/// `trak` boxes and `TrackEntry` elements per file; more than any media server file has (security.md).
pub const MAX_TRACKS: usize = 128;

/// Boxes of the MP4 box list and elements of an EBML element list held in memory at once (PROBE-08): a
/// node is about 72 bytes, so the list stays near 18 MB, under [`MAX_PROBE_MEMORY_PER_FILE`]; a real file has far
/// fewer (two hours of 2-second fMP4 fragments are about 22,000 boxes). The Matroska probe lists one level at a time
/// (`matroska::ebml::children`), never every block of every cluster.
pub const MAX_BOXES: usize = 250_000;

/// Entries of one sample table, `trun` or cue list; a two-hour film at 24 fps has about 172,800 samples (security.md).
pub const MAX_INDEX_ENTRIES: u64 = 1_000_000;

/// Bytes of one subtitle line (SRT, ASS dialogue, WebVTT cue text) (security.md "4096").
pub const MAX_SUBTITLE_LINE_BYTES: usize = 4096;

/// Text lines of one subtitle cue (SRT, WebVTT); proposal: a cue has a few lines, and without a bound a file
/// with no blank line would keep every line in memory (about 32 bytes per line besides the text).
pub const MAX_CUE_LINES: usize = 1_000;

/// `Style:` lines of one ASS script; proposal: real scripts have dozens, and each style is kept in memory.
pub const MAX_ASS_STYLES: usize = 10_000;

/// Cues read from one subtitle file; proposal: a film has a few thousand, the rest is margin.
pub const MAX_SUBTITLE_CUES: usize = 100_000;

/// Memory the probe holds for one open file (tables, cues, playlist text); proposal, to be measured with the CORPUS-04 bench.
pub const MAX_PROBE_MEMORY_PER_FILE: u64 = 64 * 1024 * 1024;

/// `#EXTINF` entries in one playlist; proposal: a two-hour VOD with 6 s segments has 1,200.
pub const MAX_PLAYLIST_SEGMENTS: usize = 100_000;

/// EBML element ID length in bytes (RFC 8794: 1 to 4).
pub const MAX_ELEMENT_ID_BYTES: usize = 4;

/// EBML size field length in bytes (RFC 8794: 1 to 8).
pub const MAX_VINT_BYTES: usize = 8;

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn values_match_the_limits_spec() {
        assert_eq!(MAX_METADATA_BOX_SIZE, 67_108_864);
        assert_eq!(MAX_CONTAINER_DEPTH, 16);
        assert_eq!(MAX_TRACKS, 128);
        assert_eq!(MAX_INDEX_ENTRIES, 1_000_000);
        assert_eq!(MAX_BOXES, 250_000);
        assert_eq!((MAX_CUE_LINES, MAX_ASS_STYLES), (1_000, 10_000));
        assert_eq!(MAX_SUBTITLE_LINE_BYTES, 4096);
        assert_eq!(MAX_SUBTITLE_CUES, 100_000);
        assert_eq!(MAX_PROBE_MEMORY_PER_FILE, 67_108_864);
        assert_eq!(MAX_PLAYLIST_SEGMENTS, 100_000);
        assert_eq!((MAX_ELEMENT_ID_BYTES, MAX_VINT_BYTES), (4, 8));
    }
}
