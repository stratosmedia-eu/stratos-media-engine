// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001 Fabrice Bellard
// Copyright (c) 2009 Aurelien Jacobs <aurel@gnuage.org>
// Copyright (c) Stratos Contributors. Modified: ported RMF/PROP/MDPR/CONT metadata, 2026-10-30.
// Derived from: ffmpeg/libavformat/rmdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/rm.c @ 1041abdc962f

//! Bounded RealMedia file, stream and content metadata headers (without codec data).

use crate::limits::MAX_METADATA_BOX_SIZE;
use crate::malformed::Malformed;

const MAX_CHUNKS: usize = 4096;
const MAX_STREAMS: usize = 256;
const MAX_HEADER_BYTES: usize = 64 * 1024 * 1024;

/// The four standard RealMedia content tags.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct RmMetadata {
    /// `CONT` title field.
    pub title: Option<String>,
    /// `CONT` author field.
    pub author: Option<String>,
    /// `CONT` copyright field.
    pub copyright: Option<String>,
    /// `CONT` comment field.
    pub comment: Option<String>,
}

/// Stream fields populated by FFmpeg while reading `MDPR`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RmStreamInfo {
    /// Stream id from `MDPR`.
    pub id: u16,
    /// Average bitrate from `MDPR`.
    pub bit_rate: u32,
    /// Start time in milliseconds.
    pub start_time: u32,
    /// Duration in milliseconds.
    pub duration: u32,
    /// Description, truncated by FFmpeg's 128-byte buffer and C-string rules.
    pub description: String,
    /// MIME type, truncated by FFmpeg's 128-byte buffer and C-string rules.
    pub mime_type: String,
    /// Declared codec-data length; payload is skipped, not interpreted.
    pub codec_data_size: u32,
}

/// RMF/PROP/MDPR/CONT fields read before the DATA payload.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RmHeader {
    /// `.RMF` or `.RMP` file signature.
    pub file_tag: &'static str,
    /// File duration in milliseconds from `PROP`.
    pub duration_ms: Option<u32>,
    /// Index chunk offset from `PROP`.
    pub index_offset: Option<u64>,
    /// DATA chunk offset, using `PROP` or FFmpeg's fallback calculation.
    pub data_offset: u64,
    /// Stream count declared in `PROP`, when present.
    pub declared_streams: Option<u16>,
    /// PROP flags.
    pub flags: Option<u16>,
    /// Packet count from the DATA object header.
    pub packet_count: u32,
    /// Metadata copied from `CONT`.
    pub metadata: RmMetadata,
    /// Streams in MDPR order.
    pub streams: Vec<RmStreamInfo>,
}

/// FFmpeg's `rm_probe`, including the legacy `.ra\xfd` signature.
pub fn probe(data: &[u8]) -> bool {
    data.get(..4) == Some(b".ra\xfd")
        || ((data.get(..4) == Some(b".RMF") || data.get(..4) == Some(b".RMP")) && data.get(4..6) == Some(b"\0\0"))
}

