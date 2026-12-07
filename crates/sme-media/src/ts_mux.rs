// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: the MPEG-TS muxer ported to Rust (TS-05), 2026-11-19.
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2002-2004 Michael Niedermayer <michaelni@gmx.at>
// Derived from: ffmpeg/libavformat/mpegtsenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/utils.c @ 1041abdc962f

//! The MPEG-TS muxer (TS-05): a port of `mpegtsenc.c` (C only) with its default options, for the codecs
//! the copy lines serve (H.264, HEVC, AAC, AC-3, E-AC-3).
//!
//! [`TsWriter`] is the packet writer: the PSI sections with their CRC (`mpegts_write_section`,
//! `mpegts_write_section1`), the PAT, the PMT with the registration and language descriptors of those codecs, the SDT
//! with the default provider and service names, and the PES writer (`mpegts_write_pes`) with its VBR PCR schedule,
//! the random-access flag, the PAT/PMT/SDT retransmission (`retransmit_si_info`) and the adaptation-field stuffing of
//! the last packet, in the reference's order. [`TsMuxer`] is the layer above (`mpegts_write_packet_internal`,
//! `mpegts_write_flush`): the first-DTS PCR offset, the `max_delay` shift, missing H.264/HEVC access unit delimiters,
//! ADTS headers for raw AAC, and audio frames collected into one PES up to `pes_payload_size` or half the delay. The
//! extradata a key frame gets after the AUD (`extradd`) follows the reference's scan, whose start-code search
//! (`avpriv_find_start_code`, `libavcodec/utils.c`) is ported exactly. Length-prefixed input is turned into Annex B
//! by [`crate::mp4toannexb`] before it reaches the muxer, as the reference's automatic bitstream filter does.
//!
//! Inside the HLS muxer ([`crate::remux::ts_run`]) the PAT/PMT and SDT periods are `INT_MAX / 2 − 1` seconds (one
//! table set per segment) and [`TsMuxer::resend_headers`] is called at every segment start (`mpegts_flags
//! resend_headers`).
//!
//! Defaults (`mpegts_init`, `options[]`): one service, `service_id` 1, `transport_stream_id` 1,
//! `original_network_id` 0xff01, PMT PID 0x1000, stream PIDs from 0x100, tables version 0, provider `FFmpeg`, service
//! `Service01`, service type 1 (digital TV), PAT/PMT every 0.1 s and SDT every 0.5 s of PCR, VBR (`muxrate` 1).

use crate::ts_psi::crc32_mpeg;

/// Bytes per transport packet.
pub const TS_PACKET_SIZE: usize = 188;
const SYNC_BYTE: u8 = 0x47;
const STUFFING_BYTE: u8 = 0xff;
/// `PCR_TIME_BASE`: 27 MHz.
pub const PCR_TIME_BASE: i64 = 27_000_000;
/// `SYSTEM_CLOCK_FREQUENCY_DIVISOR`: 27 MHz / 90 kHz.
const PCR_PER_90K: i64 = 300;
const PAT_PID: u16 = 0x0000;
const SDT_PID: u16 = 0x0011;
/// `DEFAULT_PMT_START_PID` and `DEFAULT_START_PID` (`mpegtsenc.c`).
const PMT_PID: u16 = 0x1000;
const FIRST_STREAM_PID: u16 = 0x0100;
const PAT_TID: u8 = 0x00;
const PMT_TID: u8 = 0x02;
const SDT_TID: u8 = 0x42;
const SERVICE_DESCRIPTOR: u8 = 0x48;
const REGISTRATION_DESCRIPTOR: u8 = 0x05;
const ISO_639_LANGUAGE_DESCRIPTOR: u8 = 0x0a;
/// `SECTION_LENGTH`: the section payload limit.
const SECTION_LENGTH: usize = 1020;
const DEFAULT_PROVIDER_NAME: &[u8] = b"FFmpeg";
const DEFAULT_SERVICE_NAME: &[u8] = b"Service01";
const DEFAULT_SID: u16 = 0x0001;
const DEFAULT_TSID: u16 = 0x0001;
const DEFAULT_ONID: u16 = 0xff01;
/// `PAT_RETRANS_TIME` and `SDT_RETRANS_TIME` in ms.
const PAT_RETRANS_MS: i64 = 100;
const SDT_RETRANS_MS: i64 = 500;
const STREAM_ID_VIDEO_STREAM_0: u8 = 0xe0;
const STREAM_ID_AUDIO_STREAM_0: u8 = 0xc0;
const STREAM_ID_PRIVATE_STREAM_1: u8 = 0xbd;

/// The codecs this muxer writes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsCodec {
    /// H.264 (stream type 0x1b).
    H264,
    /// HEVC (0x24, with the `HEVC` registration descriptor).
    Hevc,
    /// AAC in ADTS (0x0f).
    Aac,
    /// AC-3, ATSC (0x81, `AC-3` registration descriptor).
    Ac3,
    /// E-AC-3, ATSC (0x87, `EAC3` registration descriptor).
    Eac3,
}

impl TsCodec {
    pub(crate) fn is_video(self) -> bool {
        matches!(self, Self::H264 | Self::Hevc)
    }

    /// `get_dvb_stream_type` for the default flags.
    fn stream_type(self) -> u8 {
        match self {
            Self::H264 => 0x1b,
            Self::Hevc => 0x24,
            Self::Aac => 0x0f,
            Self::Ac3 => 0x81,
            Self::Eac3 => 0x87,
        }
    }

    /// `get_pes_stream_id` outside M2TS mode.
    fn pes_stream_id(self) -> u8 {
        match self {
            Self::H264 | Self::Hevc => STREAM_ID_VIDEO_STREAM_0,
            Self::Aac => STREAM_ID_AUDIO_STREAM_0,
            Self::Ac3 | Self::Eac3 => STREAM_ID_PRIVATE_STREAM_1,
        }
    }
}

