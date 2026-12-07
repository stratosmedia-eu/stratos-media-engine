// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Inspect the program tables for callers that require one stable program.

use super::{M2TS_PACKET_SIZE, SYNC_BYTE, SectionAssembler, TS_PACKET_SIZE, feed_section, packet_pid};
use crate::malformed::{Error, Malformed, Result};
use crate::ts_psi::{PatProgram, Pmt, parse_pat, parse_pmt};

/// Consecutive aligned headers required to distinguish sync from a payload byte at the head.
const SYNC_HEADERS: usize = 5;

/// A single program whose PAT and PMT are stable over the inspected input.
#[derive(Debug)]
pub struct StableProgram {
    /// The PAT entry.
    pub pat: PatProgram,
    /// The transport-stream identifier in the PAT section header.
    pub transport_stream_id: u16,
    /// The parsed program map.
    pub pmt: Pmt,
    pub(crate) sync: usize,
    pat_section: Vec<u8>,
    pmt_section: Vec<u8>,
}

pub(super) fn inspect(data: &[u8], packet_size: usize) -> Result<StableProgram> {
    inspect_head(data, packet_size, true)
}

pub(crate) fn inspect_head(data: &[u8], packet_size: usize, eof: bool) -> Result<StableProgram> {
    if !matches!(packet_size, TS_PACKET_SIZE | M2TS_PACKET_SIZE) {
        return Err(Error::Unsupported("MPEG-TS packet size outside 188 or 192 bytes"));
    }
    // Find the first aligned packet following any initial partial packet.
    let sync = (0..packet_size)
        .find(|phase| (0..SYNC_HEADERS).all(|index| data.get(phase + index * packet_size) == Some(&SYNC_BYTE)))
        .ok_or(Error::Malformed(Malformed::new(
            0,
            "MPEG-TS has no stable initial packet alignment",
        )))?;
    inspect_window(data, packet_size, sync, eof)
}

pub(crate) fn check_tail(data: &[u8], packet_size: usize, sync: usize, program: &StableProgram) -> Result<()> {
    StableTables::new(program).check(data, packet_size, sync, 0)
}

/// Validates a known program's tables across aligned read boundaries.
pub(crate) struct StableTables<'a> {
    program: &'a StableProgram,
    pat: SectionAssembler,
    pmt: SectionAssembler,
    sections: Vec<Vec<u8>>,
}

impl<'a> StableTables<'a> {
    pub(crate) fn new(program: &'a StableProgram) -> Self {
        Self {
            program,
            pat: SectionAssembler::default(),
            pmt: SectionAssembler::default(),
            sections: Vec::new(),
        }
    }

    pub(crate) fn check(&mut self, data: &[u8], stride: usize, sync: usize, base: u64) -> Result<()> {
        let malformed = |offset, detail| Malformed::new(base.saturating_add(offset as u64), detail);
        let aligned = data
            .get(sync..)
            .ok_or_else(|| malformed(sync, "MPEG-TS alignment outside input"))?;
        for (index, raw) in aligned.chunks(stride).enumerate() {
            let offset = sync + index * stride;
            let packet = raw
                .get(..TS_PACKET_SIZE)
                .ok_or_else(|| malformed(offset, "truncated MPEG-TS packet"))?;
            if packet.first() != Some(&SYNC_BYTE) {
                return Err(malformed(offset, "MPEG-TS lost packet alignment").into());
            }
            let (assembler, expected, reason) = match packet_pid(packet) {
                0 => (&mut self.pat, &self.program.pat_section, "MPEG-TS PAT changes"),
                pid if pid == self.program.pat.pmt_pid => {
                    (&mut self.pmt, &self.program.pmt_section, "MPEG-TS PMT changes")
                }
                _ => continue,
            };
            feed_section(assembler, packet, &mut self.sections);
            if self.sections.drain(..).any(|section| &section != expected) {
                return Err(Error::Unsupported(reason));
            }
        }
        Ok(())
    }
}

