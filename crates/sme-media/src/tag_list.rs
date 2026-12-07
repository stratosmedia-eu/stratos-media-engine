// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Michael Niedermayer
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust (the replace rule of `av_dict_set`, the time format of
// `ff_dict_set_timestamp`), 2026-10-23.
// Derived from: ffmpeg/libavutil/dict.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/utils.c @ 1041abdc962f

//! The tag lists of probed files: the dictionary FFmpeg's demuxers fill and ffprobe prints, with its order.
//!
//! The order is part of the answer (ffprobe prints the tags in dictionary order), and the dictionary is not a plain
//! ordered map: keys are compared without regard to ASCII case (`ENCODER` replaces `encoder`), and setting a key that is
//! there takes the *last* entry into the freed slot before the new one goes to the end, so a replaced tag can move
//! others. [`TagList::set`] does the same.

/// The longest tag value kept, in bytes: a larger one is not read and the list is marked incomplete. Real tags are a few
/// hundred bytes (lyrics are the long ones); the limit keeps a hostile file from filling memory with one huge box.
pub const MAX_TAG_VALUE: usize = 1 << 20;

/// The most tags one list keeps. Real files have dozens; a hostile one could have millions of tiny boxes or elements.
pub const MAX_TAGS: usize = 1024;

/// Tags in the order FFmpeg's dictionary holds them, and whether the list is known to be complete.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TagList {
    /// The tags, in the order ffprobe prints them.
    pub entries: Vec<(String, String)>,
    /// `false` when the file has a box or element that could give a tag that this reader does not handle (or a limit was
    /// hit): the list is then too short and the `sme` program leaves the file to the real ffprobe.
    pub complete: bool,
}

impl Default for TagList {
    fn default() -> Self {
        Self {
            entries: Vec::new(),
            complete: true,
        }
    }
}

impl TagList {
    /// `av_dict_set` with no flags: the tag of that key is removed (the last entry takes its place), a `Some` value is
    /// then added at the end; `None` only removes.
    pub fn set_opt(&mut self, key: &str, value: Option<String>) {
        if let Some(i) = self.entries.iter().position(|(k, _)| k.eq_ignore_ascii_case(key)) {
            self.entries.swap_remove(i);
        }
        if let Some(value) = value {
            if self.entries.len() >= MAX_TAGS {
                self.complete = false;
            } else {
                self.entries.push((key.to_owned(), value));
            }
        }
    }

    /// Sets `key` to `value` (see [`set_opt`](Self::set_opt)).
    pub fn set(&mut self, key: &str, value: String) {
        self.set_opt(key, Some(value));
    }

    /// Sets `key` only when there is none (`AV_DICT_DONT_OVERWRITE`).
    pub fn set_if_absent(&mut self, key: &str, value: String) {
        if !self.entries.iter().any(|(k, _)| k.eq_ignore_ascii_case(key)) {
            self.set(key, value);
        }
    }
}

/// The text of a C string: the bytes up to the first NUL. `None` for bytes that are not UTF-8.
pub fn c_string(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    String::from_utf8(bytes.get(..end)?.to_vec()).ok()
}

/// `YYYY-MM-DDTHH:MM:SS.ffffffZ` of microseconds since 1970 (`ff_dict_set_timestamp`; the days-to-date step is Howard
/// Hinnant's civil-from-days). `None` outside the years 1970 to 9999, whose output FFmpeg's formatting leaves to the C
/// library and which is not reproduced.
pub fn timestamp_string(micros: i64) -> Option<String> {
    if !(0..=253_402_300_799_999_999).contains(&micros) {
        return None;
    }
    let unix = micros / 1_000_000;
    let fraction = micros % 1_000_000;
    let days = unix / 86_400;
    let secs = unix % 86_400;
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let day = doy - (153 * mp + 2) / 5 + 1;
    let month = if mp < 10 { mp + 3 } else { mp - 9 };
    let year = yoe + era * 400 + i64::from(month <= 2);
    Some(format!(
        "{year:04}-{month:02}-{day:02}T{:02}:{:02}:{:02}.{fraction:06}Z",
        secs / 3600,
        secs % 3600 / 60,
        secs % 60
    ))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn set_compares_keys_without_case_and_moves_the_last_entry_into_the_freed_slot() {
        let mut tags = TagList::default();
        tags.set("encoder", "A".to_owned());
        tags.set("title", "T".to_owned());
        tags.set("ENCODER", "B".to_owned());
        assert_eq!(
            tags.entries,
            [
                ("title".to_owned(), "T".to_owned()),
                ("ENCODER".to_owned(), "B".to_owned())
            ]
        );
    }

    #[test]
    fn set_moves_the_last_entry_into_the_freed_slot_like_av_dict_set() {
        let mut tags = TagList::default();
        for key in ["a", "b", "c"] {
            tags.set(key, key.to_uppercase());
        }
        tags.set("a", "X".to_owned());
        let keys: Vec<_> = tags.entries.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["c", "b", "a"]);
        tags.set_opt("b", None);
        let keys: Vec<_> = tags.entries.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["c", "a"]);
    }

    #[test]
    fn timestamp_string_formats_like_the_reference_goldens() {
        assert_eq!(
            timestamp_string(1_588_748_889_000_000).as_deref(),
            Some("2020-05-06T07:08:09.000000Z")
        );
        assert_eq!(timestamp_string(0).as_deref(), Some("1970-01-01T00:00:00.000000Z"));
        assert_eq!(
            timestamp_string(951_782_400_123_456).as_deref(),
            Some("2000-02-29T00:00:00.123456Z")
        );
        assert_eq!(timestamp_string(-1), None);
    }

    #[test]
    fn c_string_stops_at_nul_and_refuses_invalid_utf8() {
        assert_eq!(c_string(b"ab\0cd").as_deref(), Some("ab"));
        assert_eq!(c_string(&[0xff, 0xfe]), None);
    }

    #[test]
    fn set_stops_at_the_limit_and_marks_the_list_incomplete() {
        let mut tags = TagList::default();
        for i in 0..=MAX_TAGS {
            tags.set(&i.to_string(), String::new());
        }
        assert_eq!(tags.entries.len(), MAX_TAGS);
        assert!(!tags.complete);
    }
}
