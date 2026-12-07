// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2002-2003 Fabrice Bellard
// Copyright (c) 2013-2014 Mozilla Corporation
// Copyright (c) Stratos Contributors. Modified: ported to Rust as an explicit state machine over an in-memory
// buffer (packet loop, resync, PCR, continuity check, PES reassembly), 2026-10-31; A3: incremental feeding,
// PAT/PMT updates (`skip_identical`, `pmt_cb`), the Opus-in-TS control header (`parse_opus_ts_header`), 2026-10-31.
// Derived from: ffmpeg/libavformat/mpegts.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/opus/parser.c @ 1041abdc962f

//! MPEG-TS packet loop and PES assembler: finds the packet size (188, 192 for M2TS, 204), resynchronises on lost
//! sync bytes, reads the adaptation field (PCR, discontinuity), checks continuity counters, collects PAT/PMT sections
//! and reassembles PES packets per PID into [`TsPacket`]s with the PTS/DTS from [`crate::ts_pes`].
//!
//! The output is PES-level, like the reference demuxer before its codec parsers: no access-unit splitting, no
//! frame rate or bit rate estimates, no timestamp wrap handling. The one parser step taken over is the
//! Opus one: Opus-in-TS control headers are removed, so an Opus PES carries the bytes of the reference's packets.
//! PAT/PMT updates during the walk are followed (new programs and streams). [`TsStreamDemuxer`] is the same demuxer
//! fed incrementally. Not wired into probe or remux yet.

use crate::malformed::{Error, Malformed, Result};
use crate::ts_pes::parse_pes_header;
use crate::ts_psi::{parse_pat, parse_pmt};

pub(crate) mod program;
pub(crate) mod window;

pub use program::StableProgram;

/// Size of a plain transport stream packet.
pub const TS_PACKET_SIZE: usize = 188;
/// Size of an M2TS (Blu-ray, DVHS) source packet: a 4-byte TP_extra_header and a TS packet.
pub const M2TS_PACKET_SIZE: usize = 192;
/// Size of a TS packet followed by 16 Reed-Solomon FEC bytes.
pub const FEC_PACKET_SIZE: usize = 204;
/// The reference reads up to 8 KiB to decide the packet size (`PROBE_PACKET_MAX_BUF`).
pub const PACKET_SIZE_PROBE_BYTES: usize = 8192;
/// The reference gives up a resync after 64 KiB without a sync byte (`MAX_RESYNC_SIZE`).
pub const MAX_RESYNC_SCAN: usize = 65_536;
/// The reference's `max_packet_size` default: a PES payload longer than this is emitted in pieces.
pub const MAX_PES_PAYLOAD: usize = 204_800;
/// PIDs followed for PES data; real broadcasts carry well under 64 elementary streams.
pub const MAX_PES_PIDS: usize = 64;
/// PMT PIDs followed; a PAT with more programs is cut here (a mux with hundreds of programs is not a media file).
pub const MAX_PROGRAMS: usize = 64;
/// The reference reads up to 5 MB (`probesize`) looking for PMTs before it starts returning packets.
pub const PSI_SCAN_BYTES: usize = 5_000_000;
/// A PSI section is at most 1,024 bytes (12-bit length, ISO/IEC 13818-1 2.4.4.4).
const MAX_SECTION_BYTES: usize = 3 + 1021;
/// Number of PIDs in a transport stream (13 bits).
const PID_COUNT: usize = 8192;
/// The null packet PID: never continuity-checked.
const NULL_PID: u16 = 0x1fff;
/// Bytes of the fixed PES start (`PES_START_SIZE`).
const PES_START_SIZE: usize = 6;
/// Bytes up to and including `PES_header_data_length` (`PES_HEADER_SIZE`).
const PES_HEADER_SIZE: usize = 9;
/// Largest PES header: nine fixed bytes and 255 optional ones.
const MAX_PES_HEADER: usize = PES_HEADER_SIZE + 255;
/// Margin the reference adds to the packet-size score while its probe buffer is not full.
const PROBE_PACKET_MARGIN: i32 = 5;
const SYNC_BYTE: u8 = 0x47;
/// The 11-bit Opus-in-TS control header prefix (`0x3ff` shifted left by 5) and its mask (the reference's
/// `OPUS_TS_HEADER`, `OPUS_TS_MASK`).
const OPUS_TS_HEADER: u16 = 0x7fe0;
const OPUS_TS_MASK: u16 = 0xffe0;

/// One reassembled PES packet (or a piece of an oversized one), in the order the reference demuxer returns them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsPacket {
    /// Elementary stream PID.
    pub pid: u16,
    /// Stream type from the PMT.
    pub stream_type: u8,
    /// Presentation timestamp (90 kHz, 33 bits, no wrap correction).
    pub pts: Option<u64>,
    /// Decode timestamp (90 kHz); equals `pts` when the PES signals only a PTS.
    pub dts: Option<u64>,
    /// Byte offset of the TS packet that started this PES, as the reference reports it: the raw packet's start for
    /// 188 and 192 bytes, 16 bytes before the TS packet for 204 (saturating at 0).
    pub pos: u64,
    /// The payload: the PES packet without its header.
    pub data: Vec<u8>,
    /// A continuity error, a transport error indicator or a PES length mismatch touched this packet.
    pub corrupt: bool,
}

/// Program Clock Reference from an adaptation field, in 27 MHz units.
pub fn parse_pcr(ts_packet: &[u8]) -> Option<u64> {
    let afc = (*ts_packet.get(3)? >> 4) & 3;
    if afc <= 1 {
        return None;
    }
    let len = *ts_packet.get(4)?;
    let flags = *ts_packet.get(5)?;
    if len < 7 || flags & 0x10 == 0 {
        return None;
    }
    let [b0, b1, b2, b3, b4, b5] = *<&[u8; 6]>::try_from(ts_packet.get(6..12)?).ok()?;
    let base = (u64::from(u32::from_be_bytes([b0, b1, b2, b3])) << 1) | u64::from(b4 >> 7);
    let ext = (u64::from(b4 & 1) << 8) | u64::from(b5);
    Some(base * 300 + ext)
}

