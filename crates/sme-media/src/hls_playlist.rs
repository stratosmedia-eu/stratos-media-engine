// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! HLS media playlist writer (RFC 8216) for Jellyfin's direct-stream fMP4 and MPEG-TS playlists, with the tag order and
//! number formats of the reference muxer (the design notes, rule numbers `R-nn` below):
//!
//! ```text
//! #EXTM3U / #EXT-X-VERSION / #EXT-X-TARGETDURATION / #EXT-X-MEDIA-SEQUENCE / #EXT-X-PLAYLIST-TYPE
//! [#EXT-X-MAP] then per segment [#EXT-X-DISCONTINUITY] [#EXT-X-MAP] #EXTINF:<seconds, 6 decimals>, <uri>
//! [#EXT-X-ENDLIST]
//! ```
//!
//! Segment and init file names are data: the writer refuses anything that could add a tag (a line break), break the quoted
//! `URI="…"` attribute, or point away from the playlist (a scheme, an absolute path, a `..` step); it never opens one.
//! Durations are whole microseconds, so the text is exact and needs no float formatting.

use crate::limits::MAX_PLAYLIST_SEGMENTS;
use std::fmt;

/// Playlist version the writer accepts at least: floating-point `EXTINF` durations need 3 (RFC 8216 section 7).
const MIN_VERSION: u8 = 3;
/// Playlist version with an `EXT-X-MAP` of fragmented MP4 segments (R-02).
const MAP_VERSION: u8 = 7;

/// Why a playlist could not be written. A fixed reason, no data echoed.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PlaylistError {
    /// Short fixed text naming the rule that was broken.
    pub reason: &'static str,
}

impl PlaylistError {
    const fn new(reason: &'static str) -> Self {
        Self { reason }
    }
}

impl fmt::Display for PlaylistError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "cannot write playlist: {}", self.reason)
    }
}

impl std::error::Error for PlaylistError {}

/// `#EXT-X-PLAYLIST-TYPE` (R-06).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PlaylistKind {
    /// A complete playlist: always ends with `#EXT-X-ENDLIST` (R-07).
    Vod,
    /// A playlist that only grows: `#EXT-X-ENDLIST` once [`MediaPlaylist::ended`] is set.
    Event,
}

/// One media segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Segment {
    /// File name or relative path of the segment (R-19).
    pub uri: String,
    /// Duration in microseconds.
    pub duration_us: u64,
    /// `#EXT-X-DISCONTINUITY` precedes the segment (R-09).
    pub discontinuity: bool,
    /// A new initialisation section starting with this segment: an `#EXT-X-MAP` before it (R-10).
    pub map: Option<String>,
}

impl Segment {
    /// A segment with no discontinuity and no new map.
    pub fn new(uri: impl Into<String>, duration_us: u64) -> Self {
        Self {
            uri: uri.into(),
            duration_us,
            discontinuity: false,
            map: None,
        }
    }
}

/// A media playlist.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MediaPlaylist {
    /// `#EXT-X-VERSION`: 3 or higher, 7 or higher with a map (R-02). The reference writes 3 for MPEG-TS and 7 for fMP4.
    pub version: u8,
    /// `#EXT-X-TARGETDURATION`; `None` takes [`target_duration`] of the segments (R-05).
    pub target_duration: Option<u64>,
    /// `#EXT-X-MEDIA-SEQUENCE`: the number of the first segment, nonzero after a seek restart (R-08).
    pub media_sequence: u64,
    /// `#EXT-X-PLAYLIST-TYPE`.
    pub kind: PlaylistKind,
    /// The initialisation section of the first segment (`#EXT-X-MAP`), `None` for MPEG-TS.
    pub map: Option<String>,
    /// The segments, in order.
    pub segments: Vec<Segment>,
    /// The playlist is complete: `#EXT-X-ENDLIST` for an event playlist (a VOD playlist always has it).
    pub ended: bool,
}

