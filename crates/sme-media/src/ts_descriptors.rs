// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002-2003 Fabrice Bellard
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: MPEG-TS descriptors, 2026-10-26.
// Derived from: ffmpeg/libavformat/mpegts.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/mpegts.h @ 1041abdc962f

//! Selected MPEG-TS descriptors that carry language, disposition, stream identity, or codec information.

use crate::malformed::{Error, Malformed, Result};

/// Media category assigned by an MPEG-TS descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaType {
    /// Audio stream.
    Audio,
    /// Subtitle stream.
    Subtitle,
    /// Video stream.
    Video,
    /// Data stream.
    Data,
}

/// Codec name and stream category selected by a descriptor.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct CodecInfo {
    /// Stream category.
    pub media_type: MediaType,
    /// FFmpeg-compatible codec name.
    pub codec_name: &'static str,
}

/// Maximum descriptor count accepted in one elementary stream loop.
const MAX_DESCRIPTORS: usize = 256;
/// Descriptor loops are bounded by their 12-bit PMT length; this parser accepts at most 4 KiB.
const MAX_DESCRIPTOR_LOOP_BYTES: usize = 4_096;

/// Stream flags selected by the supported descriptor payloads.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Dispositions {
    /// ISO 639 audio type 1 (clean effects).
    pub clean_effects: bool,
    /// ISO 639 audio type 2 or DVB subtitle hearing-impaired type.
    pub hearing_impaired: bool,
    /// ISO 639 audio type 3.
    pub visual_impaired: bool,
    /// Description audio/subtitle service.
    pub descriptions: bool,
}

/// Values decoded from the supported descriptors in one loop.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct DescriptorInfo {
    /// Comma-separated ISO 639 language codes as FFmpeg stores them in stream metadata.
    pub language: Option<String>,
    /// Registration identifier bytes from descriptor `0x05`.
    pub registration: Option<[u8; 4]>,
    /// FFmpeg stream identifier value (descriptor component tag plus one).
    pub stream_identifier: Option<u16>,
    /// Codec candidate selected by a descriptor when `codec_override_allowed` is true.
    pub codec_override: Option<CodecInfo>,
    /// Dispositions indicated by descriptor fields.
    pub dispositions: Dispositions,
    /// Number of entries in the selected subtitle descriptor.
    pub subtitle_entries: usize,
}

/// Parses the supported descriptors from a single PMT elementary-stream descriptor loop.
///
/// `codec_override_allowed` represents FFmpeg's condition that the current codec is unknown or
/// the stream still requests probing. Unknown descriptor tags are skipped by their declared size.
pub fn parse(bytes: &[u8], stream_type: u8, codec_override_allowed: bool) -> Result<DescriptorInfo> {
    if bytes.len() > MAX_DESCRIPTOR_LOOP_BYTES {
        return Err(malformed(0, "descriptor loop exceeds size limit"));
    }
    let mut out = DescriptorInfo::default();
    let mut cursor = 0usize;
    let mut count = 0usize;
    while cursor < bytes.len() {
        if count >= MAX_DESCRIPTORS {
            return Err(malformed(cursor, "too many descriptors"));
        }
        let tag = *bytes
            .get(cursor)
            .ok_or_else(|| malformed(cursor, "truncated descriptor tag"))?;
        let len_offset = cursor
            .checked_add(1)
            .ok_or_else(|| malformed(cursor, "descriptor offset overflow"))?;
        let len = usize::from(
            *bytes
                .get(len_offset)
                .ok_or_else(|| malformed(len_offset, "truncated descriptor length"))?,
        );
        let payload_start = cursor
            .checked_add(2)
            .ok_or_else(|| malformed(cursor, "descriptor offset overflow"))?;
        let end = payload_start
            .checked_add(len)
            .ok_or_else(|| malformed(cursor, "descriptor extent overflow"))?;
        let payload = bytes
            .get(payload_start..end)
            .ok_or_else(|| malformed(payload_start, "descriptor exceeds loop"))?;
        apply_descriptor(
            tag,
            payload,
            stream_type,
            codec_override_allowed,
            &mut out,
            payload_start,
        )?;
        cursor = end;
        count += 1;
    }
    Ok(out)
}