/// Parse the RMF container header through its DATA header; legacy `.ra` codec headers are outside this parser.
pub fn parse(data: &[u8]) -> Result<RmHeader, Malformed> {
    if !probe(data) {
        return Err(Malformed::new(0, "invalid RealMedia probe signature"));
    }
    let file_tag = if data.get(..4) == Some(b".RMP") { ".RMP" } else { ".RMF" };
    if file_tag == ".RMF" && data.get(..4) != Some(b".RMF") {
        return Err(Malformed::new(0, "legacy RealAudio header is unsupported"));
    }
    let mut cur = Cursor { data, position: 0 };
    cur.take(4, "truncated RMF signature")?;
    let file_size = cur.u32("truncated RMF header size")?;
    let file_size = i32::try_from(file_size).map_err(|_| cur.bad("RMF header size out of range"))?;
    if file_size < 8 {
        return Err(cur.bad("RMF header is shorter than its fixed fields"));
    }
    if u64::try_from(file_size).unwrap_or(u64::MAX) > MAX_METADATA_BOX_SIZE {
        return Err(cur.bad("RMF header exceeds limit"));
    }
    cur.skip(
        usize::try_from(file_size - 8).map_err(|_| cur.bad("RMF header size out of range"))?,
        "truncated RMF header",
    )?;

    let mut result = RmHeader {
        file_tag,
        duration_ms: None,
        index_offset: None,
        data_offset: 0,
        declared_streams: None,
        flags: None,
        packet_count: 0,
        metadata: RmMetadata::default(),
        streams: Vec::new(),
    };
    for _ in 0..MAX_CHUNKS {
        if cur.position > MAX_HEADER_BYTES {
            return Err(cur.bad("RealMedia header exceeds limit"));
        }
        let object_offset = cur.position;
        let tag: [u8; 4] = cur
            .take(4, "truncated RealMedia object tag")?
            .try_into()
            .map_err(|_| cur.bad("invalid RealMedia object tag"))?;
        let size = cur.u32("truncated RealMedia object size")?;
        let version = cur.u16("truncated RealMedia object version")?;
        if version != 0 && version != 2 {
            return Err(cur.bad("unsupported RealMedia object version"));
        }
        if &tag == b"DATA" {
            let minimum = if version == 0 { 18 } else { 30 };
            if size < minimum {
                return Err(cur.bad("short RealMedia DATA header"));
            }
            result.packet_count = cur.u32("truncated RealMedia packet count")?;
            if version == 2 {
                cur.skip(12, "truncated RealMedia DATA v2 fields")?;
            }
            cur.u32("truncated RealMedia next DATA offset")?;
            if result.data_offset == 0 {
                result.data_offset = u64::try_from(object_offset).unwrap_or(u64::MAX);
            }
            return Ok(result);
        }
        let size = i32::try_from(size).map_err(|_| cur.bad("RealMedia object size out of range"))?;
        if size < 10 {
            return Err(cur.bad("RealMedia object is shorter than its fixed header"));
        }
        let payload_size = usize::try_from(size - 10).map_err(|_| cur.bad("RealMedia payload size out of range"))?;
        if u64::try_from(payload_size).unwrap_or(u64::MAX) > MAX_METADATA_BOX_SIZE {
            return Err(cur.bad("RealMedia object exceeds metadata limit"));
        }
        let payload = cur.take(payload_size, "truncated RealMedia object payload")?;
        match &tag {
            b"PROP" => parse_prop(payload, version, &mut result)?,
            b"CONT" => parse_cont(payload, &mut result.metadata)?,
            b"MDPR" => {
                if result.streams.len() >= MAX_STREAMS {
                    return Err(cur.bad("RealMedia stream count exceeds limit"));
                }
                result.streams.push(parse_mdpr(payload)?);
            }
            _ => {}
        }
    }
    Err(cur.bad("RealMedia DATA object not found within chunk limit"))
}

fn parse_prop(payload: &[u8], version: u16, header: &mut RmHeader) -> Result<(), Malformed> {
    let mut cur = Cursor {
        data: payload,
        position: 0,
    };
    cur.u32("truncated PROP max bitrate")?;
    cur.u32("truncated PROP average bitrate")?;
    cur.u32("truncated PROP max packet size")?;
    cur.u32("truncated PROP average packet size")?;
    cur.u32("truncated PROP packet count")?;
    header.duration_ms = Some(cur.u32("truncated PROP duration")?);
    cur.u32("truncated PROP preroll")?;
    header.index_offset = Some(if version == 0 {
        u64::from(cur.u32("truncated PROP index offset")?)
    } else {
        cur.u64("truncated PROP index offset")?
    });
    header.data_offset = u64::from(cur.u32("truncated PROP data offset")?);
    header.declared_streams = Some(cur.u16("truncated PROP stream count")?);
    header.flags = Some(cur.u16("truncated PROP flags")?);
    Ok(())
}

fn parse_cont(payload: &[u8], metadata: &mut RmMetadata) -> Result<(), Malformed> {
    let mut cur = Cursor {
        data: payload,
        position: 0,
    };
    let slots = [
        &mut metadata.title,
        &mut metadata.author,
        &mut metadata.copyright,
        &mut metadata.comment,
    ];
    for value in slots {
        let len = usize::from(cur.u16("truncated CONT string length")?);
        if len > 0 {
            *value = Some(read_text(cur.take(len, "truncated CONT string")?, 1023));
        }
    }
    Ok(())
}

