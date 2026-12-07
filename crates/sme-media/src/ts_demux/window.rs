// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! PES packets from a packet-aligned view with a previously validated PMT.

use super::{
    MAX_PES_PIDS, PesAssembler, StableProgram, TS_PACKET_SIZE, TsPacket, flush, handle_pes_packet, packet_pid,
    parse_pcr,
};
use crate::malformed::{Error, Result};
use std::collections::VecDeque;

pub(crate) struct WindowPackets<'a> {
    packets: std::slice::Chunks<'a, u8>,
    pes: Vec<PesAssembler>,
    ready: VecDeque<TsPacket>,
    scratch: Vec<TsPacket>,
    position: u64,
    stride: u64,
    flush_at_end: bool,
    subtitle_pcr_pid: Option<u16>,
    subtitle_pcr: Option<u64>,
}

impl<'a> WindowPackets<'a> {
    pub(crate) fn new(data: &'a [u8], stride: usize, sync: u64, program: &StableProgram, eof: bool) -> Result<Self> {
        if program.pmt.streams.len() > MAX_PES_PIDS {
            return Err(Error::Unsupported("MPEG-TS program has too many streams"));
        }
        let mut pes: Vec<PesAssembler> = Vec::new();
        for stream in &program.pmt.streams {
            if pes.iter().any(|assembler| assembler.pid == stream.pid) {
                return Err(Error::Unsupported("MPEG-TS program reuses a PID"));
            }
            let mut assembler = PesAssembler::new(
                stream.pid,
                stream.stream_type,
                stream.stream_type == 0x06 && stream.registration == Some(*b"Opus"),
            );
            if stream.stream_type == 0x06 {
                let descriptor = crate::ts_descriptors::parse(&stream.descriptors, stream.stream_type, true)?;
                assembler.subtitle_clock = match descriptor.codec_override.map(|codec| codec.codec_name) {
                    Some("dvb_subtitle") => Some((false, None)),
                    Some("dvb_teletext") => Some((true, None)),
                    _ => None,
                };
            }
            pes.push(assembler);
        }
        let subtitle_pcr_pid = pes
            .iter()
            .any(|assembler| assembler.subtitle_clock.is_some())
            .then_some(program.pmt.pcr_pid);
        Ok(Self {
            packets: data.chunks(stride),
            pes,
            ready: VecDeque::new(),
            scratch: Vec::new(),
            position: sync,
            stride: stride as u64,
            flush_at_end: eof,
            subtitle_pcr_pid,
            subtitle_pcr: None,
        })
    }
}

impl Iterator for WindowPackets<'_> {
    type Item = TsPacket;

    fn next(&mut self) -> Option<TsPacket> {
        loop {
            if let Some(packet) = self.ready.pop_front() {
                return Some(packet);
            }
            if let Some(packet) = self.packets.next().and_then(|raw| raw.get(..TS_PACKET_SIZE)) {
                let pos = self
                    .position
                    .saturating_add(TS_PACKET_SIZE as u64)
                    .saturating_sub(self.stride);
                self.position = self.position.saturating_add(self.stride);
                let pid = packet_pid(packet);
                if self.subtitle_pcr_pid == Some(pid)
                    && let Some(pcr) = parse_pcr(packet)
                {
                    self.subtitle_pcr = Some(pcr / 300);
                }
                if let Some(assembler) = self.pes.iter_mut().find(|assembler| assembler.pid == pid) {
                    if let Some((_, pcr)) = &mut assembler.subtitle_clock {
                        *pcr = self.subtitle_pcr;
                    }
                    handle_pes_packet(packet, pos, assembler, &mut self.scratch);
                }
            } else if std::mem::take(&mut self.flush_at_end) {
                flush(&mut self.pes, &mut self.scratch);
            } else {
                return None;
            }
            self.ready.extend(self.scratch.drain(..));
        }
    }
}