/// What the muxer needs to know about a stream.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TsStreamSetup {
    /// The codec.
    pub codec: TsCodec,
    /// The `language` tag when the input stream has one (any value, `und` included, writes the descriptor; only a
    /// missing tag is the reference's default).
    pub language: Option<String>,
    /// The PCR period in 27 MHz units when this stream carries the PCR (`enable_pcr_generation_for_stream`); the caller
    /// computes it from the frame duration (VBR default).
    pub pcr_period: Option<i64>,
    /// The stream's extradata as the muxer's stream parameters hold it: inserted after the AUD of an H.264 IDR or HEVC
    /// IRAP access unit without parameter sets when it is Annex B (`extradd`); an `avcC`/`hvcC` record (first byte 1)
    /// is never inserted. Empty: none.
    pub extradata: Vec<u8>,
}

struct StreamState {
    setup: TsStreamSetup,
    pid: u16,
    cc: u8,
    prev_payload_key: bool,
    last_pcr: i64,
}

/// A PSI table's PID and continuity counter (`MpegTSSection`).
struct Section {
    pid: u16,
    cc: u8,
}

/// The MPEG-TS packet writer with the reference's default options.
pub struct TsWriter {
    streams: Vec<StreamState>,
    pat: Section,
    pmt: Section,
    sdt: Section,
    pcr_pid: u16,
    last_pat_ts: Option<i64>,
    last_sdt_ts: Option<i64>,
    pat_period: i64,
    sdt_period: i64,
    /// `MPEGTS_FLAG_REEMIT_PAT_PMT`: PAT, PMT and SDT before the next PES.
    reemit: bool,
    /// `max_delay` in 90 kHz units (`av_rescale(s->max_delay, 90000, AV_TIME_BASE)`).
    delay: i64,
    out: Vec<u8>,
}

impl TsWriter {
    /// A writer for `streams` (at most 0x1e00 of them, in order: their PIDs are 0x100 onward). `max_delay_us` is the
    /// muxer's `max_delay` option (Jellyfin's TS line sends 5000000).
    #[must_use]
    pub fn new(streams: Vec<TsStreamSetup>, max_delay_us: i64) -> Self {
        // select_pcr_streams: the first video stream, else the first stream.
        let pcr_index = streams.iter().position(|s| s.codec.is_video()).unwrap_or(0);
        let first_pcr = rescale(max_delay_us, PCR_TIME_BASE, 1_000_000);
        let streams: Vec<StreamState> = streams
            .into_iter()
            .zip(FIRST_STREAM_PID..)
            .map(|(setup, pid)| {
                let period = setup.pcr_period.unwrap_or(0);
                StreamState {
                    setup,
                    pid,
                    cc: 15,
                    prev_payload_key: false,
                    last_pcr: first_pcr.saturating_sub(period),
                }
            })
            .collect();
        let pcr_pid = streams.get(pcr_index).map_or(0x1fff, |s| s.pid);
        Self {
            streams,
            pat: Section { pid: PAT_PID, cc: 15 },
            pmt: Section { pid: PMT_PID, cc: 15 },
            sdt: Section { pid: SDT_PID, cc: 15 },
            pcr_pid,
            last_pat_ts: None,
            last_sdt_ts: None,
            pat_period: rescale(PAT_RETRANS_MS * 1000, PCR_TIME_BASE, 1_000_000),
            sdt_period: rescale(SDT_RETRANS_MS * 1000, PCR_TIME_BASE, 1_000_000),
            reemit: false,
            delay: rescale(max_delay_us, 90_000, 1_000_000),
            out: Vec::new(),
        }
    }

