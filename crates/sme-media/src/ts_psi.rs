// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2002-2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: PAT/PMT section parser, 2026-10-25.
// Derived from: ffmpeg/libavformat/mpegts.c @ 1041abdc962f

//! MPEG-TS Program Association and Program Map sections with MPEG-2 CRC validation.

use crate::malformed::{Error, Malformed, Result};

/// MPEG-2 PSI section length is 12 bits; this parser accepts sections up to 1,024 bytes total.
const MAX_PSI_SECTION_BYTES: usize = 1_024;
/// A bounded section can contain at most 256 program/elementary stream entries.
const MAX_PSI_ENTRIES: usize = 256;
const MPEG2_CRC_POLYNOMIAL: u32 = 0x04c11db7;

/// Program number and its PMT packet identifier from a PAT.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PatProgram {
    /// Program number; zero is the network-information entry and is omitted.
    pub program_number: u16,
    /// PID carrying this program's PMT.
    pub pmt_pid: u16,
}

/// A stream entry from a PMT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PmtStream {
    /// MPEG-TS stream type byte.
    pub stream_type: u8,
    /// PID carrying this elementary stream.
    pub pid: u16,
    /// Format identifier of the stream's registration descriptor (`0x05`), e.g. `Opus`, when it has one.
    pub registration: Option<[u8; 4]>,
    /// Raw elementary-stream descriptors in PMT order.
    pub descriptors: Vec<u8>,
}

/// Program number, PCR PID and elementary streams from a PMT.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Pmt {
    /// Program number shared with the PAT.
    pub program_number: u16,
    /// `version_number` of the section (5 bits): a new version announces changed streams.
    pub version: u8,
    /// Packet identifier carrying the program clock reference.
    pub pcr_pid: u16,
    /// Registration identifier in the program descriptor loop.
    pub registration: Option<[u8; 4]>,
    /// Elementary streams in this program.
    pub streams: Vec<PmtStream>,
}

/// Parses a complete PAT section, including its CRC.
pub fn parse_pat(bytes: &[u8]) -> Result<Vec<PatProgram>> {
    let header = validate_section(bytes, 0x00)?;
    if !header.current {
        return Err(malformed(5, "PAT is not current"));
    }
    let entries = bytes
        .get(8..header.crc_offset)
        .ok_or_else(|| malformed(8, "truncated PAT entries"))?;
    if entries.len() % 4 != 0 || entries.len() / 4 > MAX_PSI_ENTRIES {
        return Err(malformed(8, "invalid PAT entry table"));
    }
    let mut programs = Vec::new();
    for entry in entries.chunks_exact(4) {
        let number = read_u16(entry, 0)?;
        let pid_bits = read_u16(entry, 2)?;
        if pid_bits & 0xe000 != 0xe000 {
            return Err(malformed(10, "invalid PAT PID reserved bits"));
        }
        if number != 0 {
            programs.push(PatProgram {
                program_number: number,
                pmt_pid: pid_bits & 0x1fff,
            });
        }
    }
    Ok(programs)
}

/// Parses one complete PMT section, including its CRC and stream descriptor bounds.
pub fn parse_pmt(bytes: &[u8]) -> Result<Pmt> {
    let header = validate_section(bytes, 0x02)?;
    if !header.current {
        return Err(malformed(5, "PMT is not current"));
    }
    if header.crc_offset < 12 {
        return Err(malformed(header.crc_offset, "truncated PMT header"));
    }
    let program_number = read_u16(bytes, 3)?;
    let pcr_bits = read_u16(bytes, 8)?;
    let info_bits = read_u16(bytes, 10)?;
    if pcr_bits & 0xe000 != 0xe000 || info_bits & 0xf000 != 0xf000 {
        return Err(malformed(8, "invalid PMT reserved bits"));
    }
    let info_len = usize::from(info_bits & 0x0fff);
    let mut cursor = 12usize
        .checked_add(info_len)
        .ok_or_else(|| malformed(10, "PMT descriptor length overflow"))?;
    if cursor > header.crc_offset {
        return Err(malformed(10, "PMT descriptors exceed section"));
    }
    let program_registration = registration(bytes.get(12..cursor).unwrap_or_default());
    let mut streams = Vec::new();
    while cursor < header.crc_offset {
        if streams.len() >= MAX_PSI_ENTRIES {
            return Err(malformed(cursor, "too many PMT streams"));
        }
        let stream_type = read_u8(bytes, cursor)?;
        let pid_offset = cursor
            .checked_add(1)
            .ok_or_else(|| malformed(cursor, "PMT offset overflow"))?;
        let info_offset = cursor
            .checked_add(3)
            .ok_or_else(|| malformed(cursor, "PMT offset overflow"))?;
        let pid_bits = read_u16(bytes, pid_offset)?;
        let info_bits = read_u16(bytes, info_offset)?;
        if pid_bits & 0xe000 != 0xe000 || info_bits & 0xf000 != 0xf000 {
            return Err(malformed(pid_offset, "invalid PMT stream reserved bits"));
        }
        let info_len = usize::from(info_bits & 0x0fff);
        let descriptors_start = cursor
            .checked_add(5)
            .ok_or_else(|| malformed(cursor, "PMT offset overflow"))?;
        cursor = cursor
            .checked_add(5)
            .and_then(|next| next.checked_add(info_len))
            .ok_or_else(|| malformed(cursor, "PMT stream extent overflow"))?;
        if cursor > header.crc_offset {
            return Err(malformed(cursor, "PMT stream descriptors exceed section"));
        }
        let descriptors = bytes.get(descriptors_start..cursor).unwrap_or_default();
        streams.push(PmtStream {
            stream_type,
            pid: pid_bits & 0x1fff,
            registration: registration(descriptors),
            descriptors: descriptors.to_vec(),
        });
    }
    Ok(Pmt {
        program_number,
        version: (read_u8(bytes, 5)? >> 1) & 0x1f,
        pcr_pid: pcr_bits & 0x1fff,
        registration: program_registration,
        streams,
    })
}