/// Score of `packet_size` as the period of sync bytes in `buf` (the reference's `analyze`).
pub(crate) fn sync_score(buf: &[u8], packet_size: usize, probe: bool) -> i32 {
    let mut stat = [0i32; FEC_PACKET_SIZE];
    let mut stat_all = 0i32;
    let mut best = 0i32;
    for (i, _) in buf
        .iter()
        .enumerate()
        .take(buf.len().saturating_sub(3))
        .filter(|(i, b)| {
            **b == SYNC_BYTE
                && (!probe
                    || buf.get(i + 1..i + 4).is_some_and(|header| {
                        let [a, b, flags] = *header.first_chunk::<3>().unwrap_or(&[0; 3]);
                        u16::from_be_bytes([a, b]) & 0x1fff == NULL_PID || flags & 0x30 != 0
                    }))
        })
    {
        if let Some(slot) = stat.get_mut(i % packet_size) {
            *slot += 1;
            stat_all += 1;
            best = best.max(*slot);
        }
    }
    best - (stat_all - 10 * best).max(0) / 10
}

/// The packet size of the stream starting at `buf` (188, 192 or 204), or `None` when no size wins clearly
/// (the reference's `get_packet_size` over its first 8 KiB).
pub fn detect_packet_size(buf: &[u8]) -> Option<usize> {
    let buf = buf.get(..PACKET_SIZE_PROBE_BYTES).unwrap_or(buf);
    let score = sync_score(buf, TS_PACKET_SIZE, false);
    let dvhs = sync_score(buf, M2TS_PACKET_SIZE, false);
    let fec = sync_score(buf, FEC_PACKET_SIZE, false);
    let mut margin = score.max(dvhs).min(fec).max(score.min(dvhs));
    if buf.len() < PACKET_SIZE_PROBE_BYTES {
        margin += PROBE_PACKET_MARGIN;
    }
    if score > margin {
        Some(TS_PACKET_SIZE)
    } else if dvhs > margin {
        Some(M2TS_PACKET_SIZE)
    } else if fec > margin {
        Some(FEC_PACKET_SIZE)
    } else {
        None
    }
}

/// Where a PES assembler is (the reference's `MPEGTS_HEADER` .. `MPEGTS_SKIP`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum PesState {
    Header,
    PesHeader,
    PesHeaderFill,
    Payload,
    Skip,
}

/// Reassembly state of one PES PID.
#[derive(Debug)]
struct PesAssembler {
    pid: u16,
    stream_type: u8,
    /// Opus in MPEG-TS (stream type 0x06, registration `Opus`): control headers are stripped from the payload.
    opus: bool,
    subtitle_clock: Option<(bool, Option<u64>)>,
    state: PesState,
    header: [u8; MAX_PES_HEADER],
    header_index: usize,
    pes_header_size: usize,
    packet_length: usize,
    pts: Option<u64>,
    dts: Option<u64>,
    pos: u64,
    data: Vec<u8>,
    corrupt: bool,
    last_cc: Option<u8>,
}

impl PesAssembler {
    fn new(pid: u16, stream_type: u8, opus: bool) -> Self {
        Self {
            pid,
            stream_type,
            opus,
            subtitle_clock: None,
            state: PesState::Skip,
            header: [0; MAX_PES_HEADER],
            header_index: 0,
            pes_header_size: 0,
            packet_length: 0,
            pts: None,
            dts: None,
            pos: 0,
            data: Vec::new(),
            corrupt: false,
            last_cc: None,
        }
    }

    fn reset(&mut self) {
        self.pts = None;
        self.dts = None;
        self.header_index = 0;
        self.data.clear();
        self.corrupt = false;
    }

    /// Takes the collected payload as a packet (the reference's `new_pes_packet`).
    fn emit(&mut self) -> TsPacket {
        let mut corrupt = self.corrupt;
        if self.packet_length != 0
            && self.pes_header_size.checked_add(self.data.len()) != self.packet_length.checked_add(PES_START_SIZE)
        {
            corrupt = true;
        }
        if self.opus {
            strip_opus_control_headers(&mut self.data);
        }
        let packet = TsPacket {
            pid: self.pid,
            stream_type: self.stream_type,
            pts: self.pts,
            dts: self.dts,
            pos: self.pos,
            data: std::mem::take(&mut self.data),
            corrupt,
        };
        self.reset();
        packet
    }

    /// Copies header bytes until `target` are collected; returns how many bytes of `buf` were used.
    fn fill_header(&mut self, buf: &[u8], target: usize) -> usize {
        let want = target.saturating_sub(self.header_index).min(buf.len());
        if let (Some(dst), Some(src)) = (
            self.header.get_mut(self.header_index..self.header_index + want),
            buf.get(..want),
        ) {
            dst.copy_from_slice(src);
            self.header_index += want;
            want
        } else {
            buf.len()
        }
    }

    /// Feeds one TS payload (the reference's `mpegts_push_data`); `emitted` is the reference's `stop_parse`.
    fn push(&mut self, mut buf: &[u8], is_start: bool, pos: u64, out: &mut Vec<TsPacket>, emitted: &mut bool) {
        if is_start {
            if self.state == PesState::Payload && !self.data.is_empty() {
                out.push(self.emit());
                *emitted = true;
            } else {
                self.reset();
            }
            self.state = PesState::Header;
            self.pos = pos;
        }
        while !buf.is_empty() {
            let used = match self.state {
                PesState::Header => {
                    let used = self.fill_header(buf, PES_START_SIZE);
                    if self.header_index == PES_START_SIZE {
                        self.start_header();
                    }
                    used
                }
                PesState::PesHeader => {
                    let used = self.fill_header(buf, PES_HEADER_SIZE);
                    if self.header_index == PES_HEADER_SIZE {
                        self.pes_header_size = PES_HEADER_SIZE + usize::from(self.header[8]);
                        self.state = PesState::PesHeaderFill;
                    }
                    used
                }
                PesState::PesHeaderFill => {
                    let used = self.fill_header(buf, self.pes_header_size);
                    if self.header_index == self.pes_header_size {
                        self.finish_header();
                    }
                    used
                }
                PesState::Payload => {
                    self.push_payload(buf, out, emitted);
                    buf.len()
                }
                PesState::Skip => buf.len(),
            };
            // Every state uses at least one byte of a non-empty buffer, so the loop advances.
            buf = buf.get(used.max(1)..).unwrap_or(&[]);
        }
    }

