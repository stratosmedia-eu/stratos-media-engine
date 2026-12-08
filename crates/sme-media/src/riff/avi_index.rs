// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported bounded AVI index reads and bitrate calculation, 2026-12-08.
// Derived from: ffmpeg/libavformat/avidec.c @ 1041abdc962f

//! The legacy `idx1` and OpenDML super-index and standard-index entries used by the AVI probe.

use crate::analysis::timings::rescale;
use crate::malformed::{Error, Result};
use crate::probe::Rational;
use crate::source::{ByteSource, read_loadable};

use super::avi_header::{AviHeader, le_u16, le_u32};

const MAX_SEGMENTS: usize = 64;
const MAX_INDEX_ENTRIES: usize = 262_144;
const MAX_NON_MEDIA_CHUNKS: usize = 1024;
const ODML_HEADER: usize = 24;
const IDX1_ENTRY: usize = 16;
const ODML_ENTRY: usize = 8;
const UNSUPPORTED: Error = Error::Unsupported("an incomplete or unsupported AVI index");

#[derive(Debug, Clone, Copy)]
pub(crate) struct Entry {
    pub(crate) tag: [u8; 4],
    pub(crate) at: u64,
    pub(crate) size: u32,
}

impl Entry {
    pub(crate) fn stream(self) -> Result<usize> {
        let [a, b, _, _] = self.tag;
        if a.is_ascii_digit() && b.is_ascii_digit() {
            Ok(usize::from(a - b'0') * 10 + usize::from(b - b'0'))
        } else {
            Err(UNSUPPORTED)
        }
    }
}

#[derive(Debug, Default)]
pub(crate) struct StreamIndex {
    pub(crate) units: u64,
    pub(crate) bytes: u64,
    pub(crate) first: Option<Entry>,
    first_ticks: u64,
    last_ticks: u64,
    last_at: u64,
}

impl StreamIndex {
    pub(crate) fn add(&mut self, entry: Entry, increment: u64) {
        if entry.size != 0 {
            if self.first.is_none() {
                self.first = Some(entry);
                self.first_ticks = self.units;
            }
            self.last_ticks = self.units;
            self.last_at = entry.at;
            self.bytes += u64::from(entry.size);
        }
        self.units += increment;
    }

    /// `calculate_bitrate` uses the timestamp of the last nonempty index entry, plus half the denominator.
    pub(crate) fn bit_rate(&self, time_base: Rational, file_covered: bool) -> Option<u64> {
        let ticks = self.last_ticks.checked_sub(self.first_ticks)?;
        let den = u128::from(ticks) * u128::from(time_base.num);
        let num = u128::from(self.bytes) * 8 * u128::from(time_base.den);
        file_covered
            .then(|| {
                (num + den / 2)
                    .checked_div(den)
                    .and_then(|rate| u64::try_from(rate).ok())
            })
            .flatten()
            .filter(|&rate| rate != 0)
    }
}

pub(crate) fn covers_file(index: &[StreamIndex], size: u64) -> bool {
    let last = index.iter().map(|stream| stream.last_at).max().unwrap_or(0);
    let bytes: u64 = index.iter().map(|stream| stream.bytes).sum();
    last >= rescale(size as i64, 9, 10) as u64 && bytes * 9 / 10 <= last && bytes >= last * 9 / 10
}

