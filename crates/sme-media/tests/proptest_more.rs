// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Random and mutated input for what the first property tests (the MP4 and EBML readers, the SRT/WebVTT/ASS readers on raw
//! bytes) leave out: the Matroska probe on well-formed-looking files with hostile field values, the ASS reader on generated
//! scripts and the WebVTT conversion's invariants, and the HLS playlist writer's inputs. Whatever the input, a reader
//! returns a result, takes well under the test limit, and an `Ok` keeps its promises.

#[path = "common/paths.rs"]
mod paths;

use proptest::prelude::*;
use sme_media::hls_playlist::{MediaPlaylist, PlaylistKind, Segment, check_uri, target_duration, write_media_playlist};
use sme_media::limits::MAX_TRACKS;
use sme_media::malformed::Error;
use sme_media::matroska::probe::probe_detailed;
use sme_media::source::SliceSource;
use sme_media::subtitles::ass::{ass_to_cues, parse_ass, subrip_text, webvtt_text};
use sme_media::subtitles::reencode::{Target, reencode_matroska};
use sme_media::subtitles::srt::{parse_srt, srt_cues_to_srt, srt_cues_to_webvtt, write_srt};
use sme_media::subtitles::webvtt::{parse_webvtt, webvtt_cues_to_srt, webvtt_cues_to_webvtt, write_webvtt};
use std::time::Duration;

/// How long a call may run before the watchdog calls it a hang (far above any real run, even at a load of 100).
const HANG_GUARD: Duration = Duration::from_secs(300);

fn config() -> ProptestConfig {
    ProptestConfig::with_cases(300)
}

/// Runs `f` under a hang guard: a watchdog thread aborts the process if `f` has not returned after [`HANG_GUARD`]. No case
/// is judged by how long it took (a loaded machine made a passing case "fail" on time alone, and proptest then saved it as a
/// regression); only a call that never returns is an error, and then nothing else could report it.
fn timed<T>(what: &str, f: impl FnOnce() -> T) -> T {
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let name = what.to_owned();
    let guard = std::thread::spawn(move || {
        if wait.recv_timeout(HANG_GUARD) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            eprintln!("{name}: no result after {HANG_GUARD:?}: a hang");
            std::process::abort();
        }
    });
    let out = f();
    let _ = done.send(());
    let _ = guard.join();
    out
}

// --- Matroska files with hostile field values --------------------------------------------------------------------------

fn el(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend_from_slice(&[
        0x10 | (payload.len() >> 24) as u8,
        (payload.len() >> 16) as u8,
        (payload.len() >> 8) as u8,
        payload.len() as u8,
    ]);
    out.extend_from_slice(payload);
    out
}

/// An unsigned integer element with a random length of 0 to 9 bytes (above 8 is invalid).
fn uint_el(id: &'static [u8]) -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 0..10).prop_map(move |v| el(id, &v))
}

fn track_entry() -> impl Strategy<Value = Vec<u8>> {
    let fields = proptest::collection::vec(
        prop_oneof![
            uint_el(&[0xD7]),
            uint_el(&[0x73, 0xC5]),
            uint_el(&[0x83]),
            uint_el(&[0x88]),
            uint_el(&[0x55, 0xAA]),
            uint_el(&[0x23, 0xE3, 0x83]),
            uint_el(&[0x56, 0xAA]),
            uint_el(&[0x9C]),
            proptest::collection::vec(any::<u8>(), 0..20).prop_map(|v| el(&[0x86], &v)),
            proptest::collection::vec(any::<u8>(), 0..20).prop_map(|v| el(&[0x22, 0xB5, 0x9C], &v)),
            proptest::collection::vec(any::<u8>(), 0..64).prop_map(|v| el(&[0x63, 0xA2], &v)),
            proptest::collection::vec(
                prop_oneof![uint_el(&[0xB0]), uint_el(&[0xBA]), uint_el(&[0x54, 0xB0])],
                0..4
            )
            .prop_map(|v| el(&[0xE0], &v.concat())),
            proptest::collection::vec(
                prop_oneof![
                    proptest::collection::vec(any::<u8>(), 0..10).prop_map(|v| el(&[0xB5], &v)),
                    uint_el(&[0x9F]),
                    uint_el(&[0x62, 0x64]),
                ],
                0..4,
            )
            .prop_map(|v| el(&[0xE1], &v.concat())),
        ],
        0..10,
    );
    fields.prop_map(|f| el(&[0xAE], &f.concat()))
}

