// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The HLS playlist writer against the golden playlists of the reference build: the 17 playlists of `corpus/golden/hls*`
//! (rebuilt from their parsed tags in `corpus/golden/hls-tags/`), the three tiny fixture playlists and three
//! multi-segment references (VOD, EVENT, restart at segment 2).

#[path = "common/json.rs"]
mod json;
#[path = "common/json_arr.rs"]
mod json_arr;
#[path = "common/json_get.rs"]
mod json_get;
#[path = "common/paths.rs"]
mod paths;

use json::parse_json;
use paths::fixtures;
use sme_media::hls_playlist::{MediaPlaylist, PlaylistKind, Segment, check_uri, fmp4_playlist, write_media_playlist};
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

/// `3.021333` as microseconds.
fn micros(text: &str) -> u64 {
    let (whole, fraction) = text.split_once('.').expect("six decimals");
    assert_eq!(fraction.len(), 6, "{text}");
    whole.parse::<u64>().expect("seconds") * 1_000_000 + fraction.parse::<u64>().expect("fraction")
}

/// Rebuilds the playlist model from the lines of a playlist text.
fn from_text(text: &str) -> MediaPlaylist {
    let mut playlist = MediaPlaylist {
        version: 0,
        target_duration: None,
        media_sequence: 0,
        kind: PlaylistKind::Vod,
        map: None,
        segments: Vec::new(),
        ended: false,
    };
    let mut pending: Option<u64> = None;
    for line in text.lines() {
        if let Some(v) = line.strip_prefix("#EXT-X-VERSION:") {
            playlist.version = v.parse().expect("version");
        } else if let Some(v) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            playlist.target_duration = Some(v.parse().expect("target"));
        } else if let Some(v) = line.strip_prefix("#EXT-X-MEDIA-SEQUENCE:") {
            playlist.media_sequence = v.parse().expect("sequence");
        } else if let Some(v) = line.strip_prefix("#EXT-X-PLAYLIST-TYPE:") {
            playlist.kind = if v == "EVENT" {
                PlaylistKind::Event
            } else {
                PlaylistKind::Vod
            };
        } else if let Some(v) = line.strip_prefix("#EXT-X-MAP:URI=\"") {
            playlist.map = Some(v.strip_suffix('"').expect("quoted").to_owned());
        } else if let Some(v) = line.strip_prefix("#EXTINF:") {
            pending = Some(micros(v.strip_suffix(',').expect("comma")));
        } else if line == "#EXT-X-ENDLIST" {
            playlist.ended = true;
        } else if !line.starts_with('#') {
            playlist
                .segments
                .push(Segment::new(line, pending.take().expect("EXTINF before the URI")));
        }
    }
    playlist
}

#[test]
fn write_reproduces_every_golden_playlist_from_its_parsed_tags() {
    let tags_dir = repo().join("corpus/golden/hls-tags");
    let mut checked = 0;
    for entry in std::fs::read_dir(&tags_dir).expect("hls-tags") {
        let path = entry.expect("entry").path();
        if path.extension().and_then(|e| e.to_str()) != Some("json") {
            continue;
        }
        let json = parse_json(&std::fs::read_to_string(&path).expect("file")).expect("json");
        assert!(json.get("errors").arr().is_empty());
        let golden = std::fs::read_to_string(repo().join(json.get("source").str().expect("source"))).expect("playlist");

        let mut playlist = MediaPlaylist {
            version: 0,
            target_duration: None,
            media_sequence: 0,
            kind: PlaylistKind::Vod,
            map: None,
            segments: Vec::new(),
            ended: false,
        };
        let mut durations = Vec::new();
        for tag in json.get("tags").arr() {
            let value = tag.get("attributes").get("value").str();
            match tag.get("tag").str().expect("tag") {
                "EXT-X-VERSION" => playlist.version = value.expect("value").parse().expect("number"),
                "EXT-X-TARGETDURATION" => {
                    playlist.target_duration = Some(value.expect("value").parse().expect("number"))
                }
                "EXT-X-MEDIA-SEQUENCE" => playlist.media_sequence = value.expect("value").parse().expect("number"),
                "EXT-X-PLAYLIST-TYPE" => {
                    playlist.kind = if value == Some("EVENT") {
                        PlaylistKind::Event
                    } else {
                        PlaylistKind::Vod
                    }
                }
                "EXT-X-MAP" => playlist.map = tag.get("attributes").get("URI").str().map(str::to_owned),
                "EXTINF" => durations.push(micros(tag.get("attributes").get("duration").str().expect("duration"))),
                "EXT-X-ENDLIST" => playlist.ended = true,
                _ => {}
            }
        }
        for (uri, duration) in json.get("uris").arr().iter().zip(durations) {
            playlist
                .segments
                .push(Segment::new(uri.get("uri").str().expect("uri"), duration));
        }
        assert_eq!(
            write_media_playlist(&playlist).expect("valid"),
            golden,
            "{}",
            path.display()
        );
        checked += 1;
    }
    assert_eq!(checked, 17);
}