    /// Decides after the six start bytes: a PES with a header, one without, or not a PES at all.
    fn start_header(&mut self) {
        if self.header.get(..3) != Some(&[0, 0, 1]) {
            self.state = PesState::Skip;
            return;
        }
        let stream_id = self.header[3];
        if stream_id == 0xbe {
            // padding_stream
            self.state = PesState::Skip;
            return;
        }
        self.packet_length = usize::from(u16::from_be_bytes([self.header[4], self.header[5]]));
        // program_stream_map, private_stream_2, ECM, EMM, directory, DSM-CC, H.222.1 type E: no optional header.
        if matches!(stream_id, 0xbc | 0xbf | 0xf0 | 0xf1 | 0xff | 0xf2 | 0xf8) {
            self.pes_header_size = PES_START_SIZE;
            self.pts = None;
            self.dts = None;
            self.state = PesState::Payload;
            self.data.clear();
        } else {
            self.state = PesState::PesHeader;
        }
    }

    /// Reads PTS/DTS from the full header through `ts_pes` and switches to the payload.
    fn finish_header(&mut self) {
        let header = self.header.get(..self.pes_header_size).unwrap_or(&[]);
        match parse_pes_header(header) {
            Ok(parsed) => {
                self.pts = parsed.pts;
                self.dts = parsed.dts;
                // mpegts_push_data: clamp subtitle timestamps against the program PCR.
                if let Some((teletext, pcr)) = self.subtitle_clock {
                    if let Some(pcr) = pcr {
                        let threshold = if teletext { 12_654 } else { 900_000 };
                        let corrected = match self.dts {
                            Some(dts) if dts > pcr + threshold => Some(pcr + 12_654),
                            Some(dts) if dts >= pcr => None,
                            _ => Some(pcr),
                        };
                        if let Some(timestamp) = corrected {
                            self.pts = Some(timestamp);
                            self.dts = Some(timestamp);
                        }
                    } else if teletext {
                        self.pts = None;
                        self.dts = None;
                    }
                }
            }
            Err(_) => {
                // The reference reads marker-less timestamps as they are; SME drops them and marks the packet.
                self.pts = None;
                self.dts = None;
                self.corrupt = true;
            }
        }
        self.state = PesState::Payload;
        self.data.clear();
    }

    fn push_payload(&mut self, mut buf: &[u8], out: &mut Vec<TsPacket>, emitted: &mut bool) {
        let mut max_size = MAX_PES_PAYLOAD;
        let full = self.packet_length.saturating_add(PES_START_SIZE);
        if self.packet_length != 0 && full > self.pes_header_size {
            let payload_size = full - self.pes_header_size;
            if payload_size > MAX_PES_PAYLOAD {
                self.packet_length = 0;
            } else {
                max_size = payload_size;
            }
        }
        if !self.data.is_empty() && self.data.len().saturating_add(buf.len()) > max_size {
            out.push(self.emit());
            self.packet_length = 0;
            *emitted = true;
        } else if self.data.is_empty() && buf.len() > max_size {
            // A PES shorter than its TS packet, padded with stuffing bytes (FFmpeg issue #2392).
            buf = buf.get(..max_size).unwrap_or(buf);
        }
        // A payload above the limit was cut into pieces above, so `data` stays within MAX_PES_PAYLOAD + 184.
        self.data.extend_from_slice(buf);
        if !*emitted
            && self.packet_length != 0
            && self.pes_header_size.checked_add(self.data.len()) == self.packet_length.checked_add(PES_START_SIZE)
        {
            *emitted = true;
            out.push(self.emit());
            self.state = PesState::Skip;
        }
    }
}

/// Reassembly state of one PSI (PAT or PMT) PID.
#[derive(Debug, Default)]
struct SectionAssembler {
    buf: Vec<u8>,
    active: bool,
    last_cc: Option<u8>,
    /// Version and CRC of the last section handled (the reference's `skip_identical`).
    last_version: Option<(u8, [u8; 4])>,
}

impl SectionAssembler {
    /// Appends section bytes; returns complete sections (the reference's `write_section_data`).
    fn write(&mut self, data: &[u8], is_start: bool, sections: &mut Vec<Vec<u8>>) {
        if is_start {
            self.buf.clear();
            self.active = true;
        }
        if !self.active {
            return;
        }
        let room = MAX_SECTION_BYTES.saturating_sub(self.buf.len());
        self.buf
            .extend_from_slice(data.get(..room.min(data.len())).unwrap_or(&[]));
        // Several sections may follow each other in one payload; each turn removes one section or stops.
        loop {
            let (Some(&table_id), Some(&hi), Some(&lo)) = (self.buf.first(), self.buf.get(1), self.buf.get(2)) else {
                return;
            };
            if table_id == 0xff {
                self.active = false;
                self.buf.clear();
                return;
            }
            let total = 3 + usize::from(u16::from_be_bytes([hi & 0x0f, lo]));
            if self.buf.len() < total {
                if self.buf.len() >= MAX_SECTION_BYTES {
                    self.active = false;
                    self.buf.clear();
                }
                return;
            }
            sections.push(self.buf.drain(..total).collect());
        }
    }
}

/// What a PID carries.
#[derive(Debug)]
enum PidFilter {
    Section(SectionAssembler),
    Pes(usize),
}

/// The MPEG-TS demuxer over a complete file in memory.
#[derive(Debug)]
pub struct TsDemuxer<'a> {
    data: &'a [u8],
    raw_packet_size: usize,
    filters: Vec<Option<PidFilter>>,
    pes: Vec<PesAssembler>,
    /// Last PCR seen per PCR-carrying PID, in 27 MHz units.
    last_pcr: Vec<(u16, u64)>,
}

impl<'a> TsDemuxer<'a> {
    /// Detects the packet size and reads PAT/PMT from the first 5 MB, as the reference does before its first packet.
    pub fn new(data: &'a [u8]) -> Result<Self> {
        let raw_packet_size = detect_packet_size(data).ok_or(Error::Malformed(Malformed::new(0, NO_PACKET_SIZE)))?;
        let mut demuxer = Self {
            data,
            raw_packet_size,
            filters: Vec::new(),
            pes: Vec::new(),
            last_pcr: Vec::new(),
        };
        demuxer.scan_psi()?;
        Ok(demuxer)
    }

    /// The detected packet size: 188, 192 or 204.
    pub fn packet_size(&self) -> usize {
        self.raw_packet_size
    }

    /// Inspects the file for a single, stable program on aligned 188- or 192-byte packets.
    ///
    /// # Errors
    ///
    /// Returns malformed for missing tables or lost alignment and unsupported for changing program tables.
    pub fn stable_program(&self) -> Result<StableProgram> {
        program::inspect(self.data, self.raw_packet_size)
    }