fn apply_descriptor(
    tag: u8,
    p: &[u8],
    stream_type: u8,
    can_override: bool,
    out: &mut DescriptorInfo,
    offset: usize,
) -> Result<()> {
    match tag {
        0x0a => {
            let mut codes = Vec::new();
            for item in p.chunks_exact(4) {
                let Some(audio_type) = item.get(3).copied() else {
                    continue;
                };
                let code: String = item.iter().take(3).map(|b| char::from(*b)).collect();
                match audio_type {
                    1 => out.dispositions.clean_effects = true,
                    2 => out.dispositions.hearing_impaired = true,
                    3 => {
                        out.dispositions.visual_impaired = true;
                        out.dispositions.descriptions = true;
                    }
                    _ => {}
                }
                codes.push(code);
            }
            if out.language.is_none() && !codes.is_empty() {
                out.language = Some(codes.join(","));
            }
        }
        0x05 => {
            let identifier = <[u8; 4]>::try_from(
                p.get(..4)
                    .ok_or_else(|| malformed(offset, "short registration descriptor"))?,
            )
            .map_err(|_| malformed(offset, "short registration descriptor"))?;
            out.registration = Some(identifier);
            if can_override {
                out.codec_override = registration_info(identifier);
            }
        }
        0x52 => {
            let component_tag = *p
                .first()
                .ok_or_else(|| malformed(offset, "empty stream identifier descriptor"))?;
            out.stream_identifier = Some(u16::from(component_tag) + 1);
        }
        0x59 => {
            out.subtitle_entries = p.len() / 8;
            if !p.is_empty() && p.len() % 8 != 0 {
                return Err(malformed(offset, "invalid DVB subtitle descriptor length"));
            }
            let mut codes = Vec::new();
            for item in p.chunks_exact(8) {
                codes.push(item.iter().take(3).map(|b| char::from(*b)).collect::<String>());
                if item.get(3).is_some_and(|kind| (0x20..=0x25).contains(kind)) {
                    out.dispositions.hearing_impaired = true;
                }
            }
            if !codes.is_empty() {
                out.language = Some(codes.join(","));
            }
            if can_override {
                out.codec_override = Some(CodecInfo {
                    media_type: MediaType::Subtitle,
                    codec_name: "dvb_subtitle",
                });
            }
        }
        0x56 => {
            out.subtitle_entries = p.len() / 5;
            if !p.is_empty() && p.len() % 5 != 0 {
                return Err(malformed(offset, "invalid teletext descriptor length"));
            }
            let codes: Vec<String> = p
                .chunks_exact(5)
                .map(|item| item.iter().take(3).map(|b| char::from(*b)).collect())
                .collect();
            if !codes.is_empty() {
                out.language = Some(codes.join(","));
            }
            if can_override {
                out.codec_override = Some(CodecInfo {
                    media_type: MediaType::Subtitle,
                    codec_name: "dvb_teletext",
                });
            }
        }
        0x6a | 0x7a => {
            let flags = *p.first().ok_or_else(|| malformed(offset, "empty AC-3 descriptor"))?;
            if flags & 0x80 != 0 {
                let component = *p
                    .get(1)
                    .ok_or_else(|| malformed(offset + 1, "truncated AC-3 component type"))?;
                if (component & 0x38) >> 3 == 2 {
                    out.dispositions.descriptions = true;
                }
            }
            if can_override {
                out.codec_override = Some(CodecInfo {
                    media_type: MediaType::Audio,
                    codec_name: if tag == 0x6a { "ac3" } else { "eac3" },
                });
            }
        }
        0x7b if can_override => {
            out.codec_override = Some(CodecInfo {
                media_type: MediaType::Audio,
                codec_name: "dts",
            });
        }
        _ => {}
    }
    // FFmpeg only applies DESC_types to private-data streams. Callers can disable override for known codecs.
    if stream_type != 0x06 && matches!(tag, 0x56 | 0x59 | 0x6a | 0x7a | 0x7b) && can_override {
        out.codec_override = None;
    }
    Ok(())
}