#[test]
fn write_reproduces_the_tiny_fixture_and_multi_segment_playlists_from_the_text() {
    let mut files: Vec<PathBuf> = ["h264_aac_mp4", "h264_aac_mkv", "h264_aac_fmp4"]
        .iter()
        .map(|d| fixtures().join("hls").join(d).join("index.m3u8"))
        .collect();
    files.extend(
        ["vod_3x1s", "event_3x1s", "vod_3x1s_start2"]
            .iter()
            .map(|n| fixtures().join(format!("hls/playlists/{n}.m3u8"))),
    );
    for path in files {
        let text = std::fs::read_to_string(&path).expect("playlist");
        assert_eq!(
            write_media_playlist(&from_text(&text)).expect("valid"),
            text,
            "{}",
            path.display()
        );
    }
}

#[test]
fn fmp4_playlist_helper_equals_the_reference_for_the_three_runs() {
    let read =
        |name: &str| std::fs::read_to_string(fixtures().join(format!("hls/playlists/{name}.m3u8"))).expect("playlist");
    let third = [1_000_000; 3];
    let vod = fmp4_playlist(PlaylistKind::Vod, 0, &third, true);
    assert_eq!(write_media_playlist(&vod).expect("valid"), read("vod_3x1s"));
    let event = fmp4_playlist(PlaylistKind::Event, 0, &third, true);
    assert_eq!(write_media_playlist(&event).expect("valid"), read("event_3x1s"));
    let restart = fmp4_playlist(PlaylistKind::Vod, 2, &third, true);
    assert_eq!(write_media_playlist(&restart).expect("valid"), read("vod_3x1s_start2"));
}

#[test]
fn written_playlist_obeys_the_rules_r01_to_r10_for_a_discontinuity_run() {
    // R-01 first line, R-02 version 7 with a map, R-04 EXTINF per segment, R-05 target, R-07 ENDLIST, R-08 sequence,
    // R-09/R-10 discontinuity and a new map.
    let mut playlist = fmp4_playlist(PlaylistKind::Vod, 10, &[6_000_000, 5_400_000, 2_500_000], true);
    playlist.segments[2].discontinuity = true;
    playlist.segments[2].map = Some("init-b.mp4".to_owned());
    let text = write_media_playlist(&playlist).expect("valid");
    let lines: Vec<&str> = text.lines().collect();
    assert_eq!(lines[0], "#EXTM3U");
    assert_eq!(
        lines.iter().filter(|l| l.starts_with("#EXTINF:")).count(),
        playlist.segments.len()
    );
    assert!(lines.contains(&"#EXT-X-VERSION:7") && lines.contains(&"#EXT-X-TARGETDURATION:6"));
    assert!(lines.contains(&"#EXT-X-MEDIA-SEQUENCE:10") && lines.last() == Some(&"#EXT-X-ENDLIST"));
    let at = lines
        .iter()
        .position(|l| *l == "#EXT-X-DISCONTINUITY")
        .expect("discontinuity");
    assert_eq!(lines[at + 1], "#EXT-X-MAP:URI=\"init-b.mp4\"");
    assert_eq!(lines[at + 2], "#EXTINF:2.500000,");
    // A parser that follows the rules reads the same segments back.
    assert_eq!(from_text(&text).segments.len(), 3);
}

#[test]
fn write_hostile_uris_from_the_malformed_cases_are_refused() {
    // Malformed playlists: a file: URI in the map, a subfile: URI as a segment.
    for bad in [
        "file:/nonexistent/sme-h23/secret",
        "subfile,,start,0,end,0,,:file:/nonexistent/x",
        "http://example.invalid/x.mp4",
    ] {
        assert!(check_uri(bad).is_err(), "{bad}");
        let mut playlist = fmp4_playlist(PlaylistKind::Vod, 0, &[1_000_000], true);
        playlist.map = Some(bad.to_owned());
        assert!(write_media_playlist(&playlist).is_err());
        let mut playlist = fmp4_playlist(PlaylistKind::Vod, 0, &[1_000_000], true);
        playlist.segments[0].uri = bad.to_owned();
        assert!(write_media_playlist(&playlist).is_err());
    }
}