    /// Last PCR of `pid` (27 MHz units) after [`TsDemuxer::packets`] has run.
    pub fn last_pcr(&self, pid: u16) -> Option<u64> {
        self.last_pcr.iter().find(|(p, _)| *p == pid).map(|(_, pcr)| *pcr)
    }

    /// PIDs with a PES assembler and their stream types, in PMT order.
    pub fn streams(&self) -> Vec<(u16, u8)> {
        self.pes.iter().map(|p| (p.pid, p.stream_type)).collect()
    }

    /// Walks the TS packets, calling `on_packet` with each 188-byte packet and its reported offset.
    /// Stops at the end of data or when resync fails (the reference's `read_packet` + `mpegts_resync`).
    fn walk(&self, limit: usize, mut on_packet: impl FnMut(&[u8], u64) -> bool) {
        let data = self.data.get(..limit.min(self.data.len())).unwrap_or(self.data);
        let mut pos = first_sync_offset(self.raw_packet_size);
        while let Step::Packet { start, reported } = next_ts_packet(data, &mut pos, self.raw_packet_size, 0, true) {
            let packet = data.get(start..start + TS_PACKET_SIZE).unwrap_or(&[]);
            if !on_packet(packet, reported) {
                return;
            }
        }
    }

    /// Reads PAT and PMT sections until every program has a PMT or `PSI_SCAN_BYTES` are read.
    fn scan_psi(&mut self) -> Result<()> {
        let mut scanner = PsiScanner::new();
        self.walk(PSI_SCAN_BYTES, |packet, _| scanner.on_packet(packet));
        let (filters, pes) = scanner.finish()?;
        self.filters = filters;
        self.pes = pes;
        Ok(())
    }

    /// Demuxes the whole buffer into PES packets in the reference's order, flushing open PES at the end.
    pub fn packets(&mut self) -> Vec<TsPacket> {
        let mut out = Vec::new();
        let mut filters = std::mem::take(&mut self.filters);
        let mut pes = std::mem::take(&mut self.pes);
        let mut last_pcr = std::mem::take(&mut self.last_pcr);
        self.walk(usize::MAX, |packet, pos| {
            handle_packet(packet, pos, &mut filters, &mut pes, &mut last_pcr, &mut out);
            true
        });
        flush(&mut pes, &mut out);
        self.filters = filters;
        self.pes = pes;
        self.last_pcr = last_pcr;
        out
    }
}

/// What [`next_ts_packet`] found.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Step {
    /// A TS packet at `data[start..start + 188]`, reported at absolute offset `reported`.
    Packet { start: usize, reported: u64 },
    /// The answer depends on bytes not buffered yet (only when not at the end of data).
    NeedMore,
    /// End of data, or resync failed: the walk is over.
    End,
}

/// The initial seek over the four-byte M2TS source timestamp.
fn first_sync_offset(raw_packet_size: usize) -> usize {
    if raw_packet_size == M2TS_PACKET_SIZE { 4 } else { 0 }
}

/// One step of the reference's `read_packet` + `mpegts_resync` over `data` at absolute offset `base`.
/// `pos` points to the expected sync byte, including after resync. On `NeedMore` the caller can drop
/// bytes before `pos` and retry when the input grows.
fn next_ts_packet(data: &[u8], pos: &mut usize, raw_packet_size: usize, base: u64, eof: bool) -> Step {
    loop {
        let start = *pos;
        let Some(packet) = data.get(start..start + TS_PACKET_SIZE) else {
            return if eof { Step::End } else { Step::NeedMore };
        };
        if packet.first() != Some(&SYNC_BYTE) {
            // The reference's special case: a packet shifted by 12 bytes (its sample 01c56b0dc1.ts).
            if packet.first() == Some(&0x80) && packet.get(12) == Some(&SYNC_BYTE) {
                *pos = start + 12;
                continue;
            }
            // Resync: scan from one raw packet back (never before the failed position + 1, so the walk
            // advances) for the next sync byte, at most MAX_RESYNC_SCAN bytes.
            let from = (start + TS_PACKET_SIZE).saturating_sub(raw_packet_size).max(*pos + 1);
            let end = from.saturating_add(MAX_RESYNC_SCAN);
            let window = data.get(from..end.min(data.len())).unwrap_or(&[]);
            match window.iter().position(|b| *b == SYNC_BYTE) {
                Some(found) => {
                    *pos = from + found;
                    continue;
                }
                None if !eof && end > data.len() => return Step::NeedMore,
                None => return Step::End,
            }
        }
        // The reference reports the offset just after the 188 bytes minus the raw packet size: the source
        // packet's start for M2TS, 16 bytes before the packet for 204-byte packets.
        let end = base.saturating_add(u64::try_from(start + TS_PACKET_SIZE).unwrap_or(u64::MAX));
        let reported = end.saturating_sub(u64::try_from(raw_packet_size).unwrap_or(u64::MAX));
        *pos += raw_packet_size;
        return Step::Packet { start, reported };
    }
}

/// The header pass: PAT and PMT sections until every program has its PMT.
#[derive(Debug)]
struct PsiScanner {
    programs: Vec<u16>,
    pmts_found: Vec<u16>,
    filters: Vec<Option<PidFilter>>,
    pes: Vec<PesAssembler>,
}

impl PsiScanner {
    fn new() -> Self {
        let mut filters: Vec<Option<PidFilter>> = std::iter::repeat_with(|| None).take(PID_COUNT).collect();
        if let Some(slot) = filters.get_mut(0) {
            *slot = Some(PidFilter::Section(SectionAssembler::default()));
        }
        Self {
            programs: Vec::new(),
            pmts_found: Vec::new(),
            filters,
            pes: Vec::new(),
        }
    }

    /// Feeds one TS packet; returns whether the scan wants more packets.
    fn on_packet(&mut self, packet: &[u8]) -> bool {
        let pid = packet_pid(packet);
        let Some(Some(PidFilter::Section(asm))) = self.filters.get_mut(usize::from(pid)) else {
            return true;
        };
        let mut sections = Vec::new();
        feed_section(asm, packet, &mut sections);
        for section in sections {
            if pid == 0 {
                apply_pat(&mut self.filters, &mut self.programs, &section);
            } else if apply_pmt(&mut self.filters, &mut self.pes, pid, &section) && !self.pmts_found.contains(&pid) {
                self.pmts_found.push(pid);
            }
        }
        self.programs.is_empty() || self.programs.iter().any(|p| !self.pmts_found.contains(p))
    }