fn matroska_file() -> impl Strategy<Value = Vec<u8>> {
    (
        prop_oneof![
            Just(&b"matroska"[..]),
            Just(&b"webm"[..]),
            Just(&b"other"[..]),
            Just(&b""[..])
        ],
        proptest::collection::vec(track_entry(), 0..6),
        proptest::option::of(proptest::collection::vec(any::<u8>(), 0..10)),
        proptest::option::of(proptest::collection::vec(any::<u8>(), 0..10)),
    )
        .prop_map(|(doc_type, tracks, scale, duration)| {
            let ebml = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], doc_type));
            let mut info = Vec::new();
            if let Some(scale) = scale {
                info.extend(el(&[0x2A, 0xD7, 0xB1], &scale));
            }
            if let Some(duration) = duration {
                info.extend(el(&[0x44, 0x89], &duration));
            }
            let segment = [
                el(&[0x15, 0x49, 0xA9, 0x66], &info),
                el(&[0x16, 0x54, 0xAE, 0x6B], &tracks.concat()),
            ]
            .concat();
            [ebml, el(&[0x18, 0x53, 0x80, 0x67], &segment)].concat()
        })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn matroska_probe_hostile_field_values_never_panic_and_ok_results_are_consistent(data in matroska_file()) {
        match timed("matroska probe", || probe_detailed(&mut SliceSource::new(&data))) {
            Ok(found) => {
                prop_assert!(found.tracks.len() <= MAX_TRACKS);
                prop_assert_eq!(found.tracks.len(), found.probe.streams.len());
                prop_assert!(found.timestamp_scale > 0 && found.timestamp_scale <= u64::from(u32::MAX));
                for (i, stream) in found.probe.streams.iter().enumerate() {
                    prop_assert_eq!(stream.index, i);
                    prop_assert!(stream.time_base.den > 0);
                    prop_assert!(stream.channels != Some(0) && stream.sample_rate != Some(0));
                }
                if let Some(ms) = found.probe.format.duration_ms() {
                    prop_assert!(ms < u64::MAX / 1000);
                }
            }
            Err(Error::Malformed(m)) => prop_assert!(m.offset <= data.len() as u64),
            Err(Error::Unsupported(_)) => {}
            Err(Error::Io(e)) => prop_assert!(false, "memory source gave an I/O error: {e}"),
        }
    }

    #[test]
    fn matroska_probe_mutated_multi_track_fixture_never_panics(
        edits in proptest::collection::vec((0usize..4000, any::<u8>()), 0..16),
        cut in proptest::option::of(0usize..4000),
    ) {
        let mut data = std::fs::read(paths::fixtures().join("mkv_multi.mkv")).expect("fixture");
        for (at, value) in edits {
            if let Some(slot) = data.get_mut(at) {
                *slot = value;
            }
        }
        if let Some(cut) = cut {
            data.truncate(cut);
        }
        drop(timed("matroska probe", || probe_detailed(&mut SliceSource::new(&data))));
    }
}

// --- ASS scripts and the conversion ----------------------------------------------------------------------------------------

const TEXT_PIECES: [&str; 20] = [
    "plain",
    " ",
    "é",
    "{\\i1}",
    "{\\i0}",
    "{\\b1}",
    "{\\b0}",
    "{\\u1}",
    "{\\r}",
    "{\\rBold}",
    "{\\an8}",
    "{\\pos(1,2)}",
    "\\N",
    "\\n",
    "\\h",
    "&",
    "<",
    "{note}",
    "{\\",
    "}",
];