/// Loads index entries and checks their positions against the actual media chunk headers.
pub(crate) fn read(source: &mut dyn ByteSource, header: &AviHeader) -> Result<Vec<Entry>> {
    let first = header.movi.ok_or(UNSUPPORTED)?;
    let file_size = source.len();
    if !(first.0 < first.1 && first.1 <= header.riff_end && header.riff_end <= file_size) {
        return Err(UNSUPPORTED);
    }
    let mut entries = Vec::new();
    let mut media = vec![first];
    let mut chunk_limit = MAX_NON_MEDIA_CHUNKS;
    let odml = header.streams.iter().any(|stream| stream.super_index.is_some());
    let mut idx1 = None;
    let mut end = header.riff_end;
    let mut at = first.1 + (first.1 & 1);
    loop {
        while at < end {
            let (tag, size, next) = chunk(source, at, end, &mut chunk_limit)?;
            match &tag {
                b"idx1" if media.len() == 1 && idx1.is_none() => idx1 = Some((at + 8, size)),
                b"JUNK" | b"PAD " => (),
                _ => return Err(UNSUPPORTED),
            }
            at = next;
        }
        if end == file_size {
            break;
        }
        if !odml || media.len() >= MAX_SEGMENTS || end & 1 != 0 {
            return Err(UNSUPPORTED);
        }
        let (tag, size, riff_end) = chunk(source, end, file_size, &mut chunk_limit)?;
        if &tag != b"RIFF" || size < 16 || size & 1 != 0 || code(source, end + 8)? != *b"AVIX" {
            return Err(UNSUPPORTED);
        }
        let (tag, size, next) = chunk(source, end + 12, riff_end, &mut chunk_limit)?;
        if &tag != b"LIST" || size < 4 || code(source, end + 20)? != *b"movi" {
            return Err(UNSUPPORTED);
        }
        media.push((end + 24, end + 20 + size));
        end = riff_end;
        at = next;
    }

    if odml {
        for (i, stream) in header.streams.iter().enumerate() {
            let (at, size) = stream.super_index.ok_or(UNSUPPORTED)?;
            read_super(source, at, size, i, &mut entries, &mut chunk_limit)?;
        }
        entries.sort_unstable_by_key(|entry| entry.at);
    } else {
        let (at, size) = idx1.ok_or(UNSUPPORTED)?;
        read_idx1(source, at, size, first.0, &mut entries)?;
    }
    let mut entries_left = entries.iter().peekable();
    for (mut at, end) in media {
        while at < end {
            let (tag, size, next) = chunk(source, at, end, &mut chunk_limit)?;
            if let Some(entry) = entries_left.next_if(|entry| entry.at == at) {
                if entry.tag != tag || u64::from(entry.size) != size {
                    return Err(UNSUPPORTED);
                }
                // The index-entry limit already counts these chunks.
                chunk_limit += 1;
            } else if &tag != b"JUNK" && &tag != b"PAD " && !(odml && tag.starts_with(b"ix")) {
                return Err(UNSUPPORTED);
            }
            at = next;
        }
    }
    if entries.is_empty() || entries_left.peek().is_some() {
        return Err(UNSUPPORTED);
    }
    Ok(entries)
}

fn read_idx1(source: &mut dyn ByteSource, at: u64, size: u64, first: u64, entries: &mut Vec<Entry>) -> Result<()> {
    let data = table(source, at, size, 0, IDX1_ENTRY, entries.len())?;
    let first_offset = u64::from(le_u32(&data, 8)?);
    for row in data.chunks_exact(IDX1_ENTRY) {
        let relative = u64::from(le_u32(row, 8)?)
            .checked_sub(first_offset)
            .ok_or(UNSUPPORTED)?;
        entries.push(Entry {
            tag: row.get(..4).ok_or(UNSUPPORTED)?.try_into().map_err(|_| UNSUPPORTED)?,
            at: first + relative,
            size: le_u32(row, 12)?,
        });
    }
    Ok(())
}

