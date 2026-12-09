// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Matroska/WebM [`PacketSource`] (PROBE-04c): every frame of the mapped tracks as a [`Packet`], with the timestamps
//! the reference demuxer reports. Clusters (sized, or of unknown size as live streams write them) are scanned for
//! `SimpleBlock` and `BlockGroup`/`Block`; lacing (Xiph, fixed-size, EBML) is split so that one packet is one frame.
//!
//! **Timestamps** (behaviour of the reference demuxer, `matroskadec.c`, read for this card; no code taken): the unit is the
//! `TimestampScale` (the probe's time base, 1/1000 by default). A frame's time is `cluster timestamp + signed 16-bit block
//! offset − CodecDelay` (in ticks, rounded to the nearest); a block that would start before zero without a codec delay
//! has no time. Matroska stores presentation times only, so `dts` is the `pts` (a muxer that needs decode times derives them).
//! The duration is the `BlockDuration` when the block has one, else `DefaultDuration × frames in the block / TimestampScale`
//! (integer division), else 0; the frames of a laced block share it. A frame is a key frame when its `SimpleBlock` says so, or
//! its `BlockGroup` has no `ReferenceBlock`; a subtitle that starts before the previous one ended is not a key frame.
//!
//! **Limits and hostile input.** Every size is checked against the parent; the explicit loops advance on every element; the
//! packets held in memory are bounded by [`MAX_PROBE_MEMORY_PER_FILE`]; only the block header (at most
//! [`MAX_LACE_HEADER`] bytes) is read here, the frame bytes stay in the file as [`ByteRange`]s; a lace table that does not fit
//! its block, a track number of 0 or an offset past the file is [`Malformed`].

use super::session::{ByteRange, Packet, PacketSource};
use crate::limits::{MAX_INDEX_ENTRIES, MAX_PROBE_MEMORY_PER_FILE};
use crate::malformed::{Error, Malformed, Result};
use crate::matroska::ebml::{ElementHeader, decode_vint, read_header, read_header_clamped};
use crate::matroska::elements::lookup;
use crate::matroska::packet_payloads::MatroskaPayloads;
use crate::matroska::probe::{MatroskaProbe, MatroskaTrack, probe_detailed};
use crate::probe::{Rational, StreamKind};
use crate::source::ByteSource;

const SEGMENT: u32 = 0x1853_8067;
const CLUSTER: u32 = 0x1F43_B675;
const CLUSTER_TIMESTAMP: u32 = 0xE7;
const SIMPLE_BLOCK: u32 = 0xA3;
const BLOCK_GROUP: u32 = 0xA0;
const BLOCK: u32 = 0xA1;
const BLOCK_DURATION: u32 = 0x9B;
const REFERENCE_BLOCK: u32 = 0xFB;
const DISCARD_PADDING: u32 = 0x75A2;
/// `Attachments`: a top-level element the element table does not list; it ends an unknown-size cluster.
const ATTACHMENTS: u32 = 0x1941_A469;

/// The most of a block read to find its lace sizes: 256 frames of Xiph sizes in 3 bytes each is far below this.
pub const MAX_LACE_HEADER: u64 = 4096;

/// What the source needs to know about a track.
#[derive(Debug, Clone)]
struct TrackRef {
    stream: usize,
    delay_ticks: i64,
    default_duration_ns: u64,
    subtitle: bool,
    end: i64,
}

/// When [`MatroskaPacketSource::first_packets`] stops reading.
#[derive(Debug, Clone, Copy)]
struct Stop {
    video_packets: usize,
    byte_cap: u64,
}

/// The state while scanning: the file, the scale and the tracks being read, and the packets so far.
struct Scan<'a> {
    /// Where each cluster starts (its header), in file order.
    cluster_starts: Vec<u64>,
    source: &'a mut dyn ByteSource,
    scale: u64,
    tracks: Vec<(u64, TrackRef)>,
    packets: Vec<Packet>,
    reject_padding: bool,
    padded_packet: Option<u64>,
}

/// The packets of a Matroska or WebM file, sorted by time.
#[derive(Debug)]
pub struct MatroskaPacketSource {
    cluster_starts: Vec<u64>,
    packets: Vec<Packet>,
    next: usize,
    time_base: Rational,
}