    /// Takes the bytes written so far.
    pub fn take_output(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.out)
    }

    /// The `pat_period` and `sdt_period` options in microseconds (defaults 100 ms and 500 ms).
    pub fn set_si_periods_us(&mut self, pat_us: i64, sdt_us: i64) {
        self.pat_period = rescale(pat_us, PCR_TIME_BASE, 1_000_000);
        self.sdt_period = rescale(sdt_us, PCR_TIME_BASE, 1_000_000);
    }

    /// `mpegts_flags resend_headers`: the next PES is preceded by the SDT, PAT and PMT.
    pub fn resend_headers(&mut self) {
        self.reemit = true;
    }

    /// `first_pcr += dts * 300` for the first packet's DTS (before the muxer's delay is added): moves every PCR
    /// stream's first PCR with it.
    fn add_first_dts(&mut self, dts: i64) {
        let shift = dts.saturating_mul(PCR_PER_90K);
        for stream in &mut self.streams {
            stream.last_pcr = stream.last_pcr.saturating_add(shift);
        }
    }

    /// `mpegts_write_section`: the section with its CRC, split into packets of `section`'s PID.
    fn write_section(out: &mut Vec<u8>, section: &mut Section, mut buf: Vec<u8>) {
        let crc = crc32_mpeg(&buf);
        buf.extend_from_slice(&crc.to_be_bytes());
        let mut rest = buf.as_slice();
        let mut first = true;
        while !rest.is_empty() {
            let mut packet = Vec::with_capacity(TS_PACKET_SIZE);
            packet.push(SYNC_BYTE);
            let high = u8::try_from(section.pid >> 8).unwrap_or(0x1f);
            packet.push(if first { high | 0x40 } else { high });
            packet.push(section.pid.to_be_bytes()[1]);
            section.cc = (section.cc + 1) & 0xf;
            packet.push(0x10 | section.cc);
            if first {
                packet.push(0); // pointer field
            }
            let take = (TS_PACKET_SIZE - packet.len()).min(rest.len());
            let (now, later) = rest.split_at(take);
            packet.extend_from_slice(now);
            packet.resize(TS_PACKET_SIZE, STUFFING_BYTE);
            out.extend_from_slice(&packet);
            rest = later;
            first = false;
        }
    }

    /// `mpegts_write_section1`: the long section header around `data`.
    fn section1(tid: u8, id: u16, data: &[u8]) -> Vec<u8> {
        let flags: u16 = if tid == SDT_TID { 0xf000 } else { 0xb000 };
        let length = u16::try_from(data.len() + 5 + 4).unwrap_or(0x3ff);
        let mut section = Vec::with_capacity(data.len() + 12);
        section.push(tid);
        section.extend_from_slice(&(flags | length).to_be_bytes());
        section.extend_from_slice(&id.to_be_bytes());
        section.push(0xc1); // version 0, current_next_indicator
        section.push(0); // section_number
        section.push(0); // last_section_number
        section.extend_from_slice(data);
        section
    }

    fn write_pat(&mut self) {
        let mut data = Vec::new();
        data.extend_from_slice(&DEFAULT_SID.to_be_bytes());
        data.extend_from_slice(&(0xe000 | self.pmt.pid).to_be_bytes());
        Self::write_section(
            &mut self.out,
            &mut self.pat,
            Self::section1(PAT_TID, DEFAULT_TSID, &data),
        );
    }

    fn write_pmt(&mut self) {
        let mut data = Vec::new();
        data.extend_from_slice(&(0xe000 | self.pcr_pid).to_be_bytes());
        data.extend_from_slice(&0xf000u16.to_be_bytes()); // program_info_length 0
        for stream in &self.streams {
            if data.len() > SECTION_LENGTH - 32 {
                break;
            }
            data.push(stream.setup.codec.stream_type());
            data.extend_from_slice(&(0xe000 | stream.pid).to_be_bytes());
            let length_at = data.len();
            data.extend_from_slice(&[0, 0]);
            match stream.setup.codec {
                TsCodec::Ac3 => registration(&mut data, *b"AC-3"),
                TsCodec::Eac3 => registration(&mut data, *b"EAC3"),
                TsCodec::Hevc => registration(&mut data, *b"HEVC"),
                TsCodec::H264 | TsCodec::Aac => {}
            }
            if !stream.setup.codec.is_video() {
                if let Some(language) = &stream.setup.language {
                    language_descriptor(&mut data, language);
                }
            }
            let length = u16::try_from(data.len() - length_at - 2).unwrap_or(0) | 0xf000;
            if let Some(slot) = data.get_mut(length_at..length_at + 2) {
                slot.copy_from_slice(&length.to_be_bytes());
            }
        }
        Self::write_section(
            &mut self.out,
            &mut self.pmt,
            Self::section1(PMT_TID, DEFAULT_SID, &data),
        );
    }

    fn write_sdt(&mut self) {
        let mut data = Vec::new();
        data.extend_from_slice(&DEFAULT_ONID.to_be_bytes());
        data.push(0xff);
        data.extend_from_slice(&DEFAULT_SID.to_be_bytes());
        data.push(0xfc);
        let loop_at = data.len();
        data.extend_from_slice(&[0, 0]);
        data.push(SERVICE_DESCRIPTOR);
        let descriptor_at = data.len();
        data.push(0);
        data.push(0x01); // service_type: digital_tv
        for name in [DEFAULT_PROVIDER_NAME, DEFAULT_SERVICE_NAME] {
            data.push(u8::try_from(name.len()).unwrap_or(0));
            data.extend_from_slice(name);
        }
        let descriptor_length = u8::try_from(data.len() - descriptor_at - 1).unwrap_or(0);
        if let Some(slot) = data.get_mut(descriptor_at) {
            *slot = descriptor_length;
        }
        // running_status 4 (running), free_CA_mode 0.
        let loop_length = (4u16 << 13) | u16::try_from(data.len() - loop_at - 2).unwrap_or(0);
        if let Some(slot) = data.get_mut(loop_at..loop_at + 2) {
            slot.copy_from_slice(&loop_length.to_be_bytes());
        }
        Self::write_section(
            &mut self.out,
            &mut self.sdt,
            Self::section1(SDT_TID, DEFAULT_TSID, &data),
        );
    }

    /// `retransmit_si_info` without NIT (the `nit` flag is off by default).
    fn retransmit_si_info(&mut self, force_pat: bool, force_sdt: bool, pcr: Option<i64>) {
        let sdt_due = pcr.is_some_and(|pcr| {
            self.last_sdt_ts
                .is_none_or(|last| pcr.saturating_sub(last) >= self.sdt_period)
        });
        if sdt_due || force_sdt {
            if let Some(pcr) = pcr {
                self.last_sdt_ts = Some(self.last_sdt_ts.map_or(pcr, |last| last.max(pcr)));
            }
            self.write_sdt();
        }
        let due = pcr.is_some_and(|pcr| {
            self.last_pat_ts
                .is_none_or(|last| pcr.saturating_sub(last) >= self.pat_period)
        });
        if due || force_pat {
            if let Some(pcr) = pcr {
                self.last_pat_ts = Some(self.last_pat_ts.map_or(pcr, |last| last.max(pcr)));
            }
            self.write_pat();
            self.write_pmt();
        }
    }

    /// `mpegts_write_pes` for stream `index`: a PES header in front of `payload`, cut into packets, the last one
    /// filled by adaptation-field stuffing. `pts`/`dts` are in 90 kHz units.
    pub fn write_pes(&mut self, index: usize, payload: &[u8], pts: Option<i64>, dts: Option<i64>, key: bool) {
        let Some(stream) = self.streams.get(index) else { return };
        let codec = stream.setup.codec;
        let mut force_pat = codec.is_video() && key && !stream.prev_payload_key;
        let mut force_sdt = false;
        if self.reemit {
            force_pat = true;
            force_sdt = true;
            self.reemit = false;
        }
        let mut rest = payload;
        let mut is_start = true;
        while !rest.is_empty() {
            let pcr = dts.map(|dts| dts.saturating_sub(self.delay).saturating_mul(PCR_PER_90K));
            self.retransmit_si_info(force_pat, force_sdt, pcr);
            force_pat = false;
            force_sdt = false;
            let Some(stream) = self.streams.get_mut(index) else {
                return;
            };
            let period = stream.setup.pcr_period.unwrap_or(0);
            let mut write_pcr = false;
            if let Some(pcr) = pcr.filter(|_| period != 0) {
                if pcr.saturating_sub(stream.last_pcr) >= period && is_start {
                    stream.last_pcr = pcr.saturating_sub(period).max(stream.last_pcr.saturating_add(period));
                    write_pcr = true;
                }
            }
            let mut packet = [0u8; TS_PACKET_SIZE];
            packet[0] = SYNC_BYTE;
            let high = u8::try_from(stream.pid >> 8).unwrap_or(0x1f);
            packet[1] = if is_start { high | 0x40 } else { high };
            packet[2] = stream.pid.to_be_bytes()[1];
            stream.cc = (stream.cc + 1) & 0xf;
            packet[3] = 0x10 | stream.cc;
            let mut q = 4usize;
            if key && is_start && pts.is_some() {
                if period != 0 {
                    write_pcr = true;
                }
                set_af_flag(&mut packet, 0x40);
                q = payload_start(&packet);
            }
            if write_pcr {
                set_af_flag(&mut packet, 0x10);
                q = payload_start(&packet);
                let pcr = pcr.unwrap_or(0);
                if let Some(slot) = packet.get_mut(q..q + 6) {
                    write_pcr_bits(slot, pcr);
                }
                packet[4] += 6;
                q = payload_start(&packet);
            }
            if is_start {
                let mut header = vec![0x00, 0x00, 0x01, codec.pes_stream_id()];
                let mut flags = 0u8;
                let mut header_len = 0usize;
                if pts.is_some() {
                    header_len += 5;
                    flags |= 0x80;
                }
                let both = matches!((pts, dts), (Some(p), Some(d)) if p != d);
                if both {
                    header_len += 5;
                    flags |= 0x40;
                }
                let len = rest.len() + header_len + 3;
                // Too long for the field, or video (`omit_video_pes_length` is on by default): 0.
                let len = if len > 0xffff || codec.is_video() { 0 } else { len };
                header.extend_from_slice(&u16::try_from(len).unwrap_or(0).to_be_bytes());
                header.push(0x80);
                header.push(flags);
                header.push(u8::try_from(header_len).unwrap_or(0));
                if let Some(pts) = pts {
                    header.extend_from_slice(&pts_bytes(flags >> 6, pts));
                }
                if let (true, Some(dts)) = (both, dts) {
                    header.extend_from_slice(&pts_bytes(1, dts));
                }
                if let Some(slot) = packet.get_mut(q..q + header.len()) {
                    slot.copy_from_slice(&header);
                }
                q += header.len();
                is_start = false;
            }
            let take = (TS_PACKET_SIZE - q).min(rest.len());
            let stuffing = TS_PACKET_SIZE - q - take;
            if stuffing > 0 {
                if packet[3] & 0x20 != 0 {
                    let af_len = usize::from(packet[4]) + 1;
                    packet.copy_within(4 + af_len..q, 4 + af_len + stuffing);
                    packet[4] += u8::try_from(stuffing).unwrap_or(0);
                    if let Some(slot) = packet.get_mut(4 + af_len..4 + af_len + stuffing) {
                        slot.fill(STUFFING_BYTE);
                    }
                } else {
                    packet.copy_within(4..q, 4 + stuffing);
                    packet[3] |= 0x20;
                    packet[4] = u8::try_from(stuffing - 1).unwrap_or(0);
                    if stuffing >= 2 {
                        packet[5] = 0;
                        if let Some(slot) = packet.get_mut(6..4 + stuffing) {
                            slot.fill(STUFFING_BYTE);
                        }
                    }
                }
            }
            let (now, later) = rest.split_at(take);
            if let Some(slot) = packet.get_mut(TS_PACKET_SIZE - take..) {
                slot.copy_from_slice(now);
            }
            rest = later;
            self.out.extend_from_slice(&packet);
        }
        if let Some(stream) = self.streams.get_mut(index) {
            stream.prev_payload_key = key;
        }
    }
}

