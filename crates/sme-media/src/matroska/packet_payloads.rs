// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Packet reads with reversible virtual offsets for Matroska header-stripped frames.

use std::rc::Rc;

use super::content_encoding;
use super::header_strip::{self, HeaderStripTrack};
use super::probe::MatroskaProbe;
use crate::malformed::{Error, Malformed, Result};
use crate::remux::session::{Packet, PacketSource};
use crate::source::{ByteSource, read_loadable};

/// 256 TiB of physical offsets per track. The tag uses seven bits for the track index and
/// sits below the audio and video transcode overlays. It never advances with the number of frames.
const OFFSET_BITS: u32 = 48;
const FILE_LIMIT: u64 = 1 << OFFSET_BITS;
const TAG_BASE: u64 = 1 << 55;
const TAG_END: u64 = 1 << 56;

/// Header prefixes from the mapped tracks, shared by the packet and byte sources of the run.
#[derive(Clone, Default)]
pub struct MatroskaPayloads {
    prefixes: Rc<[Option<HeaderStripTrack>]>,
}

impl MatroskaPayloads {
    pub(crate) fn read(source: &mut dyn ByteSource, probed: &MatroskaProbe, streams: &[usize]) -> Result<Self> {
        let mut prefixes = Vec::with_capacity(probed.tracks.len());
        for (stream, track) in probed.tracks.iter().enumerate() {
            let prefix = if track.content_encoded && (streams.is_empty() || streams.contains(&stream)) {
                let header = track
                    .content_encodings
                    .ok_or(Error::Unsupported("repeated Matroska ContentEncodings elements"))?;
                let prefix = content_encoding::read_prefix(source, &header)?;
                (!prefix.prefix().is_empty()).then_some(prefix)
            } else {
                None
            };
            prefixes.push(prefix);
        }
        Ok(if prefixes.iter().any(Option::is_some) {
            Self {
                prefixes: prefixes.into(),
            }
        } else {
            Self::default()
        })
    }

    fn prefix(&self, stream: usize) -> Option<&HeaderStripTrack> {
        self.prefixes.get(stream).and_then(Option::as_ref)
    }

    pub(crate) fn read_frame(&self, source: &mut dyn ByteSource, packet: &Packet) -> Result<Vec<u8>> {
        let (offset, size) = (packet.data.offset, packet.data.size);
        match self.prefix(packet.stream) {
            Some(prefix) => header_strip::read_frame(prefix, source, offset, size),
            None => read_loadable(source, offset, u64::from(size)),
        }
    }

    pub(crate) fn restored_size(&self, packet: &Packet) -> Result<u32> {
        match self.prefix(packet.stream) {
            Some(prefix) => prefix.restored_size(packet.data.size, packet.data.offset),
            None => Ok(packet.data.size),
        }
    }

    /// Converts the packet ranges of stripped tracks to read through the matching byte source.
    pub fn wrap_packets(&self, inner: Box<dyn PacketSource>) -> Box<dyn PacketSource> {
        if self.prefixes.is_empty() {
            inner
        } else {
            Box::new(TaggedPackets {
                inner,
                payloads: self.clone(),
            })
        }
    }

    /// Presents restored frames at the tagged packet offsets and ordinary input at physical offsets.
    ///
    /// # Errors
    ///
    /// A file with header stripping is larger than the virtual-offset layout supports.
    pub fn wrap_bytes(&self, inner: Box<dyn ByteSource>) -> Result<Box<dyn ByteSource>> {
        if self.prefixes.is_empty() {
            return Ok(inner);
        }
        if inner.len() >= FILE_LIMIT {
            return Err(Error::Unsupported(
                "a header-stripped Matroska file above the size limit",
            ));
        }
        Ok(Box::new(TaggedBytes {
            inner,
            payloads: self.clone(),
        }))
    }
}

struct TaggedPackets {
    inner: Box<dyn PacketSource>,
    payloads: MatroskaPayloads,
}

impl PacketSource for TaggedPackets {
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let Some(mut packet) = self.inner.next_packet()? else {
            return Ok(None);
        };
        if self.payloads.prefix(packet.stream).is_some() {
            let stream = u64::try_from(packet.stream).map_err(|_| Error::Unsupported("a Matroska track index"))?;
            if packet.data.offset >= FILE_LIMIT || stream >= (TAG_END - TAG_BASE) / FILE_LIMIT {
                return Err(Error::Unsupported(
                    "a header-stripped Matroska packet above the offset limit",
                ));
            }
            packet.data.size = self.payloads.restored_size(&packet)?;
            packet.data.offset |= TAG_BASE | (stream << OFFSET_BITS);
        }
        Ok(Some(packet))
    }
}

struct TaggedBytes {
    inner: Box<dyn ByteSource>,
    payloads: MatroskaPayloads,
}

impl ByteSource for TaggedBytes {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        if !(TAG_BASE..TAG_END).contains(&offset) {
            return self.inner.read_exact_at(offset, buf);
        }
        let stream = usize::try_from((offset - TAG_BASE) >> OFFSET_BITS)
            .map_err(|_| Error::Unsupported("a Matroska track index"))?;
        let missing = || Malformed::new(offset, "a Matroska packet without its header prefix");
        let prefix = self.payloads.prefix(stream).ok_or_else(missing)?.prefix();
        // These offsets refer to packet starts. The muxer and decoder both read whole frames from that start.
        let (head, body) = buf.split_at_mut_checked(prefix.len()).ok_or_else(missing)?;
        head.copy_from_slice(prefix);
        self.inner.read_exact_at(offset & (FILE_LIMIT - 1), body)
    }
}