impl MatroskaPacketSource {
    /// Reads every block of the tracks in `streams` (indexes of the probe result's streams; an empty slice takes all).
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] for a broken file or a limit; [`Error::Unsupported`] for a stream index the file does not have
    /// or a file without tracks.
    pub fn open(source: &mut dyn ByteSource, streams: &[usize]) -> Result<Self> {
        let probed = probe_detailed(source)?;
        Self::open_probed(source, &probed, streams)
    }

    /// The first blocks of the file in file order (the order FFmpeg's demuxer returns them in), every track: the
    /// clusters up to the one in which every video track has reached `video_packets` blocks, or in which the frame bytes
    /// so far reach `byte_cap`, or the whole file. The flag says whether the whole file was read (ffprobe's
    /// stream analysis reads the file this way, so its result depends on how many video packets come before its limits).
    ///
    /// # Errors
    ///
    /// [`Error::Malformed`] for a broken cluster.
    pub fn first_packets(
        source: &mut dyn ByteSource,
        probed: &MatroskaProbe,
        video_packets: usize,
        byte_cap: u64,
    ) -> Result<(Vec<Packet>, bool)> {
        let stop = Stop {
            video_packets,
            byte_cap,
        };
        let (mut packets, whole, _, _) = Self::scan(source, probed, &[], Some(stop))?;
        packets.sort_by_key(|p| p.data.offset);
        Ok((packets, whole))
    }

    fn open_probed(source: &mut dyn ByteSource, probed: &MatroskaProbe, streams: &[usize]) -> Result<Self> {
        let (packets, _, time_base, cluster_starts) = Self::scan(source, probed, streams, None)?;
        // Time order across tracks (one time base for all): stable, so equal times keep file order.
        let mut packets = packets;
        packets.sort_by_key(|p| p.dts);
        Ok(Self {
            cluster_starts,
            packets,
            next: 0,
            time_base,
        })
    }

    /// The blocks of the tracks in `streams` (all for an empty slice) in file order, whether the whole segment was read,
    /// and the time base; with `stop`, reading ends after the cluster that meets it.
    fn scan(
        source: &mut dyn ByteSource,
        probed: &MatroskaProbe,
        streams: &[usize],
        stop: Option<Stop>,
    ) -> Result<(Vec<Packet>, bool, Rational, Vec<u64>)> {
        if streams.iter().any(|&s| s >= probed.tracks.len()) {
            return Err(Error::Unsupported("a mapped stream index the file does not have"));
        }
        let time_base = probed
            .probe
            .streams
            .first()
            .map(|s| s.time_base)
            .ok_or(Error::Unsupported("no tracks"))?;
        let scale = probed.timestamp_scale.max(1);
        let mut tracks: Vec<(u64, TrackRef)> = Vec::new();
        for (stream, track) in probed.tracks.iter().enumerate() {
            if streams.is_empty() || streams.contains(&stream) {
                tracks.push((track.number, track_ref(stream, track, scale)));
            }
        }

        let total = source.len();
        let segment = find_segment(source, total)?;
        let mut scan = Scan {
            cluster_starts: Vec::new(),
            source,
            scale,
            tracks,
            packets: Vec::new(),
            reject_padding: false,
            padded_packet: None,
        };
        let video: Vec<usize> = probed
            .probe
            .streams
            .iter()
            .enumerate()
            .filter(|(_, s)| s.kind == StreamKind::Video)
            .map(|(index, _)| index)
            .collect();
        let mut video_counts = vec![0usize; video.len()];
        let (mut counted, mut bytes) = (0usize, 0u64);
        let mut at = segment.data_offset();
        let end = segment.end();
        let mut whole = true;
        while at < end {
            let header = match read_header_clamped(scan.source, at, end) {
                Ok(h) => h,
                // Trailing bytes too short for a header (a cut-off download): the frames so far are the file.
                Err(Error::Malformed(_)) if end - at < 2 => break,
                Err(e) => return Err(e),
            };
            if header.id == CLUSTER {
                at = scan.read_cluster(&header, end)?;
                if let Some(stop) = stop {
                    // Only the packets this cluster added are counted.
                    for packet in scan.packets.get(counted..).unwrap_or_default() {
                        bytes = bytes.saturating_add(u64::from(packet.data.size));
                        if let Some(slot) = video.iter().position(|&v| v == packet.stream)
                            && let Some(count) = video_counts.get_mut(slot)
                        {
                            *count += 1;
                        }
                    }
                    counted = scan.packets.len();
                    if bytes >= stop.byte_cap || video_counts.iter().all(|&c| c >= stop.video_packets) {
                        whole = at >= end;
                        break;
                    }
                }
            } else {
                at = header.end();
            }
        }
        Ok((scan.packets, whole, time_base, scan.cluster_starts))
    }

    /// Where each cluster starts, in file order (what a seek restarts from).
    pub fn cluster_starts(&self) -> &[u64] {
        &self.cluster_starts
    }

    /// The time base of the packets' timestamps (all tracks share it).
    pub fn time_base(&self) -> Rational {
        self.time_base
    }

    /// The number of packets.
    pub fn len(&self) -> usize {
        self.packets.len()
    }

    /// True when there are none.
    pub fn is_empty(&self) -> bool {
        self.packets.is_empty()
    }
}

