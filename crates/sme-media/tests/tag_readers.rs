// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The tag readers of both containers on their own: the rules of single boxes and elements, the cases that must
//! mark a list incomplete, and hostile input (cut and flipped fixtures, random bytes).

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use proptest::prelude::*;
use sme_media::mp4::tags::{self, Source};
use sme_media::probe::probe_reader;
use sme_media::tag_list::TagList;

fn udta(fourcc: &[u8; 4], payload: &[u8]) -> TagList {
    let mut list = TagList::default();
    tags::text_box(*fourcc, payload, Source::Udta, &mut list, None);
    list
}

fn ilst(fourcc: &[u8; 4], data_type: u32, value: &[u8]) -> TagList {
    let mut payload = (16 + value.len() as u32).to_be_bytes().to_vec();
    payload.extend_from_slice(b"data");
    payload.extend_from_slice(&data_type.to_be_bytes());
    payload.extend_from_slice(&[0; 4]);
    payload.extend_from_slice(value);
    let mut list = TagList::default();
    tags::text_box(*fourcc, &payload, Source::Ilst, &mut list, None);
    list
}

fn pairs(list: &TagList) -> Vec<(&str, &str)> {
    list.entries.iter().map(|(k, v)| (k.as_str(), v.as_str())).collect()
}

#[test]
fn udta_text_with_a_length_and_a_language_gets_a_second_key_unless_the_language_is_und() {
    let fra = udta(b"\xa9nam", &[&[0, 5, 0x1A, 0x41][..], b"Titre"].concat());
    assert_eq!(pairs(&fra), [("title", "Titre"), ("title-fra", "Titre")]);
    let und = udta(b"\xa9nam", &[&[0, 5, 0x55, 0xC4][..], b"Titre"].concat());
    assert_eq!(pairs(&und), [("title", "Titre")]);
    // Code 0 is the old Macintosh code for English.
    let english = udta(b"\xa9nam", &[&[0, 5, 0, 0][..], b"Title"].concat());
    assert_eq!(pairs(&english), [("title", "Title"), ("title-eng", "Title")]);
}

#[test]
fn udta_text_whose_length_does_not_fit_is_read_raw() {
    let raw = udta(b"\xa9cmt", b"raw text without a length");
    assert_eq!(pairs(&raw), [("comment", "raw text without a length")]);
}

#[test]
fn macintosh_text_is_converted_and_other_codes_of_the_old_language_table_are_incomplete() {
    let mac = udta(b"\xa9nam", &[&[0, 4, 0, 0][..], b"Caf\x8e"].concat());
    assert_eq!(pairs(&mac), [("title", "Café"), ("title-eng", "Café")]);
    // Language code 5 is an old Macintosh code whose table is not ported: FFmpeg would add `title-xxx`.
    let other = udta(b"\xa9nam", &[&[0, 1, 0, 5][..], b"x"].concat());
    assert!(!other.complete);
}

#[test]
fn unsupported_boxes_mark_the_list_incomplete_and_unknown_boxes_are_ignored() {
    for fourcc in [b"gnre", b"loci", b"HMMT", b"@PRM"] {
        assert!(
            !udta(fourcc, b"xxxxxxxx").complete,
            "{}",
            String::from_utf8_lossy(fourcc)
        );
    }
    let unknown = udta(b"zzzz", b"xxxxxxxx");
    assert!(unknown.complete && unknown.entries.is_empty());
}

#[test]
fn ilst_items_follow_the_data_type() {
    assert_eq!(pairs(&ilst(b"\xa9nam", 1, "Café".as_bytes())), [("title", "Café")]);
    assert_eq!(pairs(&ilst(b"\xa9day", 22, &2024u32.to_be_bytes())), [("date", "2024")]);
    assert_eq!(pairs(&ilst(b"\xa9day", 21, &(-7i16).to_be_bytes())), [("date", "-7")]);
    assert_eq!(
        pairs(&ilst(b"\xa9alb", 23, &1.5f32.to_be_bytes())),
        [("album", "1.500000")]
    );
    assert_eq!(pairs(&ilst(b"\xa9nam", 3, b"Caf\x8e")), [("title", "Café")]);
    // UTF-16 and pictures are skipped, as FFmpeg skips them; a NUL ends the text.
    assert!(ilst(b"\xa9nam", 2, b"\0a").entries.is_empty());
    assert_eq!(pairs(&ilst(b"\xa9nam", 1, b"ab\0cd")), [("title", "ab")]);
    // A NaN float has no text FFmpeg's `%f` would give the same way.
    assert!(!ilst(b"\xa9alb", 23, &f32::NAN.to_be_bytes()).complete);
}

#[test]
fn number_items_read_their_first_bytes() {
    assert_eq!(
        pairs(&ilst(b"trkn", 0, &[0, 0, 0, 3, 0, 10, 0, 0])),
        [("track", "3/10")]
    );
    assert_eq!(pairs(&ilst(b"trkn", 0, &[0, 0, 0, 3])), [("track", "3")]);
    assert_eq!(pairs(&ilst(b"cpil", 21, &[1])), [("compilation", "1")]);
    assert_eq!(pairs(&ilst(b"tvsn", 21, &[0, 0, 0, 4])), [("season_number", "4")]);
}