fn registration_info(id: [u8; 4]) -> Option<CodecInfo> {
    let (media_type, codec_name) = match &id {
        b"drac" => (MediaType::Video, "dirac"),
        b"AC-3" => (MediaType::Audio, "ac3"),
        b"AC-4" => (MediaType::Audio, "ac4"),
        b"BSSD" => (MediaType::Audio, "s302m"),
        b"DTS1" | b"DTS2" | b"DTS3" => (MediaType::Audio, "dts"),
        b"EAC3" => (MediaType::Audio, "eac3"),
        b"HEVC" => (MediaType::Video, "hevc"),
        b"VVC " => (MediaType::Video, "vvc"),
        b"KLVA" => (MediaType::Data, "smpte_klv"),
        b"VANC" => (MediaType::Data, "smpte_2038"),
        b"ID3 " => (MediaType::Data, "timed_id3"),
        b"VC-1" => (MediaType::Video, "vc1"),
        b"Opus" => (MediaType::Audio, "opus"),
        _ => return None,
    };
    Some(CodecInfo { media_type, codec_name })
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn language_registration_stream_id_and_codec_tags() {
        let bytes = [
            0x0a, 8, b'e', b'n', b'g', 1, b'f', b'r', b'e', 2, 0x05, 4, b'A', b'C', b'-', b'3', 0x52, 1, 0x2a, 0x7b, 0,
        ];
        let got = parse(&bytes, 0x06, true).unwrap();
        assert_eq!(got.language.as_deref(), Some("eng,fre"));
        assert_eq!(got.registration, Some(*b"AC-3"));
        assert_eq!(got.stream_identifier, Some(43));
        assert_eq!(got.codec_override.map(|i| i.codec_name), Some("dts"));
        assert!(got.dispositions.clean_effects && got.dispositions.hearing_impaired);
    }

    #[test]
    fn subtitle_language_hearing_flag_and_descriptor_codecs() {
        let sub = parse(&[0x59, 8, b'e', b'n', b'g', 0x20, 0, 1, 0, 2], 0x06, true).unwrap();
        assert_eq!(sub.language.as_deref(), Some("eng"));
        assert!(sub.dispositions.hearing_impaired);
        assert_eq!(sub.codec_override.map(|i| i.codec_name), Some("dvb_subtitle"));
        let text = parse(&[0x56, 5, b'd', b'e', b'u', 1, 2], 0x06, true).unwrap();
        assert_eq!(text.language.as_deref(), Some("deu"));
        assert_eq!(text.codec_override.map(|i| i.codec_name), Some("dvb_teletext"));
    }

    #[test]
    fn ac3_eac3_disposition_and_known_codec_guard() {
        let ac3 = parse(&[0x6a, 2, 0x80, 0x10], 0x06, true).unwrap();
        assert!(ac3.dispositions.descriptions);
        assert_eq!(ac3.codec_override.map(|i| i.codec_name), Some("ac3"));
        let eac3 = parse(&[0x7a, 1, 0], 0x06, true).unwrap();
        assert_eq!(eac3.codec_override.map(|i| i.codec_name), Some("eac3"));
        assert_eq!(parse(&[0x6a, 1, 0], 0x1b, true).unwrap().codec_override, None);
    }

    #[test]
    fn malformed_and_truncated_descriptors_are_refused() {
        for bytes in [
            &[0x0a][..],
            &[0x05, 3, b'A', b'C', b'-'][..],
            &[0x52, 0][..],
            &[0x59, 1, b'e'][..],
            &[0x6a, 1, 0x80][..],
        ] {
            assert!(parse(bytes, 0x06, true).is_err());
        }
        assert!(parse(&[0x99, 2, 1], 0x06, true).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_descriptor_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..1024)) {
            let _ = parse(&bytes, 0x06, true);
        }
    }
}