impl PacketSource for MatroskaPacketSource {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let packet = self.packets.get(self.next).copied();
        self.next += usize::from(packet.is_some());
        Ok(packet)
    }
}

/// Contains the frame bytes of the selected tracks with frame header stripping undone.
pub struct MatroskaFrameSource<'a> {
    source: &'a mut dyn ByteSource,
    packets: MatroskaPacketSource,
    payloads: MatroskaPayloads,
}

impl<'a> MatroskaFrameSource<'a> {
    /// Opens the selected tracks (all tracks for an empty slice) with decoded frame payloads.
    ///
    /// # Errors
    ///
    /// Reports malformed metadata and encodings other than a single frame-scope header strip.
    pub fn open(source: &'a mut dyn ByteSource, streams: &[usize]) -> Result<Self> {
        let probed = probe_detailed(source)?;
        let payloads = MatroskaPayloads::read(source, &probed, streams)?;
        let packets = MatroskaPacketSource::open_probed(source, &probed, streams)?;
        Ok(Self {
            source,
            packets,
            payloads,
        })
    }

    /// The time base of every track in the packet source.
    pub fn time_base(&self) -> Rational {
        self.packets.time_base()
    }

    /// Returns the next packet's timing and stored range, with its restored frame bytes alongside it.
    ///
    /// # Errors
    ///
    /// Reports a malformed frame or an input read error.
    pub fn next_frame(&mut self) -> Result<Option<(Packet, Vec<u8>)>> {
        let Some(packet) = self.packets.next_packet()? else {
            return Ok(None);
        };
        let data = self.payloads.read_frame(self.source, &packet)?;
        Ok(Some((packet, data)))
    }
}

/// The blocks of some tracks in file order, read one cluster at a time as they are asked for: the same packets,
/// in the same order, as [`MatroskaPacketSource::open`] gives for the same tracks once sorted by offset, without reading
/// the whole file first. A broken cluster is reported when the reader reaches it, not before the first packet.
pub struct MatroskaPacketStream {
    source: Box<dyn ByteSource>,
    scale: u64,
    tracks: Vec<(u64, TrackRef)>,
    cluster_starts: Vec<u64>,
    /// The packets of the clusters read so far that were not handed out yet.
    ready: std::collections::VecDeque<Packet>,
    /// The last packet read, kept for the time of a block without one (it takes the previous packet's `dts`).
    last: Option<Packet>,
    reject_padding: bool,
    padded_packet: Option<u64>,
    at: u64,
    end: u64,
}