/// `DEFAULT_PES_PAYLOAD_SIZE` after `mpegts_init`'s rounding: audio frames are collected into one PES up to this size.
const PES_PAYLOAD_SIZE: usize = 2930;
/// An H.264 access unit delimiter for any slice type (`mpegts_write_packet_internal`).
const H264_AUD: [u8; 2] = [9, 0xf0];
/// An HEVC access unit delimiter (type 35) for any slice type.
const HEVC_AUD: [u8; 3] = [35 << 1, 0x01, 0x50];

/// What the ADTS header of an AAC stream carries (`adts_write_frame_header`), from its AudioSpecificConfig.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AdtsConfig {
    /// The audio object type (2 for AAC-LC); written as `object_type - 1` (two bits).
    pub object_type: u8,
    /// The sampling frequency index (four bits).
    pub sample_rate_index: u8,
    /// The channel configuration (three bits).
    pub channel_config: u8,
}

impl AdtsConfig {
    /// The 7-byte ADTS header (no CRC) for a raw AAC frame of `payload_len` bytes; `None` when the frame is longer
    /// than the 13-bit length field allows.
    #[must_use]
    pub fn header(self, payload_len: usize) -> Option<[u8; 7]> {
        let length = u64::try_from(payload_len.checked_add(7)?)
            .ok()
            .filter(|l| *l < 1 << 13)?;
        let profile = u64::from(self.object_type.checked_sub(1)? & 3);
        let bits: u64 = (0xfff << 44)
            | (1 << 40) // protection_absent
            | (profile << 38)
            | (u64::from(self.sample_rate_index & 0xf) << 34)
            | (u64::from(self.channel_config & 7) << 30)
            | (length << 13)
            | (0x7ff << 2); // buffer fullness: VBR
        let b = bits.to_be_bytes();
        Some([b[1], b[2], b[3], b[4], b[5], b[6], b[7]])
    }
}