    /// Ends the header pass: the section filters stay, the PES assemblers wait for a unit start.
    fn finish(self) -> Result<(Vec<Option<PidFilter>>, Vec<PesAssembler>)> {
        if self.pes.is_empty() {
            return Err(Error::Unsupported(NO_PES_STREAMS));
        }
        Ok((self.filters, self.pes))
    }
}

/// Whether a section repeats the last one handled on its PID (same version and CRC), recording it otherwise
/// (the reference's `skip_identical`).
fn skip_identical(filters: &mut [Option<PidFilter>], pid: u16, section: &[u8]) -> bool {
    let version = section.get(5).map_or(0, |b| (b >> 1) & 0x1f);
    let crc = match section.len().checked_sub(4).and_then(|at| section.get(at..)) {
        Some(&[a, b, c, d]) => [a, b, c, d],
        _ => return true,
    };
    let Some(Some(PidFilter::Section(asm))) = filters.get_mut(usize::from(pid)) else {
        return true;
    };
    if asm.last_version == Some((version, crc)) {
        return true;
    }
    asm.last_version = Some((version, crc));
    false
}

/// Handles a PAT section: every new program's PMT PID gets a section filter (the reference's `pat_cb`).
fn apply_pat(filters: &mut [Option<PidFilter>], programs: &mut Vec<u16>, section: &[u8]) {
    let Ok(pat) = parse_pat(section) else {
        return;
    };
    if skip_identical(filters, 0, section) {
        return;
    }
    install_pat(filters, programs, &pat);
}

fn install_pat(filters: &mut [Option<PidFilter>], programs: &mut Vec<u16>, pat: &[crate::ts_psi::PatProgram]) {
    for program in pat {
        if programs.len() >= MAX_PROGRAMS {
            return;
        }
        if let Some(slot @ None) = filters.get_mut(usize::from(program.pmt_pid)) {
            *slot = Some(PidFilter::Section(SectionAssembler::default()));
            programs.push(program.pmt_pid);
        }
    }
}

/// Handles a PMT section from `pid`: streams not followed yet get a PES assembler, waiting for a unit start
/// (the reference's `pmt_cb`; assemblers of streams a new version drops stay, as there). Returns whether the
/// section was a valid PMT.
fn apply_pmt(filters: &mut [Option<PidFilter>], pes: &mut Vec<PesAssembler>, pid: u16, section: &[u8]) -> bool {
    let Ok(pmt) = parse_pmt(section) else {
        return false;
    };
    if skip_identical(filters, pid, section) {
        return true;
    }
    for stream in pmt.streams {
        // Private and ISO/IEC 14496 sections and SCTE-35 are sections, not PES.
        if matches!(stream.stream_type, 0x05 | 0x13 | 0x86) || pes.len() >= MAX_PES_PIDS {
            continue;
        }
        if let Some(slot @ None) = filters.get_mut(usize::from(stream.pid)) {
            *slot = Some(PidFilter::Pes(pes.len()));
            let opus = stream.stream_type == 0x06 && stream.registration == Some(*b"Opus");
            pes.push(PesAssembler::new(stream.pid, stream.stream_type, opus));
        }
    }
    true
}

/// Offset and length of the Opus packet after the Opus-in-TS control header at the start of `buf`
/// (the Opus mapping for MPEG-TS; the reference's `parse_opus_ts_header` in `libavcodec/opus/parser.c`), or `None` when
/// `buf` does not start with a complete one.
fn opus_control_header(buf: &[u8]) -> Option<(usize, usize)> {
    let (&[first, flags], _) = buf.split_first_chunk::<2>()?;
    if u16::from_be_bytes([first, flags]) & OPUS_TS_MASK != OPUS_TS_HEADER {
        return None;
    }
    let mut at = 2usize;
    let mut payload = 0usize;
    // au_size: a run of 0xff bytes plus one more; every iteration consumes a byte.
    loop {
        let byte = *buf.get(at)?;
        at += 1;
        payload = payload.checked_add(usize::from(byte))?;
        if byte != 0xff {
            break;
        }
    }
    if flags & 0x10 != 0 {
        at = at.checked_add(2)?; // start trim
    }
    if flags & 0x08 != 0 {
        at = at.checked_add(2)?; // end trim
    }
    if flags & 0x04 != 0 {
        let len = *buf.get(at)?;
        at = at.checked_add(1 + usize::from(len))?;
    }
    let end = at.checked_add(payload)?;
    (end <= buf.len()).then_some((at, payload))
}

/// Removes the Opus-in-TS control headers from a PES payload, keeping the Opus packets back to back as the
/// reference's Opus parser returns them. Bytes from the first position without a complete header on are kept as
/// they are.
fn strip_opus_control_headers(data: &mut Vec<u8>) {
    let mut read = 0usize;
    let mut write = 0usize;
    while let Some((header, payload)) = opus_control_header(data.get(read..).unwrap_or(&[])) {
        // `opus_control_header` checked `read + header + payload <= data.len()`; `write <= read` always.
        let start = read + header;
        data.copy_within(start..start + payload, write);
        write += payload;
        read = start + payload;
    }
    if read != write {
        data.copy_within(read.., write);
        data.truncate(data.len() - (read - write));
    }
}

/// At the end the reference flushes open PES payloads one per call, lowest PID first.
fn flush(pes: &mut [PesAssembler], out: &mut Vec<TsPacket>) {
    let mut order: Vec<usize> = (0..pes.len()).collect();
    order.sort_by_key(|i| pes.get(*i).map_or(0, |p| p.pid));
    for index in order {
        if let Some(asm) = pes.get_mut(index)
            && asm.state == PesState::Payload
            && !asm.data.is_empty()
        {
            out.push(asm.emit());
            asm.state = PesState::Skip;
        }
    }
}

const NO_PACKET_SIZE: &str = "no MPEG-TS packet size found";
const NO_PES_STREAMS: &str = "MPEG-TS without a PMT listing PES streams";

/// Most bytes a [`TsStreamDemuxer`] holds: the header pass may keep up to `PSI_SCAN_BYTES` before it returns its
/// first packet, plus one pushed chunk of up to 1 MiB.
pub const MAX_STREAM_BUFFER: usize = PSI_SCAN_BYTES + 1_048_576;

