// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Michael Niedermayer
// Copyright (c) 2000 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust over a byte slice, 2026-10-30.
// Derived from: ffmpeg/libavformat/avidec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/riffdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/riff.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/metadata.c @ 1041abdc962f

//! The `LIST` `INFO` tags of a RIFF file (`ff_read_riff_info`) and their conversion to ffprobe's key names
//! (`ff_riff_info_conv` through `ff_metadata_conv`).

use crate::tag_list::{TagList, c_string};

/// `ff_riff_info_conv`: the native four-character code and the generic key.
pub(crate) const INFO_CONV: &[(&str, &str)] = &[
    ("IART", "artist"),
    ("ICMT", "comment"),
    ("ICOP", "copyright"),
    ("ICRD", "date"),
    ("IGNR", "genre"),
    ("ILNG", "language"),
    ("INAM", "title"),
    ("IPRD", "album"),
    ("IPRT", "track"),
    ("ITRK", "track"),
    ("ISFT", "encoder"),
    ("ISMP", "timecode"),
    ("ITCH", "encoded_by"),
];

/// Why a list is not read: FFmpeg's answer for these depends on what it logs and on bytes beyond the list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum InfoError {
    /// A sub-chunk that runs past the list, is truncated, or is odd-sized without the pad byte inside the list.
    Malformed,
    /// A key or value that is not UTF-8, or an empty value.
    Unrepresentable,
}

/// Reads the sub-chunks of an `INFO` list (the bytes after the `INFO` code, `size - 4` of them) into the dictionary
/// `ff_read_riff_info` fills; an existing key is replaced as `av_dict_set` does.
pub fn read_info(list: &[u8], tags: &mut TagList) -> Result<(), InfoError> {
    let end = list.len();
    let mut cur = 0usize;
    // `cur <= end - 8`: a code and a size must fit.
    while cur.checked_add(8).is_some_and(|next| next <= end) {
        let code = list.get(cur..cur + 4).ok_or(InfoError::Malformed)?;
        let size_bytes = list.get(cur + 4..cur + 8).ok_or(InfoError::Malformed)?;
        let size = usize::try_from(u32::from_le_bytes(
            <[u8; 4]>::try_from(size_bytes).map_err(|_| InfoError::Malformed)?,
        ))
        .map_err(|_| InfoError::Malformed)?;
        let body_start = cur + 8;
        // The size is checked against the list before the pad byte is added, and the value includes the pad byte.
        if size == u32::MAX as usize || body_start.checked_add(size).is_none_or(|stop| stop > end) {
            return Err(InfoError::Malformed);
        }
        let padded = size + (size & 1);
        if body_start + padded > end {
            return Err(InfoError::Malformed);
        }
        cur = body_start + padded;
        if code == [0, 0, 0, 0] {
            continue;
        }
        let value_bytes = list.get(body_start..body_start + padded).ok_or(InfoError::Malformed)?;
        let key = c_string(code).ok_or(InfoError::Unrepresentable)?;
        let value = c_string(value_bytes).ok_or(InfoError::Unrepresentable)?;
        if key.is_empty() || value.is_empty() {
            return Err(InfoError::Unrepresentable);
        }
        tags.set(&key, value);
    }
    Ok(())
}

/// `ff_metadata_conv(&dict, NULL, ff_riff_info_conv)`: the native codes become generic keys (compared without case); the
/// new dictionary is built with `AV_DICT_MULTIKEY | AV_DICT_DEDUP`, so an identical key and value pair is added once.
pub fn convert_keys(tags: &TagList) -> TagList {
    convert(tags, INFO_CONV)
}

pub(crate) fn convert_avi_keys(tags: &TagList) -> TagList {
    const AVI_CONV: &[(&str, &str)] = &[
        ("strn", "title"),
        ("isbj", "subject"),
        ("inam", "title"),
        ("iart", "artist"),
        ("icop", "copyright"),
        ("icmt", "comment"),
        ("ignr", "genre"),
        ("iprd", "product"),
        ("isft", "software"),
    ];
    convert(&convert(tags, AVI_CONV), INFO_CONV)
}