/// `avpriv_find_start_code`: scans `data` from `p` for the next `00 00 01`, keeping the last four bytes in `state`;
/// returns the position after the byte that follows the start code (or `data.len()`). At the end without a start code,
/// `state` holds the last four bytes, as in the C function.
fn find_start_code(data: &[u8], mut p: usize, state: &mut u32) -> usize {
    let end = data.len();
    if p >= end {
        return end;
    }
    for _ in 0..3 {
        let tmp = *state << 8;
        *state = tmp.wrapping_add(u32::from(data.get(p).copied().unwrap_or(0)));
        p += 1;
        if tmp == 0x100 || p == end {
            return p;
        }
    }
    let at = |i: usize| data.get(i).copied().unwrap_or(0);
    while p < end {
        let (a, b, c) = (at(p - 1), at(p - 2), at(p - 3));
        if a > 1 {
            p += 3;
        } else if b != 0 {
            p += 2;
        } else if c != 0 || a != 1 {
            p += 1;
        } else {
            p += 1;
            break;
        }
    }
    let q = p.min(end).saturating_sub(4);
    *state = u32::from_be_bytes([at(q), at(q + 1), at(q + 2), at(q + 3)]);
    q + 4
}

/// `AV_RB24` of the extradata (zero padding past a short buffer).
fn rb24(data: &[u8]) -> u32 {
    let at = |i: usize| u32::from(data.get(i).copied().unwrap_or(0));
    (at(0) << 16) | (at(1) << 8) | at(2)
}

/// `h26x_prefix_aud`: a four-byte start code, the AUD and `extra` in front of the access unit.
fn prefixed(aud: &[u8], extra: &[u8], data: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(4 + aud.len() + extra.len() + data.len());
    out.extend_from_slice(&[0, 0, 0, 1]);
    out.extend_from_slice(aud);
    out.extend_from_slice(extra);
    out.extend_from_slice(data);
    out
}

/// The H.264 branch of `mpegts_write_packet_internal`: an AUD in front of an access unit without one, the extradata
/// after it for an IDR access unit without an SPS when the extradata is Annex B; `None` when the unit stays as it is.
fn h264_access_unit(data: &[u8], extradata: &[u8], key: bool) -> Option<Vec<u8>> {
    let end = data.len();
    let mut extradd = if key { extradata.len() } else { 0 };
    if extradd > 0 && rb24(extradata) > 1 {
        extradd = 0;
    }
    let (mut p, mut state) = (0usize, u32::MAX);
    let mut found_aud: Option<(usize, usize)> = None;
    let mut nal_type;
    loop {
        p = find_start_code(data, p, &mut state);
        nal_type = state & 0x1f;
        if nal_type == 7 {
            extradd = 0;
        }
        if nal_type == 9 {
            found_aud = Some((p.saturating_sub(4), (p + 1).min(end)));
        }
        if !(p < end && nal_type != 5 && nal_type != 1 && (extradd > 0 || found_aud.is_none())) {
            break;
        }
    }
    if nal_type != 5 {
        extradd = 0;
    }
    let extra = extradata.get(..extradd).unwrap_or_default();
    match found_aud {
        None => Some(prefixed(&H264_AUD, extra, data)),
        Some(_) if extradd == 0 => None,
        Some((aud, aud_end)) => {
            // Move the AUD to the front and put the extradata after it.
            let mut out = Vec::with_capacity(end + 1 + extradd);
            out.push(0);
            out.extend_from_slice(data.get(aud..aud_end).unwrap_or_default());
            out.extend_from_slice(extra);
            out.extend_from_slice(data.get(..aud).unwrap_or_default());
            out.extend_from_slice(data.get(aud_end..).unwrap_or_default());
            Some(out)
        }
    }
}

/// The HEVC branch: the scan runs over parameter sets and SEI (type 32 and up) and stops at an AUD or the first VCL
/// unit; an IRAP access unit without a VPS gets Annex B extradata after the inserted AUD.
fn hevc_access_unit(data: &[u8], extradata: &[u8], key: bool) -> Option<Vec<u8>> {
    let end = data.len();
    let mut extradd = if key { extradata.len() } else { 0 };
    if extradd > 0 && rb24(extradata) > 1 {
        extradd = 0;
    }
    let (mut p, mut state) = (0usize, u32::MAX);
    let mut nal_type;
    loop {
        p = find_start_code(data, p, &mut state);
        nal_type = (state >> 1) & 0x3f;
        if nal_type == 32 {
            extradd = 0;
        }
        if !(p < end && nal_type != 35 && nal_type >= 32) {
            break;
        }
    }
    if !(16..24).contains(&nal_type) {
        extradd = 0;
    }
    (nal_type != 35).then(|| prefixed(&HEVC_AUD, extradata.get(..extradd).unwrap_or_default(), data))
}

/// `ff_check_h264_startcode` / `check_h26x_startcode`: a packet must start with a start code (an error only for the
/// stream's first packet; later ones are written with a warning in the reference).
fn has_start_code(data: &[u8]) -> bool {
    data.len() >= 5 && (data.get(..4) == Some(&[0, 0, 0, 1]) || data.get(..3) == Some(&[0, 0, 1]))
}

/// Per-stream state of the packet layer (`MpegTSWriteStream`'s payload buffer).
#[derive(Default)]
struct Pending {
    payload: Vec<u8>,
    pts: Option<i64>,
    dts: Option<i64>,
    key: bool,
}