/// Where a [`TsStreamDemuxer`] is.
#[derive(Debug)]
enum StreamState {
    /// Collecting the first `PACKET_SIZE_PROBE_BYTES` to find the packet size.
    Probe,
    /// The header pass, walking the buffer from its start without consuming it.
    Psi {
        raw_packet_size: usize,
        scanner: Box<PsiScanner>,
        pos: usize,
    },
    /// Returning packets; consumed bytes are dropped from the buffer.
    Demux {
        raw_packet_size: usize,
        filters: Vec<Option<PidFilter>>,
        pes: Vec<PesAssembler>,
        last_pcr: Vec<(u16, u64)>,
        pos: usize,
    },
    /// The end was reached and the open PES flushed.
    Done,
    /// The stream is not demuxable (no packet size, no PES streams).
    Failed(Failure),
}

/// Why a [`TsStreamDemuxer`] failed, kept to answer every later call the same way.
#[derive(Debug, Clone, Copy)]
enum Failure {
    NoPacketSize,
    NoPesStreams,
}

impl Failure {
    fn error(self) -> Error {
        match self {
            Self::NoPacketSize => Error::Malformed(Malformed::new(0, NO_PACKET_SIZE)),
            Self::NoPesStreams => Error::Unsupported(NO_PES_STREAMS),
        }
    }
}

/// The MPEG-TS demuxer fed incrementally: [`push`](Self::push) bytes as they arrive, take packets with
/// [`next_packet`](Self::next_packet) until it returns `None`, push more, and call [`finish`](Self::finish) at the
/// end of the input. The packets are the ones [`TsDemuxer::packets`] returns for the whole file, whatever the chunk
/// sizes.
#[derive(Debug)]
pub struct TsStreamDemuxer {
    buf: Vec<u8>,
    /// Absolute offset of `buf[0]`.
    base: u64,
    eof: bool,
    state: StreamState,
    packet_size: Option<usize>,
    ready: std::collections::VecDeque<TsPacket>,
    scratch: Vec<TsPacket>,
}

impl Default for TsStreamDemuxer {
    fn default() -> Self {
        Self::new()
    }
}

impl TsStreamDemuxer {
    /// A demuxer waiting for its first bytes.
    pub fn new() -> Self {
        Self {
            buf: Vec::new(),
            base: 0,
            eof: false,
            state: StreamState::Probe,
            packet_size: None,
            ready: std::collections::VecDeque::new(),
            scratch: Vec::new(),
        }
    }

    /// Appends input bytes. Refused (the bytes are not taken) when the buffer would exceed [`MAX_STREAM_BUFFER`]
    /// (take packets first) or after [`finish`](Self::finish).
    pub fn push(&mut self, bytes: &[u8]) -> Result<()> {
        if self.eof {
            return Err(Error::Unsupported("MPEG-TS stream push after finish"));
        }
        if self.buf.len().saturating_add(bytes.len()) > MAX_STREAM_BUFFER {
            return Err(Error::Unsupported(
                "MPEG-TS stream buffer full: take packets before pushing more",
            ));
        }
        self.buf.extend_from_slice(bytes);
        Ok(())
    }

    /// Marks the end of the input: the last packets and the open PES payloads become available.
    pub fn finish(&mut self) {
        self.eof = true;
    }

    /// The detected packet size once known: 188, 192 or 204.
    pub fn packet_size(&self) -> Option<usize> {
        self.packet_size
    }

    /// The next packet, or `None` when more input is needed (before [`finish`](Self::finish)) or the stream has
    /// ended (after it). Errors when the stream is not demuxable, as [`TsDemuxer::new`] does.
    pub fn next_packet(&mut self) -> Result<Option<TsPacket>> {
        loop {
            if let Some(packet) = self.ready.pop_front() {
                return Ok(Some(packet));
            }
            match &mut self.state {
                StreamState::Done => return Ok(None),
                StreamState::Failed(failure) => return Err(failure.error()),
                StreamState::Probe => {
                    if self.buf.len() < PACKET_SIZE_PROBE_BYTES && !self.eof {
                        return Ok(None);
                    }
                    self.packet_size = detect_packet_size(&self.buf);
                    self.state = match self.packet_size {
                        Some(raw_packet_size) => StreamState::Psi {
                            raw_packet_size,
                            scanner: Box::new(PsiScanner::new()),
                            pos: first_sync_offset(raw_packet_size),
                        },
                        None => StreamState::Failed(Failure::NoPacketSize),
                    };
                }
                StreamState::Psi {
                    raw_packet_size,
                    scanner,
                    pos,
                } => {
                    // Same view as the in-memory header pass: the first PSI_SCAN_BYTES, ended there.
                    let view = self.buf.get(..PSI_SCAN_BYTES.min(self.buf.len())).unwrap_or(&[]);
                    let view_eof = self.eof || self.buf.len() >= PSI_SCAN_BYTES;
                    let raw_packet_size = *raw_packet_size;
                    let done = loop {
                        match next_ts_packet(view, pos, raw_packet_size, 0, view_eof) {
                            Step::Packet { start, .. } => {
                                if !scanner.on_packet(view.get(start..start + TS_PACKET_SIZE).unwrap_or(&[])) {
                                    break true;
                                }
                            }
                            Step::NeedMore => break false,
                            Step::End => break true,
                        }
                    };
                    if !done {
                        return Ok(None);
                    }
                    let scanner = std::mem::replace(scanner, Box::new(PsiScanner::new()));
                    self.state = match scanner.finish() {
                        Ok((filters, pes)) => StreamState::Demux {
                            raw_packet_size,
                            filters,
                            pes,
                            last_pcr: Vec::new(),
                            pos: first_sync_offset(raw_packet_size),
                        },
                        Err(_) => StreamState::Failed(Failure::NoPesStreams),
                    };
                }
                StreamState::Demux {
                    raw_packet_size,
                    filters,
                    pes,
                    last_pcr,
                    pos,
                } => {
                    match next_ts_packet(&self.buf, pos, *raw_packet_size, self.base, self.eof) {
                        Step::Packet { start, reported } => {
                            let packet = self.buf.get(start..start + TS_PACKET_SIZE).unwrap_or(&[]);
                            handle_packet(packet, reported, filters, pes, last_pcr, &mut self.scratch);
                            self.ready.extend(self.scratch.drain(..));
                        }
                        Step::NeedMore => {
                            // Nothing before `pos` is read again (resync scans start after it): drop it.
                            let consumed = (*pos).min(self.buf.len());
                            self.buf.drain(..consumed);
                            self.base = self.base.saturating_add(u64::try_from(consumed).unwrap_or(u64::MAX));
                            *pos -= consumed;
                            return Ok(None);
                        }
                        Step::End => {
                            flush(pes, &mut self.scratch);
                            self.ready.extend(self.scratch.drain(..));
                            self.buf = Vec::new();
                            self.state = StreamState::Done;
                        }
                    }
                }
            }
        }
    }
}