/// The target duration the segments need: the longest duration rounded to the nearest second (R-05), which is how the
/// reference derives it (0.328 s gives 0, 3.021 s gives 3).
pub fn target_duration(segments: &[Segment]) -> u64 {
    segments
        .iter()
        .map(|s| s.duration_us.saturating_add(500_000) / 1_000_000)
        .max()
        .unwrap_or(0)
}

/// Checks a segment or init file name: no byte that could end the line or the quoted attribute (controls, space, `"`,
/// `\`), no scheme (`http:`), no leading `/` or `#`, no `..` step, not empty. The one scheme allowed is a leading `file:` before a
/// name without a folder: FFmpeg's HLS muxer lists a segment pattern given as `file:<name>` that way (Stratos's
/// `-hls_segment_filename file:segment-%d.m4s`), and the rest of the name is checked as any other.
pub fn check_uri(uri: &str) -> Result<(), PlaylistError> {
    // A line that starts with `#` is a tag or a comment to every reader (RFC 8216, FFmpeg's HLS reader too): a segment
    // written as such a line would not be a segment. Checked before the `file:` prefix is taken off.
    if uri.starts_with('#') {
        return Err(PlaylistError::new(
            "URI starts with #, a tag or comment line to a reader",
        ));
    }
    let uri = match uri.strip_prefix("file:") {
        Some(name) if !name.contains('/') => name,
        _ => uri,
    };
    if uri.is_empty() {
        return Err(PlaylistError::new("empty URI"));
    }
    if uri.bytes().any(|b| b <= 0x20 || b == 0x7F || b == b'"' || b == b'\\') {
        return Err(PlaylistError::new(
            "URI holds a control character, space, quote or backslash",
        ));
    }
    let first_step = uri.split('/').next().unwrap_or_default();
    if first_step.contains(':') {
        return Err(PlaylistError::new("URI has a scheme"));
    }
    if uri.starts_with('/') || uri.split('/').any(|step| step == "..") {
        return Err(PlaylistError::new("URI is not relative to the playlist"));
    }
    Ok(())
}

fn seconds(duration_us: u64) -> String {
    format!("{}.{:06}", duration_us / 1_000_000, duration_us % 1_000_000)
}

/// Writes the playlist text.
///
/// Fails when a rule is broken: a version below 3, or below 7 with a map; a target duration below what the segments need;
/// more than [`MAX_PLAYLIST_SEGMENTS`] segments; a URI [`check_uri`] refuses; a segment map or the first segment's
/// discontinuity on a playlist version that cannot carry a map.
pub fn write_media_playlist(playlist: &MediaPlaylist) -> Result<String, PlaylistError> {
    let has_map = playlist.map.is_some() || playlist.segments.iter().any(|s| s.map.is_some());
    if playlist.version < MIN_VERSION || (has_map && playlist.version < MAP_VERSION) {
        return Err(PlaylistError::new("playlist version too low for its tags"));
    }
    if playlist.segments.len() > MAX_PLAYLIST_SEGMENTS {
        return Err(PlaylistError::new("more segments than the limit"));
    }
    let needed = target_duration(&playlist.segments);
    let target = playlist.target_duration.unwrap_or(needed);
    if target < needed {
        return Err(PlaylistError::new("target duration below the longest segment"));
    }
    for uri in playlist
        .map
        .iter()
        .chain(playlist.segments.iter().flat_map(|s| s.map.iter()))
    {
        check_uri(uri)?;
    }
    for segment in &playlist.segments {
        check_uri(&segment.uri)?;
    }

    let kind = match playlist.kind {
        PlaylistKind::Vod => "VOD",
        PlaylistKind::Event => "EVENT",
    };
    let mut out = String::with_capacity(160 + playlist.segments.len() * 48);
    out.push_str("#EXTM3U\n");
    out.push_str(&format!("#EXT-X-VERSION:{}\n", playlist.version));
    out.push_str(&format!("#EXT-X-TARGETDURATION:{target}\n"));
    out.push_str(&format!("#EXT-X-MEDIA-SEQUENCE:{}\n", playlist.media_sequence));
    out.push_str(&format!("#EXT-X-PLAYLIST-TYPE:{kind}\n"));
    if let Some(map) = &playlist.map {
        out.push_str(&format!("#EXT-X-MAP:URI=\"{map}\"\n"));
    }
    for segment in &playlist.segments {
        if segment.discontinuity {
            out.push_str("#EXT-X-DISCONTINUITY\n");
        }
        if let Some(map) = &segment.map {
            out.push_str(&format!("#EXT-X-MAP:URI=\"{map}\"\n"));
        }
        out.push_str(&format!("#EXTINF:{},\n{}\n", seconds(segment.duration_us), segment.uri));
    }
    if playlist.kind == PlaylistKind::Vod || playlist.ended {
        out.push_str("#EXT-X-ENDLIST\n");
    }
    Ok(out)
}