fn inspect_window(data: &[u8], packet_size: usize, sync: usize, eof: bool) -> Result<StableProgram> {
    let malformed = |offset: usize, reason| Error::Malformed(Malformed::new(offset as u64, reason));
    let aligned = data
        .get(sync..)
        .ok_or_else(|| malformed(sync, "MPEG-TS alignment outside input"))?;

    let (mut pat_assembler, mut pmt_assembler) = (SectionAssembler::default(), SectionAssembler::default());
    let mut pat = None::<(PatProgram, Vec<u8>)>;
    let mut pmt = None::<(Pmt, Vec<u8>)>;
    let mut sections = Vec::new();
    for (index, raw) in aligned.chunks(packet_size).enumerate() {
        // The index comes from chunks of the slice at sync, so this offset is within data.
        let offset = sync + index * packet_size;
        let Some(packet) = raw.get(..TS_PACKET_SIZE) else {
            if !eof {
                break;
            }
            return Err(malformed(offset, "truncated MPEG-TS packet"));
        };
        if packet.first() != Some(&SYNC_BYTE) {
            return Err(malformed(offset, "MPEG-TS lost packet alignment"));
        }
        let pid = packet_pid(packet);
        let is_pat = pid == 0;
        let is_pmt = pat.as_ref().is_some_and(|(entry, _)| pid == entry.pmt_pid);
        let assembler = if is_pat {
            &mut pat_assembler
        } else if is_pmt {
            &mut pmt_assembler
        } else {
            continue;
        };
        feed_section(assembler, packet, &mut sections);
        for section in sections.drain(..) {
            if section.get(6..8) != Some(&[0, 0]) {
                return Err(Error::Unsupported(
                    "MPEG-TS program table spread over multiple sections",
                ));
            }
            if is_pat {
                if let Some((_, previous)) = &pat {
                    if previous == &section {
                        continue;
                    }
                    return Err(Error::Unsupported("MPEG-TS PAT changes"));
                }
                let entries = parse_pat(&section)?;
                let [entry] = entries.as_slice() else {
                    return Err(Error::Unsupported("MPEG-TS without exactly one PAT program"));
                };
                pat = Some((*entry, section));
            } else {
                if let Some((_, previous)) = &pmt {
                    if previous == &section {
                        continue;
                    }
                    return Err(Error::Unsupported("MPEG-TS PMT changes"));
                }
                let map = parse_pmt(&section)?;
                if !pat
                    .as_ref()
                    .is_some_and(|(entry, _)| entry.program_number == map.program_number)
                {
                    return Err(malformed(offset, "MPEG-TS PAT and PMT program numbers differ"));
                }
                pmt = Some((map, section));
            }
        }
    }

    let (Some((pat, pat_section)), Some((pmt, pmt_section))) = (pat, pmt) else {
        return Err(malformed(0, "MPEG-TS program tables not found"));
    };
    let Some(&[hi, lo]) = pat_section.get(3..5) else {
        return Err(malformed(0, "missing transport stream ID"));
    };
    Ok(StableProgram {
        pat,
        transport_stream_id: u16::from_be_bytes([hi, lo]),
        pmt,
        sync,
        pat_section,
        pmt_section,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ts_demux::TsDemuxer;
    use crate::ts_psi::crc32_mpeg;
    use proptest::prelude::*;

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/h264_aac.ts");

    #[test]
    fn detects_pmt_version_changes_after_the_header() {
        let mut file = FIXTURE.to_vec();
        let expected = inspect(&file, TS_PACKET_SIZE).expect("fixture program");
        let packet = file
            .chunks_exact_mut(TS_PACKET_SIZE)
            .rfind(|packet| packet_pid(packet) == expected.pat.pmt_pid)
            .expect("a PMT packet");
        let section = packet.get_mut(5..).expect("PMT after the pointer field");
        let length = usize::from(u16::from_be_bytes([section[1] & 0x0f, section[2]]));
        let (body, checksum) = section[..3 + length].split_at_mut(length - 1);
        body[5] ^= 2;
        checksum.copy_from_slice(&crc32_mpeg(body).to_be_bytes());
        assert!(matches!(
            inspect(&file, TS_PACKET_SIZE),
            Err(Error::Unsupported("MPEG-TS PMT changes"))
        ));
    }

    #[test]
    fn reports_lost_sync_as_malformed() {
        let mut file = FIXTURE.to_vec();
        file[SYNC_HEADERS * TS_PACKET_SIZE] = 0;
        assert!(matches!(inspect(&file, TS_PACKET_SIZE), Err(Error::Malformed(_))));
    }

    proptest! {
        #[test]
        fn finds_program_after_partial_packet(cut in 0..TS_PACKET_SIZE, m2ts in any::<bool>()) {
            let mut wrapped = Vec::new();
            let (data, size) = if m2ts {
                for packet in FIXTURE.chunks_exact(TS_PACKET_SIZE) {
                    wrapped.extend_from_slice(&[0; 4]);
                    wrapped.extend_from_slice(packet);
                }
                (wrapped.as_slice(), M2TS_PACKET_SIZE)
            } else {
                (FIXTURE, TS_PACKET_SIZE)
            };
            let demuxer = TsDemuxer::new(&data[cut..])
                .map_err(|err| TestCaseError::fail(err.to_string()))?;
            prop_assert_eq!(demuxer.packet_size(), size);
            let result = demuxer.stable_program()
                .map_err(|err| TestCaseError::fail(err.to_string()))?;
            prop_assert_eq!(result.pmt.streams.len(), 2);
            prop_assert_eq!(result.pat.program_number, result.pmt.program_number);
        }
    }
}