fn convert(tags: &TagList, conversion: &[(&str, &str)]) -> TagList {
    let mut converted = TagList {
        entries: Vec::with_capacity(tags.entries.len()),
        complete: tags.complete,
    };
    for (key, value) in &tags.entries {
        let key = conversion
            .iter()
            .find(|(native, _)| native.eq_ignore_ascii_case(key))
            .map_or(key.as_str(), |(_, generic)| generic);
        if !converted
            .entries
            .iter()
            .any(|(k, v)| k.eq_ignore_ascii_case(key) && v == value)
        {
            converted.entries.push((key.to_owned(), value.clone()));
        }
    }
    converted
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chunk(code: &[u8; 4], value: &[u8]) -> Vec<u8> {
        let mut out = code.to_vec();
        out.extend((value.len() as u32).to_le_bytes());
        out.extend(value);
        if value.len() % 2 == 1 {
            out.push(0);
        }
        out
    }

    #[test]
    fn codes_become_generic_keys_in_file_order() {
        let mut list = chunk(b"IART", b"Stratos\0");
        list.extend(chunk(b"INAM", b"T\0"));
        list.extend(chunk(b"ISFT", b"Lavf\0"));
        list.extend(chunk(b"IKEY", b"k\0"));
        let mut tags = TagList::default();
        read_info(&list, &mut tags).expect("a clean list");
        let converted = convert_keys(&tags);
        let keys: Vec<&str> = converted.entries.iter().map(|(k, _)| k.as_str()).collect();
        assert_eq!(keys, ["artist", "title", "encoder", "IKEY"]);
        assert_eq!(converted.entries.first().map(|(_, v)| v.as_str()), Some("Stratos"));
    }

    #[test]
    fn an_odd_value_is_cut_at_its_nul_and_a_repeated_code_replaces_the_first() {
        let mut list = chunk(b"ICMT", b"abc");
        list.extend(chunk(b"ICMT", b"xy\0"));
        let mut tags = TagList::default();
        read_info(&list, &mut tags).expect("a clean list");
        assert_eq!(tags.entries, vec![("ICMT".to_owned(), "xy".to_owned())]);
    }

    #[test]
    fn two_codes_for_one_key_both_stay_unless_they_say_the_same() {
        let mut list = chunk(b"IPRT", b"1\0");
        list.extend(chunk(b"ITRK", b"2\0"));
        list.extend(chunk(b"ICMT", b"1\0"));
        let mut tags = TagList::default();
        read_info(&list, &mut tags).expect("a clean list");
        let converted = convert_keys(&tags);
        assert_eq!(converted.entries.len(), 3);
        let mut same = TagList::default();
        read_info(&[chunk(b"IPRT", b"1\0"), chunk(b"ITRK", b"1\0")].concat(), &mut same).expect("a clean list");
        assert_eq!(convert_keys(&same).entries.len(), 1);
    }

    #[test]
    fn a_sub_chunk_past_the_list_an_empty_value_and_a_bad_encoding_are_refused() {
        let mut tags = TagList::default();
        assert_eq!(
            read_info(&chunk(b"ICMT", b"abcdef\0\0")[..10], &mut tags),
            Err(InfoError::Malformed)
        );
        assert_eq!(
            read_info(&chunk(b"ICMT", b"\0\0"), &mut tags),
            Err(InfoError::Unrepresentable)
        );
        assert_eq!(
            read_info(&chunk(b"ICMT", b"\xff\xfe\0\0"), &mut tags),
            Err(InfoError::Unrepresentable)
        );
        // An odd size whose pad byte is missing at the end of the list.
        assert_eq!(
            read_info(&[b"ICMT".as_slice(), &3u32.to_le_bytes(), b"abc"].concat(), &mut tags),
            Err(InfoError::Malformed)
        );
    }

    proptest::proptest! {
        #[test]
        fn random_lists_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut tags = TagList::default();
            let _ = read_info(&bytes, &mut tags);
            let _ = convert_keys(&tags);
        }
    }
}