/// The MPEG-TS muxer above [`TsWriter`]: `mpegts_write_packet_internal` and `mpegts_write_flush` with the default
/// options (`copyts` off, no Opus, no extradata insertion: SPS/PPS come in-band, as `h264_mp4toannexb` leaves them).
pub struct TsMuxer {
    writer: TsWriter,
    adts: Vec<Option<AdtsConfig>>,
    pending: Vec<Pending>,
    /// `av_rescale(max_delay, 90000, AV_TIME_BASE)`.
    delay_90k: i64,
    first_dts_checked: bool,
    /// Packets written per stream (`st->nb_frames`).
    frames: Vec<u64>,
}

/// Why the muxer refused a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TsMuxError {
    /// The stream index is out of range.
    NoSuchStream,
    /// A packet without PTS or DTS (`first pts and dts value must be set`; later packets need them too here).
    MissingTimestamp,
    /// An AAC packet shorter than 2 bytes, or a raw AAC frame without an [`AdtsConfig`] or too long for ADTS.
    BadAac,
    /// The first H.264/HEVC packet of a stream does not start with a start code (length-prefixed input that was not
    /// converted to Annex B).
    NoStartCode,
}

impl TsMuxer {
    /// A muxer for `streams`; `adts` gives, per stream, the ADTS header fields for AAC streams whose packets come
    /// without ADTS headers (from MP4 or Matroska). `max_delay_us` is the `max_delay` option.
    #[must_use]
    pub fn new(streams: Vec<TsStreamSetup>, adts: Vec<Option<AdtsConfig>>, max_delay_us: i64) -> Self {
        let count = streams.len();
        let mut adts = adts;
        adts.resize(count, None);
        Self {
            writer: TsWriter::new(streams, max_delay_us),
            adts,
            pending: (0..count).map(|_| Pending::default()).collect(),
            delay_90k: rescale(max_delay_us, 90_000, 1_000_000),
            first_dts_checked: false,
            frames: vec![0; count],
        }
    }

    /// Takes the bytes written so far.
    pub fn take_output(&mut self) -> Vec<u8> {
        self.writer.take_output()
    }

    /// The `pat_period` and `sdt_period` options in microseconds ([`TsWriter::set_si_periods_us`]).
    pub fn set_si_periods_us(&mut self, pat_us: i64, sdt_us: i64) {
        self.writer.set_si_periods_us(pat_us, sdt_us);
    }

    /// `mpegts_flags resend_headers` ([`TsWriter::resend_headers`]).
    pub fn resend_headers(&mut self) {
        self.writer.resend_headers();
    }

    /// `mpegts_write_packet_internal`: one access unit (video) or audio frame, timestamps in 90 kHz units.
    ///
    /// # Errors
    /// [`TsMuxError`] when the packet cannot be written; nothing is written then.
    pub fn write_packet(
        &mut self,
        index: usize,
        data: &[u8],
        pts: Option<i64>,
        dts: Option<i64>,
        key: bool,
    ) -> Result<(), TsMuxError> {
        let codec = self
            .writer
            .streams
            .get(index)
            .ok_or(TsMuxError::NoSuchStream)?
            .setup
            .codec;
        let (Some(pts), Some(dts)) = (pts, dts) else {
            return Err(TsMuxError::MissingTimestamp);
        };
        let mut owned = None;
        match codec {
            TsCodec::H264 | TsCodec::Hevc => {
                let stream = self.writer.streams.get(index).ok_or(TsMuxError::NoSuchStream)?;
                if !has_start_code(data) && self.frames.get(index).copied().unwrap_or(0) == 0 {
                    return Err(TsMuxError::NoStartCode);
                }
                let extradata = &stream.setup.extradata;
                owned = if codec == TsCodec::H264 {
                    h264_access_unit(data, extradata, key)
                } else {
                    hevc_access_unit(data, extradata, key)
                };
            }
            TsCodec::Aac => {
                let head = data.first_chunk::<2>().ok_or(TsMuxError::BadAac)?;
                if u16::from_be_bytes(*head) & 0xfff0 != 0xfff0 {
                    let config = self.adts.get(index).copied().flatten().ok_or(TsMuxError::BadAac)?;
                    let header = config.header(data.len()).ok_or(TsMuxError::BadAac)?;
                    let mut framed = Vec::with_capacity(data.len() + header.len());
                    framed.extend_from_slice(&header);
                    framed.extend_from_slice(data);
                    owned = Some(framed);
                }
            }
            _ => {}
        }
        let buf = owned.as_deref().unwrap_or(data);
        if let Some(frames) = self.frames.get_mut(index) {
            *frames += 1;
        }
        if !self.first_dts_checked {
            self.writer.add_first_dts(dts);
            self.first_dts_checked = true;
        }
        let delay = self.delay_90k.saturating_mul(2);
        let max_audio_delay = self.delay_90k / 2;
        let (pts, dts) = (pts.saturating_add(delay), dts.saturating_add(delay));
        let pending = self.pending.get_mut(index).ok_or(TsMuxError::NoSuchStream)?;
        if !pending.payload.is_empty()
            && (pending.payload.len() + buf.len() > PES_PAYLOAD_SIZE
                || pending
                    .dts
                    .is_some_and(|first| dts.saturating_sub(first) >= max_audio_delay))
        {
            self.writer
                .write_pes(index, &pending.payload, pending.pts, pending.dts, pending.key);
            pending.payload.clear();
        }
        if codec.is_video() || buf.len() > PES_PAYLOAD_SIZE {
            self.writer.write_pes(index, buf, Some(pts), Some(dts), key);
            return Ok(());
        }
        if pending.payload.is_empty() {
            pending.pts = Some(pts);
            pending.dts = Some(dts);
            pending.key = key;
        }
        pending.payload.extend_from_slice(buf);
        Ok(())
    }