fn packet_pid(packet: &[u8]) -> u16 {
    match packet.get(1..3) {
        Some(&[hi, lo]) => u16::from_be_bytes([hi & 0x1f, lo]),
        _ => NULL_PID,
    }
}

/// The payload of a TS packet after its adaptation field, or `None` when it carries none.
fn payload(packet: &[u8]) -> Option<&[u8]> {
    let afc = (*packet.get(3)? >> 4) & 3;
    if afc & 1 == 0 {
        return None;
    }
    let start = if afc & 2 != 0 {
        5 + usize::from(*packet.get(4)?)
    } else {
        4
    };
    packet.get(start..TS_PACKET_SIZE).filter(|p| !p.is_empty())
}

/// Continuity check (the reference's `handle_packet`): returns whether the counter is as expected.
fn check_cc(last_cc: &mut Option<u8>, packet: &[u8], pid: u16) -> bool {
    let header = packet.get(3).copied().unwrap_or(0);
    let afc = (header >> 4) & 3;
    let cc = header & 0x0f;
    let discontinuity = afc & 2 != 0
        && packet.get(4).is_some_and(|len| *len != 0)
        && packet.get(5).is_some_and(|flags| flags & 0x80 != 0);
    let ok = match *last_cc {
        None => true,
        Some(last) => {
            let expected = if afc & 1 != 0 { (last + 1) & 0x0f } else { last };
            pid == NULL_PID || discontinuity || expected == cc
        }
    };
    *last_cc = Some(cc);
    ok
}

fn feed_section(asm: &mut SectionAssembler, packet: &[u8], sections: &mut Vec<Vec<u8>>) {
    let cc_ok = check_cc(&mut asm.last_cc, packet, packet_pid(packet));
    if packet.get(3).is_some_and(|h| (h >> 4) & 3 == 0) {
        return;
    }
    let is_start = packet.get(1).is_some_and(|b| b & 0x40 != 0);
    let Some(p) = payload(packet) else {
        return;
    };
    if is_start {
        let Some((&len, rest)) = p.split_first() else {
            return;
        };
        let len = usize::from(len);
        if len > rest.len() {
            return;
        }
        if len != 0 && cc_ok {
            asm.write(rest.get(..len).unwrap_or(&[]), false, sections);
        }
        if let Some(tail) = rest.get(len..).filter(|t| !t.is_empty()) {
            asm.write(tail, true, sections);
        }
    } else if cc_ok {
        asm.write(p, false, sections);
    }
}

fn handle_packet(
    packet: &[u8],
    pos: u64,
    filters: &mut [Option<PidFilter>],
    pes: &mut Vec<PesAssembler>,
    last_pcr: &mut Vec<(u16, u64)>,
    out: &mut Vec<TsPacket>,
) {
    let pid = packet_pid(packet);
    if let Some(pcr) = parse_pcr(packet) {
        if let Some(entry) = last_pcr.iter_mut().find(|(p, _)| *p == pid) {
            entry.1 = pcr;
        } else if last_pcr.len() < MAX_PES_PIDS {
            last_pcr.push((pid, pcr));
        }
    }
    let index = match filters.get_mut(usize::from(pid)) {
        Some(Some(PidFilter::Pes(index))) => *index,
        Some(Some(PidFilter::Section(asm))) => {
            // PAT and PMT updates after the header pass: new programs and streams are followed.
            let mut sections = Vec::new();
            feed_section(asm, packet, &mut sections);
            for section in sections {
                if pid == 0 {
                    let Ok(pat) = parse_pat(&section) else { continue };
                    if skip_identical(filters, 0, &section) {
                        continue;
                    }
                    let mut programs: Vec<u16> = filters
                        .iter()
                        .enumerate()
                        .filter(|(p, f)| *p != 0 && matches!(f, Some(PidFilter::Section(_))))
                        .filter_map(|(p, _)| u16::try_from(p).ok())
                        .collect();
                    install_pat(filters, &mut programs, &pat);
                } else {
                    apply_pmt(filters, pes, pid, &section);
                }
            }
            return;
        }
        _ => return,
    };
    let Some(asm) = pes.get_mut(index) else {
        return;
    };
    handle_pes_packet(packet, pos, asm, out);
}

fn handle_pes_packet(packet: &[u8], pos: u64, asm: &mut PesAssembler, out: &mut Vec<TsPacket>) {
    if packet.get(3).is_none_or(|header| header & 0x30 == 0) {
        return;
    }
    let cc_ok = check_cc(&mut asm.last_cc, packet, asm.pid);
    let tei = packet.get(1).is_some_and(|b| b & 0x80 != 0);
    if !cc_ok || tei {
        asm.corrupt = true;
    }
    let Some(p) = payload(packet) else {
        return;
    };
    let is_start = packet.get(1).is_some_and(|b| b & 0x40 != 0);
    // As in the reference, a flag raised here belongs to the PES this packet ends (emitted on a unit start)
    // or continues; a new PES starts clean.
    let mut emitted = false;
    asm.push(p, is_start, pos, out, &mut emitted);
}

#[cfg(test)]
mod tests {
    use super::*;

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/h264_aac.ts");

    #[test]
    fn detect_packet_size_fixture_is_188() {
        assert_eq!(detect_packet_size(FIXTURE), Some(TS_PACKET_SIZE));
    }

    #[test]
    fn detect_packet_size_m2ts_and_fec_are_found() {
        let mut m2ts = Vec::new();
        let mut fec = Vec::new();
        for packet in FIXTURE.chunks_exact(TS_PACKET_SIZE) {
            m2ts.extend_from_slice(&[0, 0, 0, 0]);
            m2ts.extend_from_slice(packet);
            fec.extend_from_slice(packet);
            fec.extend_from_slice(&[0; 16]);
        }
        assert_eq!(detect_packet_size(&m2ts), Some(M2TS_PACKET_SIZE));
        assert_eq!(detect_packet_size(&fec), Some(FEC_PACKET_SIZE));
        assert_eq!(detect_packet_size(&[0u8; 4096]), None);
    }

