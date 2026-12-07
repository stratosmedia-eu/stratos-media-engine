// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012-2013 Clément Bœsch <u pkh me>
// Copyright (c) Stratos Contributors. Modified: bounded text BOM and decoder-stage subtitle recoding, SUB-02.
// Derived from: jellyfin-ffmpeg/libavformat/subtitles.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/decode.c @ 7250de8375a4

//! Subtitle demuxer BOM handling and strict decoder-stage character-set conversion.

use crate::limits::MAX_PROBE_MEMORY_PER_FILE;

// Generated Unicode Format A mappings. The omitted ASCII and ISO C1 ranges are identity mappings.
const WINDOWS_AND_ISO: ([[u16; 128]; 9], [[u16; 96]; 16]) = include!("charset_tables.in");
const UNDEFINED_BYTE: u16 = u16::MAX;

/// The optional decoder-side `-sub_charenc` setting. Automatic still lets a text demuxer read a UTF-16 BOM.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Charset {
    /// No decoder-side conversion.
    Automatic,
    /// UTF-8 validation.
    Utf8,
    /// UTF-16 with BOM or the iconv default big endian.
    Utf16,
    /// Little-endian UTF-16.
    Utf16Le,
    /// Big-endian UTF-16.
    Utf16Be,
    /// A Windows 1250–1258 code page, by its last digit.
    Windows(u8),
    /// An ISO 8859 code page, by its part number.
    Iso8859(u8),
}

impl Charset {
    /// Parse the supported spellings of a subtitle charset. Unsupported names are left to FFmpeg.
    pub fn from_option(name: &str) -> Option<Self> {
        let name = name.to_ascii_lowercase();
        Some(match name.as_str() {
            "utf-8" | "utf8" => Self::Utf8,
            "utf-16" | "utf16" => Self::Utf16,
            "utf-16le" | "utf16le" => Self::Utf16Le,
            "utf-16be" | "utf16be" => Self::Utf16Be,
            _ => {
                if let Some(page) = name.strip_prefix("windows-125").or_else(|| name.strip_prefix("cp125")) {
                    let [digit @ b'0'..=b'8'] = page.as_bytes() else {
                        return None;
                    };
                    Self::Windows(digit - b'0')
                } else {
                    let page = name.strip_prefix("iso-8859-")?;
                    let number = page.parse::<u8>().ok()?;
                    if number.to_string() != page || !matches!(number, 1..=11 | 13..=16) {
                        return None;
                    }
                    Self::Iso8859(number)
                }
            }
        })
    }

    fn scalar(self, byte: u8) -> Option<char> {
        let index = usize::from(byte);
        let codepoint = match self {
            Self::Windows(page) if index >= 128 => *WINDOWS_AND_ISO.0.get(usize::from(page))?.get(index - 128)?,
            Self::Iso8859(page) if index >= 160 => *WINDOWS_AND_ISO
                .1
                .get(usize::from(page.checked_sub(1)?))?
                .get(index - 160)?,
            Self::Windows(0..=8) | Self::Iso8859(1..=11 | 13..=16) => u16::from(byte),
            _ => return None,
        };
        if codepoint == UNDEFINED_BYTE {
            return None;
        }
        char::from_u32(u32::from(codepoint))
    }

    /// Apply `recode_subtitle` to a complete demuxed text packet. Latin/Hebrew combining sequences that depend on
    /// iconv state use the reference.
    pub(crate) fn recode(self, data: &[u8]) -> Option<Vec<u8>> {
        match self {
            Self::Utf16 => {
                let (little_endian, body) = utf16_bom(data).unwrap_or((false, data));
                decode_utf16(body, little_endian)
            }
            Self::Utf16Le | Self::Utf16Be => decode_utf16(data, self == Self::Utf16Le),
            Self::Windows(_) | Self::Iso8859(_) => {
                let mut output = String::new();
                for &byte in data {
                    let ch = self.scalar(byte)?;
                    if matches!(self, Self::Windows(5 | 8))
                        && matches!(ch, '\u{0300}'..='\u{036f}' | '\u{0591}'..='\u{05bd}' | '\u{05bf}'..='\u{05c2}' | '\u{05c4}'..='\u{05c5}' | '\u{05c7}')
                    {
                        return None;
                    }
                    push_bounded(&mut output, ch)?;
                }
                Some(output.into_bytes())
            }
            Self::Automatic | Self::Utf8 => None,
        }
    }
}

/// `ff_text_init_avio` recognizes either UTF-16 byte order mark before examining the text.
pub(crate) fn utf16_bom(data: &[u8]) -> Option<(bool, &[u8])> {
    match data {
        [0xff, 0xfe, rest @ ..] => Some((true, rest)),
        [0xfe, 0xff, rest @ ..] => Some((false, rest)),
        _ => None,
    }
}

/// `ff_subtitles_read_line` peeks after a line ending. `ff_text_peek_r8` keeps only the first byte of a
/// newly buffered multibyte character. CRLF consumes the LF without peeking into the next line.
pub(crate) fn utf16_srt_line_starts_are_stable(data: &[u8]) -> bool {
    let mut previous = 0;
    let mut before_previous = 0;
    for &byte in data {
        let peeks_past_ending = previous == b'\r' || (previous == b'\n' && before_previous != b'\r');
        if peeks_past_ending && !byte.is_ascii() {
            return false;
        }
        before_previous = previous;
        previous = byte;
    }
    true
}

/// UTF-16 units from `ff_text_r8`. Invalid or truncated units and embedded NULs leave the command to FFmpeg.
pub(crate) fn decode_utf16(data: &[u8], little_endian: bool) -> Option<Vec<u8>> {
    let units = data.chunks_exact(2);
    if !units.remainder().is_empty() {
        return None;
    }
    let word: fn([u8; 2]) -> u16 = if little_endian {
        u16::from_le_bytes
    } else {
        u16::from_be_bytes
    };
    let mut output = String::new();
    let words = units.filter_map(|unit| unit.first_chunk::<2>().copied()).map(word);
    for ch in char::decode_utf16(words) {
        push_bounded(&mut output, ch.ok()?)?;
    }
    Some(output.into_bytes())
}

fn push_bounded(output: &mut String, ch: char) -> Option<()> {
    if ch == '\0' || (output.len() + ch.len_utf8()) as u64 > MAX_PROBE_MEMORY_PER_FILE {
        return None;
    }
    output.push(ch);
    Some(())
}