impl MatroskaPacketStream {
    /// Opens the stream of the tracks in `streams` (indexes of the probe result's streams; an empty slice takes all).
    ///
    /// # Errors
    ///
    /// As [`MatroskaPacketSource::open`] for the file's start; later errors come from [`Self::next_packet`].
    pub fn open(mut source: Box<dyn ByteSource>, probed: &MatroskaProbe, streams: &[usize]) -> Result<Self> {
        if streams.iter().any(|&s| s >= probed.tracks.len()) {
            return Err(Error::Unsupported("a mapped stream index the file does not have"));
        }
        if probed.probe.streams.is_empty() {
            return Err(Error::Unsupported("no tracks"));
        }
        let scale = probed.timestamp_scale.max(1);
        let tracks = probed
            .tracks
            .iter()
            .enumerate()
            .filter(|(stream, _)| streams.is_empty() || streams.contains(stream))
            .map(|(stream, track)| (track.number, track_ref(stream, track, scale)))
            .collect();
        let total = source.len();
        let segment = find_segment(source.as_mut(), total)?;
        Ok(Self {
            source,
            scale,
            tracks,
            cluster_starts: Vec::new(),
            ready: std::collections::VecDeque::new(),
            last: None,
            reject_padding: false,
            padded_packet: None,
            at: segment.data_offset(),
            end: segment.end(),
        })
    }

    /// [`Self::open`] from the cluster at file offset `cluster` instead of the segment's first one (a seek
    /// restarts there, as FFmpeg's demuxer does after `matroska_read_seek`). The blocks read are those
    /// [`MatroskaPacketSource::open`] gives from that cluster on, except that a block without a time before the first one
    /// with a time cannot take the time of a block before `cluster` (the caller checks). The flag says whether `cluster`
    /// is the segment's first cluster. `Err` with the input handed back when `cluster` is not the start of a `Cluster`
    /// element inside the segment.
    ///
    /// # Errors
    ///
    /// As [`Self::open`].
    pub fn open_at(
        source: Box<dyn ByteSource>,
        probed: &MatroskaProbe,
        streams: &[usize],
        cluster: u64,
    ) -> Result<std::result::Result<(Self, bool), Box<dyn ByteSource>>> {
        let mut stream = Self::open(source, probed, streams)?;
        let first = stream.first_cluster()?;
        if cluster < stream.at || cluster >= stream.end {
            return Ok(Err(stream.source));
        }
        match read_header_clamped(stream.source.as_mut(), cluster, stream.end) {
            Ok(header) if header.id == CLUSTER => {
                stream.at = cluster;
                Ok(Ok((stream, first == Some(cluster))))
            }
            Ok(_) | Err(Error::Malformed(_)) => Ok(Err(stream.source)),
            Err(e) => Err(e),
        }
    }

    /// The offset of the first `Cluster` element from the reading position (the segment's start after [`Self::open`]),
    /// if there is one; at most [`MAX_INDEX_ENTRIES`] top-level elements are walked.
    fn first_cluster(&mut self) -> Result<Option<u64>> {
        let mut at = self.at;
        let mut walked = 0u64;
        while at < self.end && walked < MAX_INDEX_ENTRIES {
            walked += 1;
            let header = match read_header_clamped(self.source.as_mut(), at, self.end) {
                Ok(h) => h,
                Err(Error::Malformed(_)) => return Ok(None),
                Err(e) => return Err(e),
            };
            if header.id == CLUSTER {
                return Ok(Some(at));
            }
            if header.unknown_size {
                return Ok(None);
            }
            at = header.end();
        }
        Ok(None)
    }

    /// Refuses selected packets carrying Matroska discard padding when they are read.
    pub fn reject_discard_padding(&mut self) {
        self.reject_padding = true;
    }

    /// Where each cluster read so far starts, in file order.
    pub fn cluster_starts(&self) -> &[u64] {
        &self.cluster_starts
    }

    /// The input back, for a reader that gives up on this stream.
    pub fn into_source(self) -> Box<dyn ByteSource> {
        self.source
    }

    /// The input, for reading the bytes of packets already handed out.
    pub fn source_mut(&mut self) -> &mut dyn ByteSource {
        self.source.as_mut()
    }