fn read_super(
    source: &mut dyn ByteSource,
    at: u64,
    size: u64,
    stream: usize,
    entries: &mut Vec<Entry>,
    chunk_limit: &mut usize,
) -> Result<()> {
    if !(ODML_HEADER as u64..=(ODML_HEADER + IDX1_ENTRY * MAX_SEGMENTS) as u64 + 4096).contains(&size) {
        return Err(UNSUPPORTED);
    }
    let data = read_loadable(source, at, size)?;
    let count = le_u32(&data, 4)? as usize;
    let tag = data
        .get(8..12)
        .ok_or(UNSUPPORTED)?
        .try_into()
        .map_err(|_| UNSUPPORTED)?;
    if le_u16(&data, 0)? != 4 || data.get(2..4) != Some([0, 0].as_slice()) || !(1..=MAX_SEGMENTS).contains(&count) {
        return Err(UNSUPPORTED);
    }
    if (Entry { tag, at, size: 0 }).stream()? != stream {
        return Err(UNSUPPORTED);
    }
    let file_size = source.len();
    let mut previous = None;
    for row in data
        .get(ODML_HEADER..ODML_HEADER + count * IDX1_ENTRY)
        .ok_or(UNSUPPORTED)?
        .chunks_exact(IDX1_ENTRY)
    {
        let at = le_u64(row, 0)?;
        let (index_tag, size, _) = chunk(source, at, file_size, chunk_limit)?;
        if index_tag != [b'i', b'x', tag[0], tag[1]] || size + 8 != u64::from(le_u32(row, 8)?) {
            return Err(UNSUPPORTED);
        }
        let leaf = table(source, at + 8, size, ODML_HEADER, ODML_ENTRY, entries.len())?;
        let count = le_u32(&leaf, 4)? as usize;
        if le_u16(&leaf, 0)? != 2
            || leaf.get(2..4) != Some([0, 1].as_slice())
            || leaf.get(8..12) != Some(tag.as_slice())
            || count != (leaf.len() - ODML_HEADER) / ODML_ENTRY
        {
            return Err(UNSUPPORTED);
        }
        let base = le_u64(&leaf, 12)?;
        for row in leaf.get(ODML_HEADER..).ok_or(UNSUPPORTED)?.chunks_exact(ODML_ENTRY) {
            let pos = base
                .checked_add(u64::from(le_u32(row, 0)?))
                .and_then(|pos| pos.checked_sub(8))
                .ok_or(UNSUPPORTED)?;
            if previous.is_some_and(|last| pos <= last) {
                return Err(UNSUPPORTED);
            }
            previous = Some(pos);
            entries.push(Entry {
                tag,
                at: pos,
                size: le_u32(row, 4)? & 0x7fff_ffff,
            });
        }
    }
    Ok(())
}

fn table(source: &mut dyn ByteSource, at: u64, size: u64, head: usize, stride: usize, used: usize) -> Result<Vec<u8>> {
    let rows = size.checked_sub(head as u64).ok_or(UNSUPPORTED)?;
    if rows % stride as u64 != 0 || rows / stride as u64 > (MAX_INDEX_ENTRIES - used) as u64 {
        return Err(UNSUPPORTED);
    }
    read_loadable(source, at, size)
}

fn chunk(source: &mut dyn ByteSource, at: u64, end: u64, budget: &mut usize) -> Result<([u8; 4], u64, u64)> {
    *budget = budget.checked_sub(1).ok_or(UNSUPPORTED)?;
    let body = at.checked_add(8).filter(|&body| body <= end).ok_or(UNSUPPORTED)?;
    let mut header = [0; 8];
    source.read_exact_at(at, &mut header)?;
    let [a, b, c, d, s0, s1, s2, s3] = header;
    let tag = [a, b, c, d];
    let size = u64::from(u32::from_le_bytes([s0, s1, s2, s3]));
    let next = body
        .checked_add(size + (size & 1))
        .filter(|&next| next <= end)
        .ok_or(UNSUPPORTED)?;
    Ok((tag, size, next))
}

fn code(source: &mut dyn ByteSource, at: u64) -> Result<[u8; 4]> {
    let mut tag = [0; 4];
    source.read_exact_at(at, &mut tag)?;
    Ok(tag)
}

fn le_u64(data: &[u8], at: usize) -> Result<u64> {
    let field = data
        .get(at..at + 8)
        .ok_or(UNSUPPORTED)?
        .try_into()
        .map_err(|_| UNSUPPORTED)?;
    Ok(u64::from_le_bytes(field))
}