fn parse_mdpr(payload: &[u8]) -> Result<RmStreamInfo, Malformed> {
    let mut cur = Cursor {
        data: payload,
        position: 0,
    };
    let id = cur.u16("truncated MDPR stream id")?;
    cur.u32("truncated MDPR max bitrate")?;
    let bit_rate = cur.u32("truncated MDPR bitrate")?;
    cur.u32("truncated MDPR max packet size")?;
    cur.u32("truncated MDPR average packet size")?;
    let start_time = cur.u32("truncated MDPR start time")?;
    cur.u32("truncated MDPR preroll")?;
    let duration = cur.u32("truncated MDPR duration")?;
    let description = get_str8(&mut cur, "truncated MDPR description")?;
    let mime_type = get_str8(&mut cur, "truncated MDPR MIME type")?;
    let codec_data_size = cur.u32("truncated MDPR codec-data length")?;
    let codec_data_size_usize =
        usize::try_from(codec_data_size).map_err(|_| cur.bad("MDPR codec-data size out of range"))?;
    cur.skip(codec_data_size_usize, "truncated MDPR codec data")?;
    Ok(RmStreamInfo {
        id,
        bit_rate,
        start_time,
        duration,
        description,
        mime_type,
        codec_data_size,
    })
}

fn get_str8(cur: &mut Cursor<'_>, reason: &'static str) -> Result<String, Malformed> {
    let len = usize::from(cur.u8(reason)?);
    Ok(read_text(cur.take(len, reason)?, 127))
}

fn read_text(bytes: &[u8], max_bytes: usize) -> String {
    let bytes = bytes
        .iter()
        .copied()
        .take(max_bytes)
        .take_while(|byte| *byte != 0)
        .collect::<Vec<_>>();
    String::from_utf8_lossy(&bytes).into_owned()
}

struct Cursor<'a> {
    data: &'a [u8],
    position: usize,
}