    /// Reads segment-level elements up to and including the next cluster; false once the segment has ended.
    fn read_next_cluster(&mut self) -> Result<bool> {
        while self.at < self.end {
            let header = match read_header_clamped(self.source.as_mut(), self.at, self.end) {
                Ok(h) => h,
                Err(Error::Malformed(_)) if self.end - self.at < 2 => break,
                Err(e) => return Err(e),
            };
            if header.id != CLUSTER {
                self.at = header.end();
                continue;
            }
            // The scan keeps the previous packet as its last one, so a block without a time takes its `dts` as before.
            let mut scan = Scan {
                cluster_starts: std::mem::take(&mut self.cluster_starts),
                source: self.source.as_mut(),
                scale: self.scale,
                tracks: std::mem::take(&mut self.tracks),
                packets: self.last.into_iter().collect(),
                reject_padding: self.reject_padding,
                padded_packet: None,
            };
            let read = scan.read_cluster(&header, self.end);
            self.cluster_starts = scan.cluster_starts;
            self.tracks = scan.tracks;
            self.at = read?;
            self.padded_packet = scan.padded_packet;
            let kept = usize::from(self.last.is_some());
            self.last = scan.packets.last().copied();
            self.ready.extend(scan.packets.into_iter().skip(kept));
            return Ok(true);
        }
        self.at = self.end;
        Ok(false)
    }
}

impl PacketSource for MatroskaPacketStream {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        while self.ready.is_empty() {
            if !self.read_next_cluster()? {
                return Ok(None);
            }
        }
        let packet = self.ready.pop_front();
        if packet.is_some_and(|p| Some(p.data.offset) == self.padded_packet) {
            return Err(Error::Unsupported("MP3 Matroska discard padding"));
        }
        Ok(packet)
    }
}

fn track_ref(stream: usize, track: &MatroskaTrack, scale: u64) -> TrackRef {
    // The codec delay in ticks, rounded to the nearest.
    let delay = (u128::from(track.codec_delay_ns) * 2 + u128::from(scale)) / (u128::from(scale) * 2);
    TrackRef {
        stream,
        delay_ticks: i64::try_from(delay).unwrap_or(i64::MAX),
        default_duration_ns: track.default_duration_ns.unwrap_or(0),
        subtitle: track.kind == crate::probe::StreamKind::Subtitle,
        end: i64::MIN,
    }
}

/// The `Segment` element of the file.
pub(crate) fn find_segment(source: &mut dyn ByteSource, total: u64) -> Result<ElementHeader> {
    let mut at = 0;
    while at < total {
        let header = read_header_clamped(source, at, total)?;
        if header.id == SEGMENT {
            return Ok(header);
        }
        at = header.end();
    }
    Err(Malformed::new(total, "no Segment element").into())
}