    /// `mpegts_write_flush`: writes the audio frames still collected.
    pub fn flush(&mut self) {
        for (index, pending) in self.pending.iter_mut().enumerate() {
            if !pending.payload.is_empty() {
                self.writer
                    .write_pes(index, &pending.payload, pending.pts, pending.dts, pending.key);
                pending.payload.clear();
            }
        }
    }
}

/// `put_registration_descriptor`.
fn registration(data: &mut Vec<u8>, tag: [u8; 4]) {
    data.extend_from_slice(&[REGISTRATION_DESCRIPTOR, 4]);
    data.extend_from_slice(&tag);
}

/// The ISO 639 descriptor for a comma-separated list of three-letter codes (audio type 0, `mpegts_write_pmt`).
fn language_descriptor(data: &mut Vec<u8>, language: &str) {
    if language.len() < 3 {
        return;
    }
    data.push(ISO_639_LANGUAGE_DESCRIPTOR);
    let length_at = data.len();
    data.push(0);
    let mut length = 0u8;
    for code in language.split(',').filter(|code| code.len() == 3) {
        if length >= 255 / 4 * 4 {
            break;
        }
        data.extend_from_slice(code.as_bytes());
        data.push(0); // audio_type: undefined
        length += 4;
    }
    if let Some(slot) = data.get_mut(length_at) {
        *slot = length;
    }
}

/// `set_af_flag`.
fn set_af_flag(packet: &mut [u8; TS_PACKET_SIZE], flag: u8) {
    if packet[3] & 0x20 == 0 {
        packet[3] |= 0x20;
        packet[4] = 1;
        packet[5] = 0;
    }
    packet[5] |= flag;
}

/// `get_ts_payload_start`.
fn payload_start(packet: &[u8; TS_PACKET_SIZE]) -> usize {
    if packet[3] & 0x20 != 0 {
        5 + usize::from(packet[4])
    } else {
        4
    }
}

/// `write_pcr_bits`: 33-bit base, 6 reserved bits, 9-bit extension.
fn write_pcr_bits(out: &mut [u8], pcr: i64) {
    let low = pcr.rem_euclid(PCR_PER_90K);
    let high = pcr.div_euclid(PCR_PER_90K) & 0x1_ffff_ffff;
    // 33 + 6 + 9 bits = 48 bits, big-endian in the low six bytes of a u64.
    let bits = (u64::try_from(high).unwrap_or(0) << 15) | 0x7e00 | u64::try_from(low).unwrap_or(0);
    if let (Some(slot), Some(bytes)) = (out.get_mut(..6), bits.to_be_bytes().get(2..)) {
        slot.copy_from_slice(bytes);
    }
}

/// `write_pts`: four marker bits, then the 33-bit timestamp in three parts, each followed by a marker bit.
fn pts_bytes(fourbits: u8, pts: i64) -> [u8; 5] {
    let pts = u64::try_from(pts & 0x1_ffff_ffff).unwrap_or(0);
    let bits = (u64::from(fourbits & 0xf) << 36)
        | ((pts >> 30) << 33)
        | (1 << 32)
        | (((pts >> 15) & 0x7fff) << 17)
        | (1 << 16)
        | ((pts & 0x7fff) << 1)
        | 1;
    let b = bits.to_be_bytes();
    [b[3], b[4], b[5], b[6], b[7]]
}

/// The PCR period of a VBR stream (`enable_pcr_generation_for_stream`): the largest multiple of the frame period
/// (27 MHz units, rounded up) that is at most 100 ms; 1 when the frame period is unknown or longer.
#[must_use]
pub fn vbr_pcr_period(frame_period: i64) -> i64 {
    if frame_period > 0 && frame_period <= PCR_TIME_BASE / 10 {
        frame_period * (PCR_TIME_BASE / 10 / frame_period)
    } else {
        1
    }
}