impl Cursor<'_> {
    fn take(&mut self, size: usize, reason: &'static str) -> Result<&[u8], Malformed> {
        let end = self.position.checked_add(size).ok_or_else(|| self.bad(reason))?;
        let bytes = self.data.get(self.position..end).ok_or_else(|| self.bad(reason))?;
        self.position = end;
        Ok(bytes)
    }
    fn skip(&mut self, size: usize, reason: &'static str) -> Result<(), Malformed> {
        self.take(size, reason).map(|_| ())
    }
    fn u8(&mut self, reason: &'static str) -> Result<u8, Malformed> {
        self.take(1, reason)?.first().copied().ok_or_else(|| self.bad(reason))
    }
    fn u16(&mut self, reason: &'static str) -> Result<u16, Malformed> {
        Ok(u16::from_be_bytes(
            self.take(2, reason)?.try_into().map_err(|_| self.bad(reason))?,
        ))
    }
    fn u32(&mut self, reason: &'static str) -> Result<u32, Malformed> {
        Ok(u32::from_be_bytes(
            self.take(4, reason)?.try_into().map_err(|_| self.bad(reason))?,
        ))
    }
    fn u64(&mut self, reason: &'static str) -> Result<u64, Malformed> {
        Ok(u64::from_be_bytes(
            self.take(8, reason)?.try_into().map_err(|_| self.bad(reason))?,
        ))
    }
    fn bad(&self, reason: &'static str) -> Malformed {
        Malformed::new(u64::try_from(self.position).unwrap_or(u64::MAX), reason)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn object(tag: &[u8; 4], version: u16, payload: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend_from_slice(
            &u32::try_from(payload.len() + 10)
                .expect("small test object")
                .to_be_bytes(),
        );
        out.extend_from_slice(&version.to_be_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn stream() -> Vec<u8> {
        let mut p = Vec::new();
        p.extend_from_slice(&7_u16.to_be_bytes());
        for value in [256_000_u32, 128_000, 4096, 2048, 100, 0, 2000] {
            p.extend_from_slice(&value.to_be_bytes());
        }
        p.push(5);
        p.extend_from_slice(b"Audio");
        p.push(20);
        p.extend_from_slice(b"audio/x-pn-realaudio");
        p.extend_from_slice(&0_u32.to_be_bytes());
        object(b"MDPR", 0, &p)
    }

    fn sample() -> Vec<u8> {
        let mut file = b".RMF".to_vec();
        file.extend_from_slice(&18_u32.to_be_bytes());
        file.extend_from_slice(&[0; 10]);
        let mut prop = Vec::new();
        for value in [256_000_u32, 128_000, 4096, 2048, 2, 2500, 100, 0, 0] {
            prop.extend_from_slice(&value.to_be_bytes());
        }
        prop.extend_from_slice(&1_u16.to_be_bytes());
        prop.extend_from_slice(&3_u16.to_be_bytes());
        file.extend(object(b"PROP", 0, &prop));
        let mut cont = Vec::new();
        for value in [b"Title".as_slice(), b"Author", b"Copy\0right", b"Note"] {
            cont.extend_from_slice(&u16::try_from(value.len()).expect("short test string").to_be_bytes());
            cont.extend_from_slice(value);
        }
        file.extend(object(b"CONT", 0, &cont));
        file.extend(object(b"JUNK", 0, b"xyz"));
        file.extend(stream());
        file.extend(object(b"DATA", 0, &[0, 0, 0, 2, 0, 0, 0, 0]));
        file
    }

    #[test]
    fn rmf_prop_mdpr_cont_and_data_fields_are_read() {
        let bytes = sample();
        assert!(probe(&bytes));
        let parsed = parse(&bytes).expect("hand-built RealMedia file");
        assert_eq!(
            (
                parsed.file_tag,
                parsed.duration_ms,
                parsed.declared_streams,
                parsed.flags
            ),
            (".RMF", Some(2500), Some(1), Some(3))
        );
        assert_eq!(parsed.packet_count, 2);
        assert_eq!(
            (
                parsed.metadata.title.as_deref(),
                parsed.metadata.author.as_deref(),
                parsed.metadata.copyright.as_deref(),
                parsed.metadata.comment.as_deref()
            ),
            (Some("Title"), Some("Author"), Some("Copy"), Some("Note"))
        );
        assert_eq!(parsed.streams.len(), 1);
        let stream = parsed.streams.first().expect("MDPR stream");
        assert_eq!(
            (stream.id, stream.bit_rate, stream.start_time, stream.duration),
            (7, 128_000, 100, 2000)
        );
        assert_eq!(
            (
                stream.description.as_str(),
                stream.mime_type.as_str(),
                stream.codec_data_size
            ),
            ("Audio", "audio/x-pn-realaudio", 0)
        );
        let data_object_offset = bytes
            .windows(4)
            .position(|window| window == b"DATA")
            .expect("DATA object");
        assert_eq!(
            parsed.data_offset,
            u64::try_from(data_object_offset).expect("small file")
        );
    }

    #[test]
    fn probes_both_container_tags_and_legacy_real_audio() {
        assert!(probe(b".RMF\0\0"));
        assert!(probe(b".RMP\0\0"));
        assert!(probe(b".ra\xfd"));
        assert!(!probe(b".RMF"));
        assert!(!probe(b".XYZ\0\0"));
        assert!(parse(b".ra\xfd").is_err());
    }

    #[test]
    fn v2_prop_and_data_use_wide_index_offsets() {
        let mut file = b".RMP".to_vec();
        file.extend_from_slice(&8_u32.to_be_bytes());
        let mut prop = Vec::new();
        for value in [0_u32, 0, 0, 0, 0, 500, 0] {
            prop.extend_from_slice(&value.to_be_bytes());
        }
        prop.extend_from_slice(&0x1_0000_0001_u64.to_be_bytes());
        prop.extend_from_slice(&0x100_u32.to_be_bytes());
        prop.extend_from_slice(&1_u16.to_be_bytes());
        prop.extend_from_slice(&0_u16.to_be_bytes());
        file.extend(object(b"PROP", 2, &prop));
        file.extend(object(b"DATA", 2, &[0; 20]));
        let parsed = parse(&file).expect("RM v2 header");
        assert_eq!(parsed.index_offset, Some(0x1_0000_0001));
        assert_eq!(parsed.data_offset, 0x100);
    }

    #[test]
    fn truncation_and_invalid_object_versions_are_refused() {
        let bytes = sample();
        for end in [0, 3, 6, 17, 18, 27, bytes.len() - 1] {
            assert!(parse(&bytes[..end]).is_err(), "accepted RM prefix {end}");
        }
        let mut bad = sample();
        bad[26..28].copy_from_slice(&1_u16.to_be_bytes());
        assert!(parse(&bad).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = probe(&data);
            let _ = parse(&data);
        }
    }
}