impl Scan<'_> {
    /// Reads one cluster; returns where the next segment-level element starts.
    fn read_cluster(&mut self, cluster: &ElementHeader, segment_end: u64) -> Result<u64> {
        // One entry per cluster, also for empty ones (a file of 5-byte empty clusters grew this list
        // without bound); a real file has far fewer (a 3-hour film with a cluster per frame at 60 fps: 648,000).
        if u64::try_from(self.cluster_starts.len()).unwrap_or(u64::MAX) >= MAX_INDEX_ENTRIES {
            return Err(Malformed::new(cluster.offset, "more clusters than the limit").into());
        }
        self.cluster_starts.push(cluster.offset);
        let mut at = cluster.data_offset();
        let end = cluster.end().min(segment_end);
        // A sized cluster that ends before the segment does is complete: a child running past its end means the
        // cluster's size field is too small, and cutting the child would end the run early without an error.
        // Only a cluster cut by the end of the file keeps clamping its last child.
        let strict = !cluster.unknown_size && end < segment_end;
        let mut stopped_at = None;
        let mut time: Option<i64> = None;
        while at < end {
            let read = if strict { read_header } else { read_header_clamped };
            let header = match read(self.source, at, end) {
                Ok(h) => h,
                Err(Error::Malformed(_)) if end - at < 2 => break,
                Err(e) => return Err(e),
            };
            // A cluster of unknown size ends where a segment-level element starts.
            if cluster.unknown_size
                && (header.id == CLUSTER
                    || header.id == ATTACHMENTS
                    || lookup(header.id).is_some_and(|e| e.parent == Some(SEGMENT)))
            {
                stopped_at = Some(header.offset);
                break;
            }
            match header.id {
                CLUSTER_TIMESTAMP => {
                    let mut bytes = [0u8; 8];
                    let len = usize::try_from(header.data_size)
                        .ok()
                        .filter(|&l| l <= 8)
                        .ok_or(Malformed::new(header.offset, "cluster timestamp longer than 8 bytes"))?;
                    self.source
                        .read_exact_at(header.data_offset(), bytes.get_mut(8 - len..).unwrap_or_default())?;
                    time = Some(
                        i64::try_from(u64::from_be_bytes(bytes))
                            .map_err(|_| Malformed::new(header.offset, "cluster timestamp above 63 bits"))?,
                    );
                }
                SIMPLE_BLOCK => self.read_block(&header, time, None, None)?,
                BLOCK_GROUP => self.read_block_group(&header, time)?,
                _ => {}
            }
            at = header.end();
        }
        Ok(stopped_at.unwrap_or(end))
    }

    fn read_block_group(&mut self, group: &ElementHeader, cluster_time: Option<i64>) -> Result<()> {
        let (mut block, mut duration, mut referenced) = (None, None, false);
        let mut padded = false;
        let mut at = group.data_offset();
        while at < group.end() {
            let header = read_header_clamped(self.source, at, group.end())?;
            match header.id {
                BLOCK => block = Some(header),
                BLOCK_DURATION => {
                    let mut bytes = [0u8; 8];
                    let len = usize::try_from(header.data_size)
                        .ok()
                        .filter(|&l| l <= 8)
                        .ok_or(Malformed::new(header.offset, "block duration longer than 8 bytes"))?;
                    self.source
                        .read_exact_at(header.data_offset(), bytes.get_mut(8 - len..).unwrap_or_default())?;
                    duration = Some(i64::try_from(u64::from_be_bytes(bytes)).unwrap_or(i64::MAX));
                }
                REFERENCE_BLOCK => referenced = true,
                DISCARD_PADDING if self.reject_padding => padded = true,
                _ => {}
            }
            at = header.end();
        }
        if let Some(block) = block {
            let first = self.packets.len();
            self.read_block(&block, cluster_time, duration, Some(!referenced))?;
            if padded
                && let Some(packet) = self.packets.get(first)
                && self.padded_packet.replace(packet.data.offset).is_some()
            {
                return Err(Error::Unsupported("multiple MP3 Matroska blocks with discard padding"));
            }
        }
        Ok(())
    }

    /// Splits one block into packets. `key_rule` is `None` for a `SimpleBlock` (the flag says) and the verdict of its
    /// `BlockGroup` otherwise.
    fn read_block(
        &mut self,
        block: &ElementHeader,
        cluster_time: Option<i64>,
        block_duration: Option<i64>,
        key_rule: Option<bool>,
    ) -> Result<()> {
        let size = block.data_size;
        let head_len = size.min(MAX_LACE_HEADER) as usize;
        let mut head = vec![0u8; head_len];
        self.source.read_exact_at(block.data_offset(), &mut head)?;
        let bad = Malformed::new(block.offset, "block too short");
        let number = decode_vint(&head, block.data_offset(), 8)?;
        if number.value == 0 {
            return Err(Malformed::new(block.offset, "block with track number 0").into());
        }
        let after_number = usize::from(number.length);
        let (offset_bytes, flags) = (
            head.get(after_number..after_number + 2).ok_or(bad)?,
            *head.get(after_number + 2).ok_or(bad)?,
        );
        let relative = i64::from(i16::from_be_bytes(<[u8; 2]>::try_from(offset_bytes).map_err(|_| bad)?));
        let Some((_, track)) = self.tracks.iter_mut().find(|(n, _)| *n == number.value) else {
            return Ok(());
        };
        let mut position = after_number + 3;
        let key = key_rule.unwrap_or(flags & 0x80 != 0);

        // Frame sizes.
        let lacing = (flags & 0x06) >> 1;
        let data_total = size.checked_sub(position as u64).ok_or(bad)?;
        let mut sizes: Vec<u64> = Vec::new();
        if lacing == 0 {
            sizes.push(data_total);
        } else {
            let count = usize::from(*head.get(position).ok_or(bad)?) + 1;
            position += 1;
            match lacing {
                1 => {
                    let mut total = 0u64;
                    for _ in 0..count - 1 {
                        let mut frame = 0u64;
                        loop {
                            let byte = *head.get(position).ok_or(Malformed::new(
                                block.offset,
                                "Xiph lace table does not fit the block header",
                            ))?;
                            position += 1;
                            frame += u64::from(byte);
                            if byte != 0xFF {
                                break;
                            }
                        }
                        total += frame;
                        sizes.push(frame);
                    }
                    let rest = (size - position as u64)
                        .checked_sub(total)
                        .ok_or(Malformed::new(block.offset, "Xiph lace sizes exceed the block"))?;
                    sizes.push(rest);
                }
                2 => {
                    let body = size - position as u64;
                    if body % count as u64 != 0 {
                        return Err(Malformed::new(block.offset, "fixed-size lacing does not divide the block").into());
                    }
                    sizes.extend(std::iter::repeat_n(body / count as u64, count));
                }
                _ => {
                    let first = decode_vint(head.get(position..).ok_or(bad)?, block.data_offset(), 8)?;
                    position += usize::from(first.length);
                    let mut current = i64::try_from(first.value)
                        .map_err(|_| Malformed::new(block.offset, "EBML lace size above 63 bits"))?;
                    let mut total = current as u64;
                    sizes.push(current as u64);
                    for _ in 1..count.saturating_sub(1) {
                        let v = decode_vint(head.get(position..).ok_or(bad)?, block.data_offset(), 8)?;
                        position += usize::from(v.length);
                        // Signed: the value minus half the range of its length.
                        let bias = (1i64 << (7 * u32::from(v.length) - 1)) - 1;
                        let delta = i64::try_from(v.value)
                            .map_err(|_| Malformed::new(block.offset, "EBML lace delta above 63 bits"))?
                            - bias;
                        current = current
                            .checked_add(delta)
                            .filter(|&c| c >= 0)
                            .ok_or(Malformed::new(block.offset, "EBML lace size is negative"))?;
                        total = total
                            .checked_add(current as u64)
                            .ok_or(Malformed::new(block.offset, "EBML lace sizes overflow"))?;
                        sizes.push(current as u64);
                    }
                    let rest = (size - position as u64)
                        .checked_sub(total)
                        .ok_or(Malformed::new(block.offset, "EBML lace sizes exceed the block"))?;
                    if count > 1 {
                        sizes.push(rest);
                    }
                }
            }
        }
        let laces = sizes.len() as i64;

        // Time of the first frame.
        let mut timecode = cluster_time
            .filter(|&c| relative >= 0 || c >= -relative)
            .and_then(|c| c.checked_add(relative)?.checked_sub(track.delay_ticks));
        let duration = block_duration.unwrap_or_else(|| {
            let ns = u128::from(track.default_duration_ns) * laces as u128 / u128::from(self.scale);
            i64::try_from(ns).unwrap_or(i64::MAX)
        });
        let mut key = key;
        if let Some(t) = timecode {
            if track.subtitle && t < track.end {
                key = false;
            }
            track.end = track.end.max(t.saturating_add(duration));
        }

        let mut frame_start = block.data_offset() + position as u64;
        for (index, frame) in sizes.iter().enumerate() {
            if (self.packets.len() as u64 + 1) * std::mem::size_of::<Packet>() as u64 > MAX_PROBE_MEMORY_PER_FILE {
                return Err(Malformed::new(block.offset, "packets above the memory limit").into());
            }
            let size = u32::try_from(*frame).map_err(|_| Malformed::new(block.offset, "frame larger than 4 GiB"))?;
            crate::source::check_range(self.source.len(), frame_start, *frame)?;
            // In i128: a `BlockDuration` from the file may be near 2^63; each share is at most `duration`.
            let share = |n: usize| i128::from(duration) * i128::try_from(n).unwrap_or(0) / i128::from(laces);
            let lace_duration = i64::try_from(share(index + 1) - share(index)).unwrap_or(i64::MAX);
            self.packets.push(Packet {
                stream: track.stream,
                dts: timecode.unwrap_or_else(|| self.packets.last().map_or(0, |p| p.dts)),
                pts: timecode,
                duration: u32::try_from(lace_duration.max(0)).unwrap_or(u32::MAX),
                keyframe: key,
                data: ByteRange {
                    offset: frame_start,
                    size,
                },
            });
            frame_start += *frame;
            timecode = if lace_duration != 0 {
                timecode.and_then(|t| t.checked_add(lace_duration))
            } else {
                None
            };
        }
        Ok(())
    }
}