/// `av_rescale` (round to nearest, half away from zero) for non-negative inputs.
fn rescale(a: i64, b: i64, c: i64) -> i64 {
    let value = (i128::from(a) * i128::from(b) + i128::from(c) / 2) / i128::from(c);
    i64::try_from(value).unwrap_or(i64::MAX)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ts_demux::TsDemuxer;

    fn codec(stream_type: u8) -> TsCodec {
        match stream_type {
            0x1b => TsCodec::H264,
            0x24 => TsCodec::Hevc,
            0x0f => TsCodec::Aac,
            0x81 => TsCodec::Ac3,
            0x87 => TsCodec::Eac3,
            other => panic!("stream type {other:#x} not in the fixtures"),
        }
    }

    /// One input packet rebuilt from a reference file: stream, payload, PTS and DTS before the muxer's shift, key.
    type Frame = (usize, Vec<u8>, i64, i64, bool);

    /// Splits a reference file's PES packets back into the packets the muxer was given (video access units, single
    /// audio frames with their timestamps), in the interleaver's order (DTS, then stream index).
    fn input_frames(reference: &[u8], shift: i64, sample_rates: &[i64]) -> (Vec<(u16, u8)>, Vec<Frame>) {
        let mut demuxer = TsDemuxer::new(reference).expect("reference demuxes");
        let packets = demuxer.packets();
        let streams = demuxer.streams();
        let mut frames = Vec::new();
        for packet in &packets {
            let index = streams
                .iter()
                .position(|(pid, _)| *pid == packet.pid)
                .expect("known pid");
            let codec = codec(streams[index].1);
            let pts = i64::try_from(packet.pts.expect("pts")).expect("pts") - shift;
            let dts = packet.dts.map_or(pts, |d| i64::try_from(d).expect("dts") - shift);
            if codec.is_video() {
                let start = usize::try_from(packet.pos).expect("pos");
                let ts = &reference[start..start + TS_PACKET_SIZE];
                let key = ts[3] & 0x20 != 0 && ts[4] > 0 && ts[5] & 0x40 != 0;
                frames.push((index, packet.data.clone(), pts, dts, key));
                continue;
            }
            let (samples, rate) = (if codec == TsCodec::Aac { 1024 } else { 1536 }, sample_rates[index]);
            let mut at = 0usize;
            let mut count = 0i64;
            while at < packet.data.len() {
                let rest = &packet.data[at..];
                let size = if codec == TsCodec::Aac {
                    (usize::from(rest[3] & 3) << 11) | (usize::from(rest[4]) << 3) | usize::from(rest[5] >> 5)
                } else {
                    usize::try_from(crate::ac3_header::parse(rest).expect("AC-3 header").frame_size).expect("size")
                };
                let offset = rescale(count * samples, 90_000, rate);
                frames.push((index, rest[..size].to_vec(), pts + offset, dts + offset, true));
                at += size;
                count += 1;
            }
        }
        frames.sort_by_key(|(index, _, _, dts, _)| (*dts, *index));
        (streams, frames)
    }

    fn mux_matches(name: &str, languages: &[Option<&str>], pcr_period: i64, max_delay_us: i64, rates: &[i64]) {
        let path = format!("{}/tests/fixtures/ts_mux/{name}", env!("CARGO_MANIFEST_DIR"));
        let reference = std::fs::read(&path).expect("fixture");
        let shift = rescale(max_delay_us, 90_000, 1_000_000) * 2;
        let (streams, frames) = input_frames(&reference, shift, rates);
        let pcr_index = streams.iter().position(|(_, t)| codec(*t).is_video()).unwrap_or(0);
        let setups = streams
            .iter()
            .zip(languages)
            .enumerate()
            .map(|(i, ((_, stream_type), language))| TsStreamSetup {
                codec: codec(*stream_type),
                language: language.map(str::to_owned),
                pcr_period: (i == pcr_index).then_some(pcr_period),
                extradata: Vec::new(),
            })
            .collect();
        let mut muxer = TsMuxer::new(setups, Vec::new(), max_delay_us);
        for (index, data, pts, dts, key) in &frames {
            muxer
                .write_packet(*index, data, Some(*pts), Some(*dts), *key)
                .expect("packet");
        }
        muxer.flush();
        let ours = muxer.take_output();
        let first_diff = ours.iter().zip(&reference).position(|(a, b)| a != b);
        assert_eq!(
            (ours.len(), first_diff),
            (reference.len(), None),
            "{name}: first difference at byte {first_diff:?} (packet {:?})",
            first_diff.map(|at| at / TS_PACKET_SIZE)
        );
    }

    #[test]
    fn muxer_audio_only_matches_the_reference() {
        mux_matches("aac.ts", &[None], vbr_pcr_period(576_000), 700_000, &[48_000]);
    }

    #[test]
    fn muxer_h264_ac3_matches_the_reference() {
        mux_matches(
            "h264_ac3.ts",
            &[None, Some("eng")],
            vbr_pcr_period(1_080_000),
            700_000,
            &[0, 48_000],
        );
    }

    #[test]
    fn muxer_hevc_aac_eac3_matches_the_reference() {
        let rates = [0, 44_100, 48_000];
        mux_matches(
            "hevc_aac_eac3.ts",
            &[None, None, Some("und")],
            vbr_pcr_period(1_125_000),
            5_000_000,
            &rates,
        );
    }

    #[test]
    fn muxer_inserts_auds_and_adts_headers() {
        let setups = vec![
            TsStreamSetup {
                codec: TsCodec::H264,
                language: None,
                pcr_period: Some(1),
                extradata: Vec::new(),
            },
            TsStreamSetup {
                codec: TsCodec::Aac,
                language: None,
                pcr_period: None,
                extradata: Vec::new(),
            },
        ];
        let adts = AdtsConfig {
            object_type: 2,
            sample_rate_index: 3,
            channel_config: 2,
        };
        let mut muxer = TsMuxer::new(setups, vec![None, Some(adts)], 0);
        assert_eq!(adts.header(10), Some([0xff, 0xf1, 0x4c, 0x80, 0x02, 0x3f, 0xfc]));
        muxer
            .write_packet(0, &[0, 0, 1, 0x65, 0x88], Some(0), Some(0), true)
            .expect("video");
        let out = muxer.take_output();
        let pes = out.windows(4).position(|w| w == [0, 0, 1, 0xe0]).expect("video PES");
        // PES header (9 + 5 bytes PTS), then the AUD in front of the IDR slice.
        assert_eq!(&out[pes + 14..pes + 25], &[0, 0, 0, 1, 9, 0xf0, 0, 0, 1, 0x65, 0x88]);
        assert_eq!(
            muxer.write_packet(1, &[0x21], Some(0), Some(0), true),
            Err(TsMuxError::BadAac)
        );
        assert_eq!(
            muxer.write_packet(2, &[0, 0], Some(0), Some(0), true),
            Err(TsMuxError::NoSuchStream)
        );
        assert_eq!(
            muxer.write_packet(0, &[0, 0], None, Some(0), true),
            Err(TsMuxError::MissingTimestamp)
        );
        assert_eq!(hevc_access_unit(&[0, 0, 1, 0x40, 1, 0, 0, 1, 0x46, 1], &[], true), None);
        assert!(hevc_access_unit(&[0, 0, 1, 0x26, 1], &[], true).is_some());
    }

    #[test]
    fn timestamps_pack_like_write_pts_and_write_pcr_bits() {
        assert_eq!(pts_bytes(2, 0x1_2345_6789), [0x29, 0x8d, 0x15, 0xcf, 0x13]);
        let mut pcr = [0u8; 6];
        write_pcr_bits(&mut pcr, 600 * 300 + 7);
        assert_eq!(pcr, [0, 0, 1, 0x2c, 0x7e, 7]);
        assert_eq!(vbr_pcr_period(1_080_000), 2_160_000);
        assert_eq!(vbr_pcr_period(0), 1);
    }
}