#[test]
fn a_short_or_oversized_data_box_gives_no_tag() {
    let mut list = TagList::default();
    tags::text_box(
        *b"\xa9nam",
        &[0, 0, 0, 40, b'd', b'a', b't', b'a', 0, 0, 0, 1, 0, 0, 0, 0, b'x'],
        Source::Ilst,
        &mut list,
        None,
    );
    assert!(list.entries.is_empty());
    tags::text_box(*b"\xa9nam", &[0; 12], Source::Ilst, &mut list, None);
    assert!(list.entries.is_empty());
}

#[test]
fn creation_time_adds_the_1904_offset_and_treats_small_values_as_unix_time() {
    let time = |version: u32, seconds: u64| {
        let mut payload = (version << 24).to_be_bytes().to_vec();
        if version == 1 {
            payload.extend_from_slice(&seconds.to_be_bytes());
            payload.extend_from_slice(&[0; 8]);
        } else {
            payload.extend_from_slice(&(seconds as u32).to_be_bytes());
            payload.extend_from_slice(&[0; 4]);
        }
        let mut list = TagList::default();
        tags::creation_time(&payload, &mut list);
        list
    };
    assert_eq!(
        pairs(&time(0, 3_671_593_689)),
        [("creation_time", "2020-05-06T07:08:09.000000Z")]
    );
    assert_eq!(
        pairs(&time(1, 3_671_593_689)),
        [("creation_time", "2020-05-06T07:08:09.000000Z")]
    );
    // Before 1970 in Macintosh time: FFmpeg parses it as a Unix time instead ("Detected creation time before 1970").
    assert_eq!(
        pairs(&time(0, 1_588_748_889)),
        [("creation_time", "2020-05-06T07:08:09.000000Z")]
    );
    assert!(time(0, 0).entries.is_empty());
    assert!(time(1, u64::MAX).entries.is_empty(), "negative: FFmpeg prints no tag");
}

#[test]
fn handler_name_drops_the_pascal_length_only_in_a_quicktime_file() {
    let payload = |name: &[u8]| [&[0u8; 24][..], name].concat();
    let handler = |isom: bool, name: &[u8]| {
        let mut list = TagList::default();
        tags::handler_name(&payload(name), isom, &mut list);
        list
    };
    assert_eq!(
        pairs(&handler(true, b"VideoHandler\0")),
        [("handler_name", "VideoHandler")]
    );
    assert_eq!(
        pairs(&handler(false, b"\x0cVideoHandler")),
        [("handler_name", "VideoHandler")]
    );
    assert_eq!(
        pairs(&handler(true, b"\x0cVideoHandler")),
        [("handler_name", "\u{c}VideoHandler")]
    );
    assert!(handler(true, b"").entries.is_empty());
    assert!(handler(true, b"\0").entries.is_empty(), "an empty name sets nothing");
}

#[test]
fn ftyp_gives_the_brands_and_a_short_one_is_incomplete() {
    let mut list = TagList::default();
    tags::ftyp_tags(b"qt  \0\0\x02\0qt  ", &mut list);
    assert_eq!(
        pairs(&list),
        [
            ("major_brand", "qt  "),
            ("minor_version", "512"),
            ("compatible_brands", "qt  ")
        ]
    );
    let mut short = TagList::default();
    tags::ftyp_tags(b"qt", &mut short);
    assert!(!short.complete);
}

#[test]
fn a_keys_box_in_meta_marks_the_list_incomplete() {
    let mut payload = vec![0, 0, 0, 0]; // version and flags
    payload.extend_from_slice(&[0, 0, 0, 12, b'h', b'd', b'l', b'r', 0, 0, 0, 0]);
    payload.extend_from_slice(&[0, 0, 0, 8, b'k', b'e', b'y', b's']);
    let mut list = TagList::default();
    tags::meta_items(&payload, &mut list, None);
    assert!(!list.complete);
}

#[test]
fn hostile_fixtures_never_panic() {
    for name in ["tags_udta.mp4", "tags_late.mkv", "tags.mp4", "tags.mkv"] {
        let bytes = std::fs::read(fixtures().join(name)).expect("fixture");
        // Every prefix, and every byte flipped: an error or a result, never a panic or a hang.
        for len in 0..bytes.len() {
            let _ = probe_reader(std::io::Cursor::new(&bytes[..len]));
        }
        for at in 0..bytes.len() {
            let mut copy = bytes.clone();
            copy[at] ^= 0xFF;
            let _ = probe_reader(std::io::Cursor::new(&copy));
        }
    }
}

proptest! {
    #[test]
    fn random_text_boxes_never_panic(fourcc in proptest::sample::select(vec![
        *b"\xa9nam", *b"trkn", *b"gnre", *b"cpil", *b"tvsn", *b"desc", *b"loci", *b"name",
    ]), payload in proptest::collection::vec(any::<u8>(), 0..200), ilst in any::<bool>()) {
        let mut list = TagList::default();
        let mut file = TagList::default();
        let source = if ilst { Source::Ilst } else { Source::Udta };
        tags::text_box(fourcc, &payload, source, &mut list, Some(&mut file));
        prop_assert!(list.entries.len() <= 2);
    }

    #[test]
    fn random_meta_boxes_never_panic(payload in proptest::collection::vec(any::<u8>(), 0..300)) {
        let mut list = TagList::default();
        tags::meta_items(&payload, &mut list, None);
    }

    #[test]
    fn random_ftyp_hdlr_and_times_never_panic(payload in proptest::collection::vec(any::<u8>(), 0..64), isom in any::<bool>()) {
        let mut list = TagList::default();
        tags::ftyp_tags(&payload, &mut list);
        tags::handler_name(&payload, isom, &mut list);
        tags::creation_time(&payload, &mut list);
    }
}