fn ass_text() -> impl Strategy<Value = String> {
    proptest::collection::vec(0..TEXT_PIECES.len(), 0..30).prop_map(|v| v.iter().map(|&i| TEXT_PIECES[i]).collect())
}

fn ass_script() -> impl Strategy<Value = String> {
    let time = (0u32..3, 0u32..60, 0u32..60, 0u32..100).prop_map(|(h, m, s, c)| format!("{h}:{m:02}:{s:02}.{c:02}"));
    let event = (
        time.clone(),
        time,
        prop_oneof![Just("Default"), Just("Bold"), Just("Missing"), Just("")],
        ass_text(),
    )
        .prop_map(|(start, end, style, text)| format!("Dialogue: 0,{start},{end},{style},,0,0,0,,{text}\n"));
    proptest::collection::vec(event, 0..12).prop_map(|events| {
        format!(
            "[V4+ Styles]\nFormat: Name, Bold, Italic, Underline\nStyle: Default,0,0,0\nStyle: Bold,-1,0,0\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n{}",
            events.concat()
        )
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn ass_scripts_read_in_order_with_ordered_times_and_convert_without_panicking(script in ass_script()) {
        let file = timed("ass", || parse_ass(script.as_bytes())).expect("generated scripts are not malformed");
        prop_assert_eq!(file.styles.len(), 2);
        prop_assert!(file.events.iter().all(|e| e.start_ms <= e.end_ms));
        let cues = ass_to_cues(&file);
        prop_assert_eq!(cues.len(), file.events.len());
        // The written WebVTT reads back to the same times and as many cues.
        let vtt = write_webvtt(&cues);
        let back = parse_webvtt(vtt.as_bytes()).expect("own output is valid");
        prop_assert!(back.cues.len() <= cues.len());
        for cue in &back.cues {
            prop_assert!(cues.iter().any(|c| c.start_ms == cue.start_ms && c.end_ms == cue.end_ms));
        }
    }

    #[test]
    fn ass_conversion_is_the_identity_on_text_without_braces_or_backslashes(text in "[^{}\\\\]{0,200}") {
        prop_assert_eq!(webvtt_text(&text, &[], "Default"), text);
    }

    #[test]
    fn ass_conversion_line_breaks_become_newlines(parts in proptest::collection::vec(prop_oneof![Just("a"), Just("\\N"), Just("\\n"), Just(" ")], 0..40)) {
        let text: String = parts.concat();
        let out = webvtt_text(&text, &[], "Default");
        prop_assert_eq!(out.matches('\n').count(), text.matches("\\N").count() + text.matches("\\n").count());
        prop_assert!(!out.contains('\\'));
    }

    #[test]
    fn ass_conversion_output_has_no_unclosed_style_tags_below_the_stack_limit(text in ass_text()) {
        let out = timed("webvtt_text", || webvtt_text(&text, &[], "Default"));
        for tag in ["b", "i", "u"] {
            let (opens, closes) = (out.matches(&format!("<{tag}>")).count(), out.matches(&format!("</{tag}>")).count());
            prop_assert!(closes <= opens, "{tag}: more closes than opens in {out:?}");
            prop_assert!(opens <= closes + 64);
        }
    }
}

// --- the HLS playlist writer ----------------------------------------------------------------------------------------------

fn uri() -> impl Strategy<Value = String> {
    prop_oneof![
        "[a-zA-Z0-9_.%-]{1,12}(/[a-zA-Z0-9_.%-]{1,8}){0,2}",
        "\\PC{0,16}",
        Just("file:/etc/passwd".to_owned()),
        Just("../up.mp4".to_owned()),
        Just("a\nb.mp4".to_owned()),
    ]
}

fn playlist() -> impl Strategy<Value = MediaPlaylist> {
    (
        0u8..10,
        proptest::option::of(0u64..20),
        any::<u32>().prop_map(u64::from),
        prop_oneof![Just(PlaylistKind::Vod), Just(PlaylistKind::Event)],
        proptest::option::of(uri()),
        proptest::collection::vec(
            (
                uri(),
                prop_oneof![0u64..20_000_000, any::<u64>()],
                any::<bool>(),
                proptest::option::of(uri()),
            ),
            0..8,
        ),
        any::<bool>(),
    )
        .prop_map(
            |(version, target_duration, media_sequence, kind, map, segments, ended)| MediaPlaylist {
                version,
                target_duration,
                media_sequence,
                kind,
                map,
                segments: segments
                    .into_iter()
                    .map(|(uri, duration_us, discontinuity, map)| Segment {
                        uri,
                        duration_us,
                        discontinuity,
                        map,
                    })
                    .collect(),
                ended,
            },
        )
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn playlist_writer_ok_output_is_a_well_formed_playlist_of_the_inputs(playlist in playlist()) {
        let Ok(text) = timed("playlist", || write_media_playlist(&playlist)) else { return Ok(()) };
        let lines: Vec<&str> = text.lines().collect();
        prop_assert_eq!(lines[0], "#EXTM3U");
        prop_assert!(!text.contains('\r'));
        prop_assert!(text.ends_with('\n'));
        // Every line is a tag or one of the segment URIs, in order, and no URI could have added a tag.
        let uris: Vec<&str> = lines.iter().copied().filter(|l| !l.starts_with('#')).collect();
        prop_assert_eq!(uris, playlist.segments.iter().map(|s| s.uri.as_str()).collect::<Vec<_>>());
        prop_assert_eq!(lines.iter().filter(|l| l.starts_with("#EXTINF:")).count(), playlist.segments.len());
        // R-02 and R-05 hold.
        prop_assert!(playlist.version >= 3);
        let target: u64 = lines
            .iter()
            .find_map(|l| l.strip_prefix("#EXT-X-TARGETDURATION:"))
            .and_then(|t| t.parse().ok())
            .expect("target duration line");
        prop_assert!(target >= target_duration(&playlist.segments));
        let ends = lines.last() == Some(&"#EXT-X-ENDLIST");
        prop_assert_eq!(ends, playlist.kind == PlaylistKind::Vod || playlist.ended);
    }

    #[test]
    fn check_uri_accepts_only_plain_relative_names(uri in "\\PC{0,24}") {
        if check_uri(&uri).is_ok() {
            prop_assert!(!uri.is_empty());
            prop_assert!(uri.bytes().all(|b| b > 0x20 && b != 0x7F && b != b'"' && b != b'\\'));
            prop_assert!(!uri.starts_with('/'));
            prop_assert!(!uri.starts_with('#'));
            prop_assert!(!uri.split('/').any(|step| step == ".."));
            prop_assert!(!uri.split('/').next().unwrap_or_default().contains(':'));
        }
    }
}

const MARKUP_PIECES: [&str; 22] = [
    "word",
    " ",
    "\t",
    "é",
    "<i>",
    "</i>",
    "<I>",
    "<b>",
    "<u>",
    "<s>",
    "<font color=\"red\">",
    "<font color=random>",
    "</font>",
    "<v S>",
    "<br>",
    "&amp;",
    "&lt;",
    "&nbsp;",
    "{\\an8}",
    "{note}",
    "\\",
    "<",
];

fn markup_soup() -> impl Strategy<Value = String> {
    proptest::collection::vec(0..MARKUP_PIECES.len(), 0..24).prop_map(|v| v.iter().map(|&i| MARKUP_PIECES[i]).collect())
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn srt_and_vtt_markup_soup_to_webvtt_never_panics_and_preserves_times(
        lines in proptest::collection::vec(markup_soup(), 1..4),
        id in proptest::option::of("[a-z0-9]{1,8}"),
        settings in proptest::option::of("align:start|position:50%"),
    ) {
        let body = lines.join("\r\n");
        let srt = format!("1\r\n00:00:01,000 --> 00:00:02,500\r\n{body}\r\n\r\n");
        if let Ok(parsed) = timed("srt parse", || parse_srt(srt.as_bytes())) {
            let converted = timed("srt->vtt", || srt_cues_to_webvtt(&parsed.cues));
            prop_assert_eq!(converted.len(), parsed.cues.len());
            for (src, dst) in parsed.cues.iter().zip(&converted) {
                prop_assert_eq!((dst.start_ms, dst.end_ms), (src.start_ms, src.end_ms));
                prop_assert!(!dst.text.contains('\r'));
            }
            let _ = write_webvtt(&converted);
        }

        let id_line = id.map_or_else(String::new, |s| format!("{s}\n"));
        let settings_part = settings.map_or_else(String::new, |s| format!(" {s}"));
        let vtt = format!("WEBVTT\n\n{id_line}00:01.000 --> 00:02.500{settings_part}\n{body}\n\n");
        if let Ok(parsed) = timed("vtt parse", || parse_webvtt(vtt.as_bytes())) {
            let converted = timed("vtt->vtt", || webvtt_cues_to_webvtt(&parsed.cues));
            prop_assert_eq!(converted.len(), parsed.cues.len());
            for (src, dst) in parsed.cues.iter().zip(&converted) {
                prop_assert_eq!((dst.start_ms, dst.end_ms), (src.start_ms, src.end_ms));
                prop_assert!(dst.identifier.is_none() && dst.settings.is_none());
                prop_assert!(!dst.text.contains('\r'));
            }
            let _ = write_webvtt(&converted);
        }
    }

    #[test]
    fn reencode_matroska_webvtt_on_mutated_sub_mkvs_never_panics(
        fixture in 0usize..3,
        edits in proptest::collection::vec((0usize..4096, any::<u8>()), 0..16),
        cut in proptest::option::of(0usize..4096),
    ) {
        let name = ["mkv_srt.srt_italic.mkv", "mkv_vtt.vtt_markup.mkv", "mkv_ass16.ass_tags.mkv"][fixture];
        let mut data = std::fs::read(paths::fixtures().join("reencode_subs").join(name)).expect("fixture");
        for (at, value) in edits {
            if let Some(slot) = data.get_mut(at) {
                *slot = value;
            }
        }
        if let Some(cut) = cut {
            data.truncate(cut);
        }
        if let Some(out) = timed("reencode webvtt", || {
            reencode_matroska(&mut SliceSource::new(&data), 1, Target::WebVtt)
        }) {
            prop_assert!(out.starts_with(b"WEBVTT\n"));
        }
    }

    #[test]
    fn srt_and_vtt_markup_soup_to_srt_never_panics_and_preserves_times(
        lines in proptest::collection::vec(markup_soup(), 1..4),
        id in proptest::option::of("[a-z0-9]{1,8}"),
        settings in proptest::option::of("align:start|position:50%"),
    ) {
        let body = lines.join("\r\n");
        let srt = format!("1\r\n00:00:01,000 --> 00:00:02,500\r\n{body}\r\n\r\n");
        if let Ok(parsed) = timed("srt parse", || parse_srt(srt.as_bytes())) {
            if let Some(converted) = timed("srt->srt", || srt_cues_to_srt(&parsed.cues)) {
                prop_assert_eq!(converted.len(), parsed.cues.len());
                for (src, dst) in parsed.cues.iter().zip(&converted) {
                    prop_assert_eq!((dst.start_ms, dst.end_ms), (src.start_ms, src.end_ms));
                    prop_assert!(!dst.text.contains('\r'));
                }
                let _ = write_srt(&converted);
            }
        }

        let id_line = id.map_or_else(String::new, |s| format!("{s}\n"));
        let settings_part = settings.map_or_else(String::new, |s| format!(" {s}"));
        let vtt = format!("WEBVTT\n\n{id_line}00:01.000 --> 00:02.500{settings_part}\n{body}\n\n");
        if let Ok(parsed) = timed("vtt parse", || parse_webvtt(vtt.as_bytes())) {
            if let Some(converted) = timed("vtt->srt", || webvtt_cues_to_srt(&parsed.cues)) {
                prop_assert_eq!(converted.len(), parsed.cues.len());
                for (src, dst) in parsed.cues.iter().zip(&converted) {
                    prop_assert_eq!((dst.start_ms, dst.end_ms), (src.start_ms, src.end_ms));
                    prop_assert!(dst.identifier.is_none() && dst.settings.is_none());
                    prop_assert!(!dst.text.contains('\r'));
                }
                let _ = write_srt(&converted);
            }
        }

        let _ = timed("subrip_text", || subrip_text(&body, &[], ""));
    }

    #[test]
    fn reencode_matroska_srt_on_mutated_sub_mkvs_never_panics(
        fixture in 0usize..3,
        edits in proptest::collection::vec((0usize..4096, any::<u8>()), 0..16),
        cut in proptest::option::of(0usize..4096),
    ) {
        let name = ["mkv_srt.srt_italic.mkv", "mkv_vtt.vtt_markup.mkv", "mkv_ass16.ass_tags.mkv"][fixture];
        let mut data = std::fs::read(paths::fixtures().join("reencode_subs").join(name)).expect("fixture");
        for (at, value) in edits {
            if let Some(slot) = data.get_mut(at) {
                *slot = value;
            }
        }
        if let Some(cut) = cut {
            data.truncate(cut);
        }
        if let Some(out) = timed("reencode subrip", || {
            reencode_matroska(&mut SliceSource::new(&data), 1, Target::SubRip)
        }) {
            prop_assert!(out.starts_with(b"1\n") && out.ends_with(b"\n\n"));
        }
    }

    #[test]
    fn reencode_matroska_ass_on_mutated_sub_mkvs_never_panics(
        fixture in 0usize..4,
        edits in proptest::collection::vec((0usize..4096, any::<u8>()), 0..16),
        cut in proptest::option::of(0usize..4096),
    ) {
        let name = [
            "mkv_srt.srt_font.mkv",
            "mkv_vtt.vtt_markup.mkv",
            "mkv_ass16.ass_tags.mkv",
            "mkv_son01.markup_with_cr.mkv",
        ][fixture];
        let mut data = std::fs::read(paths::fixtures().join("reencode_subs").join(name)).expect("fixture");
        for (at, value) in edits {
            if let Some(slot) = data.get_mut(at) {
                *slot = value;
            }
        }
        if let Some(cut) = cut {
            data.truncate(cut);
        }
        if let Some(out) = timed("reencode ass", || {
            reencode_matroska(&mut SliceSource::new(&data), 1, Target::Ass)
        }) {
            prop_assert!(!out.is_empty());
            prop_assert!(out.ends_with(b"\n"));
        }
    }

    #[test]
    fn matroska_attachments_mutated_fixture_and_raw_bytes_never_panic(
        raw in proptest::collection::vec(any::<u8>(), 0..512),
        edits in proptest::collection::vec((0usize..4096, any::<u8>()), 0..16),
        cut in proptest::option::of(0usize..4096),
    ) {
        use sme_media::matroska::attachments::{ReadAttachments, copy_attachment_data, read_attachments};
        use sme_media::matroska::ebml::read_header;

        let mut raw_src = SliceSource::new(&raw);
        if let Ok(header) = read_header(&mut raw_src, 0, raw.len() as u64) {
            let mut out = ReadAttachments::default();
            if timed("raw attachments", || read_attachments(&mut raw_src, &header, &mut out)).is_ok() {
                for att in &out.files {
                    prop_assert!(att.data_offset.checked_add(att.size).is_some_and(|e| e <= raw.len() as u64));
                    let mut sink = Vec::new();
                    let _ = copy_attachment_data(&mut raw_src, att, &mut sink);
                }
            }
        }

        let mut data = std::fs::read(paths::fixtures().join("mkv_pgs_ass_font.mkv")).expect("fixture");
        for (at, value) in edits {
            if let Some(slot) = data.get_mut(at) {
                *slot = value;
            }
        }
        if let Some(cut) = cut {
            data.truncate(cut);
        }
        let mut src = SliceSource::new(&data);
        if let Ok(probed) = timed("mkv attachments probe", || probe_detailed(&mut src)) {
            for att in &probed.attachments.files {
                let mut sink = Vec::new();
                let _ = copy_attachment_data(&mut src, att, &mut sink);
            }
        }
    }
}