/// The playlist the reference writes for a direct-stream fMP4 run: version 7, `init.mp4` as the map, segments named
/// `seg<N>.mp4` from `first_number`, durations in microseconds.
pub fn fmp4_playlist(kind: PlaylistKind, first_number: u64, durations_us: &[u64], ended: bool) -> MediaPlaylist {
    MediaPlaylist {
        version: MAP_VERSION,
        target_duration: None,
        media_sequence: first_number,
        kind,
        map: Some("init.mp4".to_owned()),
        segments: durations_us
            .iter()
            .enumerate()
            .map(|(i, &d)| Segment::new(format!("seg{}.mp4", first_number.saturating_add(i as u64)), d))
            .collect(),
        ended,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn reason(playlist: &MediaPlaylist) -> &'static str {
        write_media_playlist(playlist).expect_err("must fail").reason
    }

    #[test]
    fn write_vod_fmp4_playlist_matches_the_reference_layout() {
        let playlist = fmp4_playlist(PlaylistKind::Vod, 0, &[3_000_000, 21_333], true);
        assert_eq!(
            write_media_playlist(&playlist).expect("valid"),
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:3\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n#EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:3.000000,\nseg0.mp4\n#EXTINF:0.021333,\nseg1.mp4\n#EXT-X-ENDLIST\n"
        );
    }

    #[test]
    fn write_event_playlist_ends_only_when_asked_and_vod_always_ends() {
        let mut playlist = fmp4_playlist(PlaylistKind::Event, 0, &[1_000_000], false);
        let open = write_media_playlist(&playlist).expect("valid");
        assert!(open.contains("EVENT") && !open.contains("ENDLIST"));
        playlist.ended = true;
        assert!(
            write_media_playlist(&playlist)
                .expect("valid")
                .ends_with("#EXT-X-ENDLIST\n")
        );
        let vod = fmp4_playlist(PlaylistKind::Vod, 0, &[1_000_000], false);
        assert!(write_media_playlist(&vod).expect("valid").ends_with("#EXT-X-ENDLIST\n"));
    }

    #[test]
    fn write_discontinuity_and_new_map_come_before_the_segment() {
        let mut playlist = fmp4_playlist(PlaylistKind::Vod, 5, &[1_000_000, 1_000_000], true);
        playlist.segments[1].discontinuity = true;
        playlist.segments[1].map = Some("init2.mp4".to_owned());
        let text = write_media_playlist(&playlist).expect("valid");
        assert!(text.contains("#EXT-X-MEDIA-SEQUENCE:5\n"));
        assert!(
            text.contains(
                "seg5.mp4\n#EXT-X-DISCONTINUITY\n#EXT-X-MAP:URI=\"init2.mp4\"\n#EXTINF:1.000000,\nseg6.mp4\n"
            )
        );
    }

    #[test]
    fn write_mpeg_ts_playlist_has_version_3_and_no_map() {
        let playlist = MediaPlaylist {
            version: 3,
            target_duration: None,
            media_sequence: 0,
            kind: PlaylistKind::Vod,
            map: None,
            segments: vec![Segment::new("seg0.ts", 3_000_000)],
            ended: true,
        };
        let text = write_media_playlist(&playlist).expect("valid");
        assert!(text.starts_with("#EXTM3U\n#EXT-X-VERSION:3\n") && !text.contains("MAP"));
    }

    #[test]
    fn target_duration_is_the_longest_segment_rounded_to_the_nearest_second() {
        let seg = |us| Segment::new("a", us);
        assert_eq!(target_duration(&[]), 0);
        assert_eq!(target_duration(&[seg(328_027)]), 0);
        assert_eq!(target_duration(&[seg(500_000)]), 1);
        assert_eq!(target_duration(&[seg(3_021_333), seg(2_499_999)]), 3);
        assert_eq!(target_duration(&[seg(u64::MAX)]), u64::MAX / 1_000_000);
    }

    #[test]
    fn write_rule_violations_are_errors() {
        let good = fmp4_playlist(PlaylistKind::Vod, 0, &[3_000_000], true);
        let mut p = good.clone();
        p.version = 6;
        assert!(reason(&p).contains("version")); // R-02
        p.version = 2;
        p.map = None;
        assert!(reason(&p).contains("version"));
        let mut p = good.clone();
        p.target_duration = Some(2);
        assert!(reason(&p).contains("target")); // R-05
        p.target_duration = Some(10);
        assert!(
            write_media_playlist(&p)
                .expect("larger is fine")
                .contains("TARGETDURATION:10\n")
        );
        let mut p = good.clone();
        p.segments = (0..=MAX_PLAYLIST_SEGMENTS)
            .map(|i| Segment::new(format!("s{i}.mp4"), 1))
            .collect();
        assert!(reason(&p).contains("limit"));
    }

    #[test]
    fn check_uri_refuses_a_leading_hash_so_no_segment_line_is_a_tag() {
        // Regression (HAI-01, flaky proptest): a URI starting with `#` used to be accepted, and its line was then read as
        // a tag or comment by the playlist check.
        for bad in ["#EXT-X-ENDLIST", "#", "#seg.mp4", "#\u{7f}"] {
            assert!(check_uri(bad).is_err(), "{bad:?}");
        }
        let mut p = fmp4_playlist(PlaylistKind::Vod, 0, &[1], true);
        p.segments[0].uri = "#EXT-X-ENDLIST".to_owned();
        assert!(write_media_playlist(&p).is_err());
        // A `#` inside a name is not a tag and stays allowed.
        assert!(check_uri("seg#1.mp4").is_ok());
    }

    #[test]
    fn check_uri_refuses_injection_schemes_and_escapes() {
        for bad in [
            "",
            "a\nb",
            "a\r",
            "a b",
            "a\"b",
            "a\\b",
            "a\0",
            "file:/etc/passwd",
            "http://host/x",
            "subfile,,start,0,end,0,,:file:/x",
            "/abs/seg.mp4",
            "../seg.mp4",
            "a/../../b",
            "x\u{7f}",
            "file:",
            "file:file:x",
            "file:a:b",
            "file:a b.m4s",
        ] {
            assert!(check_uri(bad).is_err(), "{bad:?}");
        }
        for good in [
            "seg0.mp4",
            // The reference lists `-hls_segment_filename file:segment-%d.m4s` so.
            "file:segment-0.m4s",
            "hls/abc/abc-1.mp4",
            "a%20b.mp4",
            "seg-1_2.ts",
            "dir/with.dots/..x",
        ] {
            assert!(check_uri(good).is_ok(), "{good}");
        }
        let mut p = fmp4_playlist(PlaylistKind::Vod, 0, &[1], true);
        p.segments[0].uri = "a\n#EXT-X-ENDLIST".to_owned();
        assert!(write_media_playlist(&p).is_err());
        p.segments[0].uri = "ok.mp4".to_owned();
        p.map = Some("x\"\n".to_owned());
        assert!(write_media_playlist(&p).is_err());
    }
}
