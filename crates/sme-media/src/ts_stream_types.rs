// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002-2003 Fabrice Bellard
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: MPEG-TS stream type tables, 2026-10-26.
// Derived from: ffmpeg/libavformat/mpegts.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/mpegts.h @ 1041abdc962f

//! MPEG-TS stream type and registration mappings used when assigning stream codecs.

/// Elementary stream category from FFmpeg's `AVMediaType` table.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MediaType {
    /// Video stream.
    Video,
    /// Audio stream.
    Audio,
    /// Subtitle stream.
    Subtitle,
    /// Timed or other data stream.
    Data,
}

/// Codec and media type selected for a transport stream entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct StreamInfo {
    /// FFmpeg-compatible codec name.
    pub codec_name: &'static str,
    /// Stream category.
    pub media_type: MediaType,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    key: u32,
    info: StreamInfo,
}

const fn entry(key: u32, media_type: MediaType, codec_name: &'static str) -> Entry {
    Entry {
        key,
        info: StreamInfo { codec_name, media_type },
    }
}

// Values and lookup order follow mpegts.h and mpegts.c at the pinned source revision.
const ISO_TYPES: &[Entry] = &[
    entry(0x01, MediaType::Video, "mpeg2video"),
    entry(0x02, MediaType::Video, "mpeg2video"),
    entry(0x03, MediaType::Audio, "mp3"),
    entry(0x04, MediaType::Audio, "mp3"),
    entry(0x0f, MediaType::Audio, "aac"),
    entry(0x10, MediaType::Video, "mpeg4"),
    entry(0x11, MediaType::Audio, "aac_latm"),
    entry(0x1b, MediaType::Video, "h264"),
    entry(0x1c, MediaType::Audio, "aac"),
    entry(0x20, MediaType::Video, "h264"),
    entry(0x21, MediaType::Video, "jpeg2000"),
    entry(0x24, MediaType::Video, "hevc"),
    entry(0x32, MediaType::Video, "jpegxs"),
    entry(0x36, MediaType::Video, "lcevc"),
    entry(0x33, MediaType::Video, "vvc"),
    entry(0x42, MediaType::Video, "cavs"),
    entry(0xd1, MediaType::Video, "dirac"),
    entry(0xd2, MediaType::Video, "avs2"),
    entry(0xd4, MediaType::Video, "avs3"),
    entry(0xea, MediaType::Video, "vc1"),
];

const HDMV_TYPES: &[Entry] = &[
    entry(0x80, MediaType::Audio, "pcm_bluray"),
    entry(0x81, MediaType::Audio, "ac3"),
    entry(0x82, MediaType::Audio, "dts"),
    entry(0x83, MediaType::Audio, "truehd"),
    entry(0x84, MediaType::Audio, "eac3"),
    entry(0x85, MediaType::Audio, "dts"),
    entry(0x86, MediaType::Audio, "dts"),
    entry(0xa1, MediaType::Audio, "eac3"),
    entry(0xa2, MediaType::Audio, "dts"),
    entry(0x90, MediaType::Subtitle, "hdmv_pgs_subtitle"),
    entry(0x92, MediaType::Subtitle, "hdmv_text_subtitle"),
];

const MISC_TYPES: &[Entry] = &[
    entry(0x81, MediaType::Audio, "ac3"),
    entry(0x87, MediaType::Audio, "eac3"),
    entry(0x8a, MediaType::Audio, "dts"),
];

const REGD_TYPES: &[Entry] = &[
    entry(u32::from_be_bytes(*b"drac"), MediaType::Video, "dirac"),
    entry(u32::from_be_bytes(*b"AC-3"), MediaType::Audio, "ac3"),
    entry(u32::from_be_bytes(*b"AC-4"), MediaType::Audio, "ac4"),
    entry(u32::from_be_bytes(*b"BSSD"), MediaType::Audio, "s302m"),
    entry(u32::from_be_bytes(*b"DTS1"), MediaType::Audio, "dts"),
    entry(u32::from_be_bytes(*b"DTS2"), MediaType::Audio, "dts"),
    entry(u32::from_be_bytes(*b"DTS3"), MediaType::Audio, "dts"),
    entry(u32::from_be_bytes(*b"EAC3"), MediaType::Audio, "eac3"),
    entry(u32::from_be_bytes(*b"HEVC"), MediaType::Video, "hevc"),
    entry(u32::from_be_bytes(*b"VVC "), MediaType::Video, "vvc"),
    entry(u32::from_be_bytes(*b"KLVA"), MediaType::Data, "smpte_klv"),
    entry(u32::from_be_bytes(*b"VANC"), MediaType::Data, "smpte_2038"),
    entry(u32::from_be_bytes(*b"ID3 "), MediaType::Data, "timed_id3"),
    entry(u32::from_be_bytes(*b"VC-1"), MediaType::Video, "vc1"),
    entry(u32::from_be_bytes(*b"Opus"), MediaType::Audio, "opus"),
];

const METADATA_TYPES: &[Entry] = &[
    entry(u32::from_be_bytes(*b"KLVA"), MediaType::Data, "smpte_klv"),
    entry(u32::from_be_bytes(*b"ID3 "), MediaType::Data, "timed_id3"),
];

const DESC_TYPES: &[Entry] = &[
    entry(0x6a, MediaType::Audio, "ac3"),
    entry(0x7a, MediaType::Audio, "eac3"),
    entry(0x7b, MediaType::Audio, "dts"),
    entry(0x56, MediaType::Subtitle, "dvb_teletext"),
    entry(0x59, MediaType::Subtitle, "dvb_subtitle"),
];

fn lookup(key: u32, entries: &[Entry]) -> Option<StreamInfo> {
    entries.iter().find(|item| item.key == key).map(|item| item.info)
}