    #[test]
    fn packets_fixture_first_pts_match_ts_pes() {
        let mut demuxer = TsDemuxer::new(FIXTURE).expect("fixture demuxer");
        let packets = demuxer.packets();
        let video = packets.iter().find(|p| p.pid == 0x100).expect("video packet");
        let audio = packets.iter().find(|p| p.pid == 0x101).expect("audio packet");
        assert_eq!((video.pts, video.dts), (Some(137_520), Some(137_520)));
        assert_eq!((audio.pts, audio.dts), (Some(126_000), Some(126_000)));
        assert!(packets.iter().all(|p| !p.corrupt));
    }

    #[test]
    fn packets_two_programs_video_match_reference_ffprobe() {
        // jellyfin-ffmpeg 8.1.3-1 `ffprobe -show_packets` on the fixture: (pts = dts, size, pos).
        const PROGRAM_A: [(u64, usize, u64); 5] = [
            (127_920, 1775, 752),
            (136_920, 17, 6016),
            (145_920, 170, 12_596),
            (154_920, 156, 13_912),
            (163_920, 341, 21_056),
        ];
        const PROGRAM_B: [(u64, usize, u64); 5] = [
            (127_920, 2062, 3196),
            (136_920, 113, 6204),
            (145_920, 193, 12_972),
            (154_920, 291, 14_100),
            (163_920, 210, 21_432),
        ];
        let file = include_bytes!("../tests/fixtures/ts_two_programs.ts");
        let mut demuxer = TsDemuxer::new(file).expect("demuxer");
        assert_eq!(demuxer.streams().len(), 4);
        let packets = demuxer.packets();
        for (pid, expected) in [(0x100, PROGRAM_A), (0x102, PROGRAM_B)] {
            let got: Vec<_> = packets
                .iter()
                .filter(|p| p.pid == pid)
                .map(|p| {
                    assert_eq!(p.pts, p.dts);
                    (p.pts.unwrap_or(0), p.data.len(), p.pos)
                })
                .collect();
            assert_eq!(got, expected);
        }
    }

    #[test]
    fn packets_cc_error_marks_packet_corrupt() {
        let mut file = FIXTURE.to_vec();
        // Drop one video TS packet in the middle: the next one on that PID breaks its continuity counter.
        let index = file
            .chunks_exact(TS_PACKET_SIZE)
            .enumerate()
            .skip(10)
            .find(|(_, p)| packet_pid(p) == 0x100 && p[1] & 0x40 == 0)
            .map(|(i, _)| i)
            .expect("a continuation packet");
        file.drain(index * TS_PACKET_SIZE..(index + 1) * TS_PACKET_SIZE);
        let packets = TsDemuxer::new(&file).expect("demuxer").packets();
        assert!(packets.iter().any(|p| p.pid == 0x100 && p.corrupt));
    }

    #[test]
    fn packets_garbage_between_packets_resyncs() {
        let mut file = FIXTURE.get(..TS_PACKET_SIZE * 20).expect("prefix").to_vec();
        file.extend_from_slice(&[0x11; 77]);
        file.extend_from_slice(FIXTURE.get(TS_PACKET_SIZE * 20..).expect("rest"));
        let clean = TsDemuxer::new(FIXTURE).expect("clean").packets().len();
        let resynced = TsDemuxer::new(&file).expect("resynced").packets().len();
        assert!(resynced + 2 >= clean, "resync lost too much: {resynced} of {clean}");
    }

    #[test]
    fn packets_truncated_files_never_fail() {
        for cut in [0, 1, 187, 188, 189, 1000, FIXTURE.len() / 2, FIXTURE.len() - 1] {
            if let Ok(mut demuxer) = TsDemuxer::new(FIXTURE.get(..cut).unwrap_or_default()) {
                let _ = demuxer.packets();
            }
        }
    }

    #[test]
    fn opus_control_header_reads_size_trims_and_extension() {
        // 0x7fe0 prefix, no flags, au_size 3.
        assert_eq!(opus_control_header(&[0x7f, 0xe0, 3, 1, 2, 3]), Some((3, 3)));
        // au_size 255 + 1 = 256 needs 256 payload bytes.
        let mut long = vec![0x7f, 0xe0, 0xff, 1];
        long.extend(std::iter::repeat_n(9u8, 256));
        assert_eq!(opus_control_header(&long), Some((4, 256)));
        assert_eq!(opus_control_header(long.get(..long.len() - 1).unwrap_or(&[])), None);
        // Start and end trim (2 bytes each) and a 2-byte control extension.
        assert_eq!(
            opus_control_header(&[0x7f, 0xfc, 1, 0, 0, 0, 0, 2, 7, 7, 0xaa]),
            Some((10, 1))
        );
        // Not a control header, or truncated inside it.
        assert_eq!(opus_control_header(&[0x7f, 0xc0, 1, 0]), None);
        assert_eq!(opus_control_header(&[0x7f, 0xe0, 0xff]), None);
        assert_eq!(opus_control_header(&[0x7f]), None);
    }

    #[test]
    fn strip_opus_control_headers_keeps_packets_and_a_bad_tail() {
        let mut data = vec![0x7f, 0xe0, 2, 0xa1, 0xa2, 0x7f, 0xf0, 1, 0, 0, 0xb1, 0x11, 0x22];
        strip_opus_control_headers(&mut data);
        assert_eq!(data, vec![0xa1, 0xa2, 0xb1, 0x11, 0x22]);
        let mut plain = vec![1, 2, 3];
        strip_opus_control_headers(&mut plain);
        assert_eq!(plain, vec![1, 2, 3]);
    }

    #[test]
    fn parse_pcr_reads_base_and_extension() {
        let mut packet = [0u8; TS_PACKET_SIZE];
        packet[..12].copy_from_slice(&[
            0x47,
            0x01,
            0x00,
            0x20,
            7,
            0x10,
            0x00,
            0x00,
            0x00,
            0x01,
            0x80 | 0x01,
            0x02,
        ]);
        assert_eq!(parse_pcr(&packet), Some(3 * 300 + 0x102));
        packet[5] = 0;
        assert_eq!(parse_pcr(&packet), None);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            if let Ok(mut demuxer) = TsDemuxer::new(&bytes) {
                let _ = demuxer.packets();
            }
        }

        #[test]
        fn mutated_fixture_never_panics(flips in proptest::collection::vec((0usize..FIXTURE.len(), proptest::num::u8::ANY), 1..64)) {
            let mut file = FIXTURE.to_vec();
            for (index, value) in flips {
                if let Some(byte) = file.get_mut(index) {
                    *byte = value;
                }
            }
            if let Ok(mut demuxer) = TsDemuxer::new(&file) {
                let _ = demuxer.packets();
            }
        }
    }
}