/// The format identifier of the first registration descriptor (`0x05`, at least 4 bytes) in a descriptor loop.
fn registration(mut descriptors: &[u8]) -> Option<[u8; 4]> {
    // Every iteration drops at least the two header bytes, so the loop ends.
    while let [tag, len, rest @ ..] = descriptors {
        let body = rest.get(..usize::from(*len))?;
        if *tag == 0x05
            && let Some(&[a, b, c, d]) = body.get(..4)
        {
            return Some([a, b, c, d]);
        }
        descriptors = rest.get(usize::from(*len)..)?;
    }
    None
}

struct SectionHeader {
    current: bool,
    crc_offset: usize,
}

fn validate_section(bytes: &[u8], table_id: u8) -> Result<SectionHeader> {
    if bytes.len() > MAX_PSI_SECTION_BYTES || bytes.len() < 12 {
        return Err(malformed(bytes.len(), "invalid PSI section size"));
    }
    let actual_table = read_u8(bytes, 0)?;
    let flags = read_u8(bytes, 1)?;
    let length_low = read_u8(bytes, 2)?;
    if actual_table != table_id || flags & 0xf0 != 0xb0 {
        return Err(malformed(0, "invalid PSI section header"));
    }
    let section_length = (usize::from(flags & 0x0f) << 8) | usize::from(length_low);
    let total = section_length
        .checked_add(3)
        .ok_or_else(|| malformed(1, "PSI section length overflow"))?;
    if section_length < 9 || total != bytes.len() {
        return Err(malformed(1, "PSI section length mismatch"));
    }
    if crc32_mpeg(bytes) != 0 {
        return Err(malformed(bytes.len().saturating_sub(4), "PSI CRC mismatch"));
    }
    let version_current = read_u8(bytes, 5)?;
    Ok(SectionHeader {
        current: version_current & 1 != 0,
        crc_offset: bytes.len() - 4,
    })
}

pub(crate) fn crc32_mpeg(bytes: &[u8]) -> u32 {
    let mut crc = u32::MAX;
    for byte in bytes {
        crc ^= u32::from(*byte) << 24;
        for _ in 0..8 {
            crc = if crc & 0x8000_0000 != 0 {
                (crc << 1) ^ MPEG2_CRC_POLYNOMIAL
            } else {
                crc << 1
            };
        }
    }
    crc
}

fn read_u8(bytes: &[u8], offset: usize) -> Result<u8> {
    bytes
        .get(offset)
        .copied()
        .ok_or_else(|| malformed(offset, "truncated PSI section"))
}

fn read_u16(bytes: &[u8], offset: usize) -> Result<u16> {
    bytes
        .get(offset..offset.saturating_add(2))
        .and_then(|part| <[u8; 2]>::try_from(part).ok())
        .map(u16::from_be_bytes)
        .ok_or_else(|| malformed(offset, "truncated PSI section"))
}

fn malformed(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}

#[cfg(test)]
mod tests {
    use super::*;

    const H264_AAC: &[u8] = include_bytes!("../tests/fixtures/h264_aac.ts");
    const H264_AC3: &[u8] = include_bytes!("../tests/fixtures/ts_h264_ac3.ts");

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
                start = start.checked_add(usize::from(*packet.get(4)?))?.checked_add(1)?;
            }
            start = start.checked_add(1 + usize::from(*packet.get(start)?))?;
            let length_bytes = packet.get(start + 1..start + 3)?;
            let section_len = (usize::from(*length_bytes.first()? & 0x0f) << 8) | usize::from(*length_bytes.get(1)?);
            let end = start.checked_add(3usize.checked_add(section_len)?)?;
            return packet.get(start..end).map(<[u8]>::to_vec);
        }
        None
    }

    fn assert_fixture(file: &[u8], expected_audio_type: u8, expected_registration: Option<[u8; 4]>) {
        let pat = parse_pat(&section(file, 0).expect("fixture PAT section")).expect("fixture PAT CRC and programs");
        assert_eq!(
            pat,
            vec![PatProgram {
                program_number: 1,
                pmt_pid: 4096
            }]
        );
        let pmt_bytes = section(file, pat.first().map(|p| p.pmt_pid).unwrap_or(0)).expect("fixture PMT section");
        let pmt = parse_pmt(&pmt_bytes).expect("fixture PMT CRC and streams");
        assert_eq!(pmt.program_number, 1);
        assert_eq!(pmt.version, 0);
        assert_eq!(pmt.pcr_pid, 256);
        let mapped = pmt
            .streams
            .iter()
            .map(|s| (s.pid, s.stream_type, s.registration))
            .collect::<Vec<_>>();
        assert_eq!(
            mapped,
            [(256, 0x1b, None), (257, expected_audio_type, expected_registration)]
        );
    }

    #[test]
    fn fixture_pat_and_pmt_match_pinned_ffprobe() {
        assert_fixture(H264_AAC, 0x0f, None);
        assert_fixture(H264_AC3, 0x81, Some(*b"AC-3"));
    }

    #[test]
    fn crc_and_truncation_are_rejected() {
        let Some(mut pat) = section(H264_AAC, 0) else { return };
        pat[4] ^= 1;
        assert!(parse_pat(&pat).is_err());
        assert!(parse_pat(&[0, 0xb0, 9]).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_sections_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
            let _ = parse_pat(&bytes);
            let _ = parse_pmt(&bytes);
        }
    }
}