/// Finds the codec set by a PMT stream type and optional program registration descriptor.
///
/// FFmpeg applies ISO mappings first, then the Blu-ray table only for HDMV/HDPR programs,
/// then the miscellaneous table. A registration descriptor in a PMT uses [`registration_info`].
#[must_use]
pub fn stream_info(stream_type: u8, program_registration: Option<[u8; 4]>) -> Option<StreamInfo> {
    lookup(u32::from(stream_type), ISO_TYPES)
        .or_else(|| {
            if program_registration == Some(*b"HDMV") || program_registration == Some(*b"HDPR") {
                lookup(u32::from(stream_type), HDMV_TYPES)
            } else {
                None
            }
        })
        .or_else(|| lookup(u32::from(stream_type), MISC_TYPES))
}

/// Resolves a four-byte registration identifier such as `AC-3` or `HEVC`.
#[must_use]
pub fn registration_info(identifier: [u8; 4]) -> Option<StreamInfo> {
    lookup(u32::from_be_bytes(identifier), REGD_TYPES)
}

/// Resolves an MPEG-TS metadata identifier.
#[must_use]
pub fn metadata_info(identifier: [u8; 4]) -> Option<StreamInfo> {
    lookup(u32::from_be_bytes(identifier), METADATA_TYPES)
}

/// Resolves a descriptor tag that assigns or overrides a stream codec.
#[must_use]
pub fn descriptor_info(tag: u8) -> Option<StreamInfo> {
    lookup(u32::from(tag), DESC_TYPES)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn table_entries_are_findable(entries: &[Entry]) {
        for item in entries {
            assert_eq!(lookup(item.key, entries), Some(item.info));
        }
    }

    fn section(file: &[u8], target_pid: u16) -> Option<Vec<u8>> {
        for packet in file.chunks_exact(188) {
            if packet.first().copied()? != 0x47 {
                continue;
            }
            let pid = (u16::from(packet.get(1).copied()? & 0x1f) << 8) | u16::from(*packet.get(2)?);
            if pid != target_pid || packet.get(1).copied()? & 0x40 == 0 {
                continue;
            }
            let control = packet.get(3).copied()? >> 4 & 3;
            if control == 0 || control == 2 {
                continue;
            }
            let mut start = 4usize;
            if control == 3 {
                start = start.checked_add(1 + usize::from(*packet.get(4)?))?;
            }
            let pointer = usize::from(*packet.get(start)?);
            let section_start = start.checked_add(1 + pointer)?;
            let header = packet.get(section_start..section_start.checked_add(3)?)?;
            let section_len = (usize::from(header[1] & 0x0f) << 8) | usize::from(header[2]);
            let end = section_start.checked_add(3 + section_len)?;
            return Some(packet.get(section_start..end)?.to_vec());
        }
        None
    }

    fn fixture_pmt(bytes: &[u8]) -> crate::ts_psi::Pmt {
        let pat = section(bytes, 0).expect("fixture PAT");
        let program = crate::ts_psi::parse_pat(&pat).expect("valid fixture PAT")[0];
        let pmt = section(bytes, program.pmt_pid).expect("fixture PMT");
        crate::ts_psi::parse_pmt(&pmt).expect("valid fixture PMT")
    }

    #[test]
    fn every_ported_table_entry_is_tested() {
        for table in [
            ISO_TYPES,
            HDMV_TYPES,
            MISC_TYPES,
            REGD_TYPES,
            METADATA_TYPES,
            DESC_TYPES,
        ] {
            table_entries_are_findable(table);
        }
    }

    #[test]
    fn program_registration_controls_bluray_stream_types() {
        assert_eq!(
            stream_info(0x81, Some(*b"HDMV")),
            Some(StreamInfo {
                media_type: MediaType::Audio,
                codec_name: "ac3"
            })
        );
        assert_eq!(
            stream_info(0x83, Some(*b"HDPR")),
            Some(StreamInfo {
                media_type: MediaType::Audio,
                codec_name: "truehd"
            })
        );
        assert_eq!(stream_info(0x83, None), None);
        assert_eq!(
            stream_info(0x1b, Some(*b"HDMV")),
            Some(StreamInfo {
                media_type: MediaType::Video,
                codec_name: "h264"
            })
        );
    }

    #[test]
    fn ts_psi_fixture_stream_types_match_ffprobe_codec_names() {
        let cases: &[(&[u8], &str, &[&str])] = &[
            (
                include_bytes!("../tests/fixtures/h264_aac.ts"),
                "h264_aac.ts",
                &["h264", "aac"],
            ),
            (
                include_bytes!("../tests/fixtures/ts_h264_ac3.ts"),
                "ts_h264_ac3.ts",
                &["h264", "ac3"],
            ),
            (
                include_bytes!("../tests/fixtures/ts_hevc_aac.ts"),
                "ts_hevc_aac.ts",
                &["hevc", "aac"],
            ),
            (
                include_bytes!("../tests/fixtures/mpeg2_aac.ts"),
                "mpeg2_aac.ts",
                &["mpeg2video", "aac"],
            ),
        ];
        for (bytes, _name, expected) in cases {
            let pmt = fixture_pmt(bytes);
            let actual: Vec<_> = pmt
                .streams
                .iter()
                .filter_map(|stream| stream_info(stream.stream_type, None).map(|info| info.codec_name))
                .collect();
            assert_eq!(actual, *expected);
        }
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_stream_types_never_panic(stream_type in proptest::num::u8::ANY, bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..8)) {
            let registration = <[u8; 4]>::try_from(bytes.get(..4).unwrap_or_default()).ok();
            let _ = stream_info(stream_type, registration);
            let _ = descriptor_info(stream_type);
        }
    }
}
