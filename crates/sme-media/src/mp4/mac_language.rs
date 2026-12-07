// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2002 Francois Revol <revol@free.fr>
// Copyright (c) 2006 Baptiste Coudurier <baptiste.coudurier@free.fr>
// Derived from: ffmpeg/libavformat/isom.c @ 1041abdc962f
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2002 Francois Revol <revol@free.fr>
// Copyright (c) 2006 Baptiste Coudurier <baptiste@free.fr>
// Copyright (c) Stratos Contributors. Modified: ported the QuickTime mdhd language map and decoder.

/// QuickTime's deprecated numeric `mdhd` language table, indexed by codes 0 through 138.
/// Empty entries are intentionally unmapped, matching FFmpeg's `ff_mov_lang_to_iso639`.
const MAC_LANGUAGE_CODES: [&str; 139] = [
    "eng", "fra", "ger", "ita", "dut", "sve", "spa", "dan", "por", "nor", "heb", "jpn", "ara", "fin", "gre", "ice",
    "mlt", "tur", "hr ", "chi", "urd", "hin", "tha", "kor", "lit", "pol", "hun", "est", "lav", "smi", "fo ", "per",
    "rus", "chi", "", "iri", "alb", "ron", "ces", "slk", "slv", "yid", "sr ", "mac", "bul", "ukr", "bel", "uzb", "kaz",
    "aze", "aze", "arm", "geo", "mol", "kir", "tgk", "tuk", "mon", "", "pus", "kur", "kas", "snd", "tib", "nep", "san",
    "mar", "ben", "asm", "guj", "pa ", "ori", "mal", "kan", "tam", "tel", "sin", "bur", "khm", "lao", "vie", "ind",
    "tgl", "may", "may", "amh", "tir", "orm", "som", "swa", "kin", "run", "nya", "mlg", "epo", "", "", "", "", "", "",
    "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "", "wel",
    "baq", "cat", "lat", "que", "grn", "aym", "tat", "uig", "dzo", "jav",
];

/// Convert an `mdhd` language code to the three-letter tag FFmpeg exposes.
pub(crate) fn from_mdhd_code(code: u16) -> Option<String> {
    if code >= 0x400 {
        if code == 0x7fff {
            return None;
        }
        let letters = [(code >> 10) & 0x1f, (code >> 5) & 0x1f, code & 0x1f];
        let mut bytes = [0_u8; 3];
        for (destination, value) in bytes.iter_mut().zip(letters) {
            *destination = u8::try_from(0x60_u16 + value).ok()?;
        }
        return String::from_utf8(bytes.to_vec()).ok();
    }

    MAC_LANGUAGE_CODES
        .get(usize::from(code))
        .copied()
        .filter(|tag| !tag.is_empty())
        .map(str::to_owned)
}

#[cfg(test)]
mod tests {
    use super::from_mdhd_code;

    #[test]
    fn decodes_macintosh_language_codes_and_special_values() {
        for (code, expected) in [
            (0, "eng"),
            (1, "fra"),
            (2, "ger"),
            (6, "spa"),
            (18, "hr "),
            (89, "swa"),
            (128, "wel"),
            (138, "jav"),
        ] {
            assert_eq!(from_mdhd_code(code).as_deref(), Some(expected), "code {code}");
        }
        assert_eq!(from_mdhd_code(34), None, "empty table entry");
        assert_eq!(from_mdhd_code(139), None, "past table end");
        assert_eq!(from_mdhd_code(0x7fff), None, "unspecified language");
        assert_eq!(from_mdhd_code(0x15c7).as_deref(), Some("eng"), "packed ISO 639");
    }
}
