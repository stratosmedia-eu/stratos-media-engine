// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The sample table of one `trak` (ISO/IEC 14496-12 section 8.6 and 8.7): `stts`, optional `ctts`, `stsz`, `stsc`,
//! `stco`/`co64` and optional `stss` turned into one entry per sample with its file position, size, decode time, duration,
//! composition offset and sync flag. Every count is checked against its box and [`MAX_INDEX_ENTRIES`]; every offset is
//! computed with checked arithmetic and must lie inside the file; the tables must agree on the number of samples.

use super::boxes::BoxNode;
use crate::limits::MAX_INDEX_ENTRIES;
use crate::malformed::{Malformed, Result};
use crate::probe::Payload;
use crate::source::{ByteSource, check_range, read_loadable};

/// One sample of a track.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct SampleRef {
    /// Byte offset of the sample data in the file.
    pub offset: u64,
    /// Size in bytes.
    pub size: u32,
    /// Decode time in media ticks, from the start of the media (before any edit list).
    pub dts: u64,
    /// Duration in media ticks.
    pub duration: u32,
    /// Composition time offset (presentation minus decode time) in media ticks.
    pub composition_offset: i32,
    /// The sample is a sync sample (a random access point).
    pub sync: bool,
}

/// The box at `index` of the walked tree; a miss (which the callers' own searches cannot produce) is a malformed result.
fn node(nodes: &[BoxNode], index: usize) -> Result<&BoxNode> {
    nodes
        .get(index)
        .ok_or_else(|| Malformed::new(0, "box index outside the tree").into())
}

/// The file offset of the box at `index`, 0 for a miss (used only to position an error).
fn offset_of(nodes: &[BoxNode], index: usize) -> u64 {
    nodes.get(index).map_or(0, |n| n.header.offset)
}

fn child(nodes: &[BoxNode], parent: usize, fourcc: &[u8; 4]) -> Option<usize> {
    nodes
        .iter()
        .position(|n| n.parent == Some(parent) && &n.header.fourcc == fourcc)
}

fn load(source: &mut dyn ByteSource, node: &BoxNode) -> Result<(Vec<u8>, u64)> {
    let data = read_loadable(source, node.header.payload_offset(), node.header.payload_size())?;
    Ok((data, node.header.offset))
}

/// Reads `count` then `count` entries of `entry_size` bytes; the cursor is left at the first entry.
fn table<'a>(
    data: &'a [u8],
    offset: u64,
    header: usize,
    entry_size: usize,
    what: &'static str,
) -> Result<(u32, &'a [u8])> {
    let bad = Malformed::new(offset, what);
    let count = data
        .get(header..header + 4)
        .and_then(|c| <[u8; 4]>::try_from(c).ok())
        .map(u32::from_be_bytes)
        .ok_or(bad)?;
    if u64::from(count) > MAX_INDEX_ENTRIES {
        return Err(Malformed::new(offset, "sample table above the entry limit").into());
    }
    let bytes = (count as usize).checked_mul(entry_size).ok_or(bad)?;
    let entries = data.get(header + 4..header + 4 + bytes).ok_or(bad)?;
    Ok((count, entries))
}

fn be32(entry: &[u8], at: usize) -> u32 {
    entry
        .get(at..at + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map_or(0, u32::from_be_bytes)
}

/// Reads the sample table of the `trak` box at index `trak` of the walked tree.
///
/// Fails with [`Malformed`] when a table box is missing or short, when the tables disagree on the sample count, or when a
/// sample lies outside the file.
pub fn read_samples(source: &mut dyn ByteSource, nodes: &[BoxNode], trak: usize) -> Result<Vec<SampleRef>> {
    let stbl = child(nodes, trak, b"mdia")
        .and_then(|mdia| child(nodes, mdia, b"minf"))
        .and_then(|minf| child(nodes, minf, b"stbl"))
        .ok_or(Malformed::new(offset_of(nodes, trak), "trak without a sample table"))?;
    let need = |name: &'static [u8; 4], what: &'static str| {
        child(nodes, stbl, name).ok_or(Malformed::new(offset_of(nodes, stbl), what))
    };

    // Sizes.
    let (stsz, stsz_at) = load(source, node(nodes, need(b"stsz", "missing stsz box")?)?)?;
    let bad_stsz = Malformed::new(stsz_at, "truncated stsz");
    let mut header = Payload::new(&stsz);
    header.skip(4).ok_or(bad_stsz)?; // version and flags
    let fixed_size = header.u32().ok_or(bad_stsz)?;
    let count = header.u32().ok_or(bad_stsz)?;
    if u64::from(count) > MAX_INDEX_ENTRIES {
        return Err(Malformed::new(stsz_at, "sample table above the entry limit").into());
    }
    let sizes: Option<&[u8]> = if fixed_size == 0 {
        let bytes = (count as usize).checked_mul(4).ok_or(bad_stsz)?;
        Some(stsz.get(12..12 + bytes).ok_or(bad_stsz)?)
    } else {
        None
    };
    let size_of = |i: usize| sizes.map_or(fixed_size, |s| be32(s, i * 4));

    // Time to sample: durations.
    let (stts, stts_at) = load(source, node(nodes, need(b"stts", "missing stts box")?)?)?;
    let (runs, entries) = table(&stts, stts_at, 4, 8, "truncated stts")?;
    let mut durations: Vec<u32> = Vec::with_capacity(count as usize);
    for run in 0..runs as usize {
        let (n, delta) = (be32(entries, run * 8), be32(entries, run * 8 + 4));
        if (durations.len() as u64).saturating_add(u64::from(n)) > u64::from(count) {
            return Err(Malformed::new(stts_at, "stts describes more samples than stsz").into());
        }
        durations.extend(std::iter::repeat_n(delta, n as usize));
    }
    if durations.len() != count as usize {
        return Err(Malformed::new(stts_at, "stts describes fewer samples than stsz").into());
    }

    // Composition offsets (optional).
    let mut offsets: Vec<i32> = vec![0; count as usize];
    if let Some(ctts) = child(nodes, stbl, b"ctts") {
        let (data, at) = load(source, node(nodes, ctts)?)?;
        let (runs, entries) = table(&data, at, 4, 8, "truncated ctts")?;
        let mut next = 0usize;
        for run in 0..runs as usize {
            let n = be32(entries, run * 8) as usize;
            let offset = be32(entries, run * 8 + 4) as i32; // version 1 is signed; version 0 values below 2^31 are the same
            let end = next
                .checked_add(n)
                .filter(|&e| e <= count as usize)
                .ok_or(Malformed::new(at, "ctts describes more samples than stsz"))?;
            if let Some(slot) = offsets.get_mut(next..end) {
                slot.fill(offset);
            }
            next = end;
        }
    }

    // Sync samples (optional): sorted 1-based sample numbers; without the box every sample is a sync sample.
    let mut sync = vec![true; count as usize];
    if let Some(stss) = child(nodes, stbl, b"stss") {
        let (data, at) = load(source, node(nodes, stss)?)?;
        let (n, entries) = table(&data, at, 4, 4, "truncated stss")?;
        sync.fill(false);
        for i in 0..n as usize {
            let number = be32(entries, i * 4) as usize;
            let slot = number
                .checked_sub(1)
                .and_then(|index| sync.get_mut(index))
                .ok_or(Malformed::new(at, "stss names a sample that does not exist"))?;
            *slot = true;
        }
    }

    // Chunks: where the samples are.
    let (stsc, stsc_at) = load(source, node(nodes, need(b"stsc", "missing stsc box")?)?)?;
    let (runs, stsc_entries) = table(&stsc, stsc_at, 4, 12, "truncated stsc")?;
    let chunk_offsets = read_chunk_offsets(source, nodes, stbl)?;

    let mut samples = Vec::with_capacity(count as usize);
    let mut dts = 0u64;
    let mut run = 0usize;
    let mut previous_first = 0u32;
    for (index, &chunk_start) in chunk_offsets.iter().enumerate() {
        // Advance to the last stsc run whose first_chunk (1-based) is not after this chunk; the runs must ascend.
        let chunk_number = index as u64 + 1;
        while run + 1 < runs as usize && u64::from(be32(stsc_entries, (run + 1) * 12)) <= chunk_number {
            run += 1;
        }
        let first = be32(stsc_entries, run * 12);
        if u64::from(first) > chunk_number || first < previous_first || first == 0 {
            return Err(Malformed::new(stsc_at, "stsc runs do not start at chunk 1 and ascend").into());
        }
        previous_first = first;
        let per_chunk = be32(stsc_entries, run * 12 + 4) as usize;
        let mut offset = chunk_start;
        for _ in 0..per_chunk {
            let sample = samples.len();
            if sample == count as usize {
                break;
            }
            let size = size_of(sample);
            check_range(source.len(), offset, u64::from(size))?;
            let (Some(&duration), Some(&composition_offset), Some(&is_sync)) =
                (durations.get(sample), offsets.get(sample), sync.get(sample))
            else {
                return Err(Malformed::new(stsc_at, "sample tables shorter than stsz").into());
            };
            samples.push(SampleRef {
                offset,
                size,
                dts,
                duration,
                composition_offset,
                sync: is_sync,
            });
            offset = offset
                .checked_add(u64::from(size))
                .ok_or(Malformed::new(stsc_at, "sample offset overflows"))?;
            dts = dts
                .checked_add(u64::from(duration))
                .ok_or(Malformed::new(stts_at, "decode time overflows"))?;
        }
    }
    if samples.len() != count as usize {
        return Err(Malformed::new(stsc_at, "chunks hold fewer samples than stsz").into());
    }
    Ok(samples)
}

/// The chunk offsets of `stco` (32-bit) or `co64` (64-bit).
fn read_chunk_offsets(source: &mut dyn ByteSource, nodes: &[BoxNode], stbl: usize) -> Result<Vec<u64>> {
    if let Some(stco) = child(nodes, stbl, b"stco") {
        let (data, at) = load(source, node(nodes, stco)?)?;
        let (n, entries) = table(&data, at, 4, 4, "truncated stco")?;
        return Ok((0..n as usize).map(|i| u64::from(be32(entries, i * 4))).collect());
    }
    let co64 = child(nodes, stbl, b"co64").ok_or(Malformed::new(offset_of(nodes, stbl), "missing stco or co64 box"))?;
    let (data, at) = load(source, node(nodes, co64)?)?;
    let (n, entries) = table(&data, at, 4, 8, "truncated co64")?;
    Ok((0..n as usize)
        .map(|i| {
            let hi = u64::from(be32(entries, i * 8));
            (hi << 32) | u64::from(be32(entries, i * 8 + 4))
        })
        .collect())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::malformed::Error;
    use crate::mp4::boxes::walk;
    use crate::source::SliceSource;

    fn boxed(kind: &str, payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind.as_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn full(kind: &str, fields: &[u32]) -> Vec<u8> {
        let mut payload = vec![0, 0, 0, 0];
        fields.iter().for_each(|f| payload.extend_from_slice(&f.to_be_bytes()));
        boxed(kind, &payload)
    }

    /// A file with one track: `data` bytes of media, then the sample tables.
    fn file(tables: &[Vec<u8>], data_len: usize) -> Vec<u8> {
        let stbl = boxed("stbl", &tables.concat());
        let trak = boxed("trak", &boxed("mdia", &boxed("minf", &stbl)));
        [boxed("mdat", &vec![0u8; data_len]), boxed("moov", &trak)].concat()
    }

    fn read(data: &[u8]) -> Result<Vec<SampleRef>> {
        let mut source = SliceSource::new(data);
        let nodes = walk(&mut source)?;
        let trak = nodes.iter().position(|n| &n.header.fourcc == b"trak").expect("trak");
        read_samples(&mut source, &nodes, trak)
    }

    #[test]
    fn read_samples_chunks_runs_ctts_and_sync_samples() {
        // 5 samples of sizes 10, 20, 30, 40, 50 in 3 chunks: 2 samples, 2 samples, 1 sample (stsc runs 1 and 3).
        let mut stsz = vec![0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 5];
        for size in [10u32, 20, 30, 40, 50] {
            stsz.extend_from_slice(&size.to_be_bytes());
        }
        let data = file(
            &[
                full("stts", &[2, 3, 1000, 2, 500]),
                full("ctts", &[2, 3, 7, 2, (-3i32) as u32]),
                boxed("stsz", &stsz),
                full("stsc", &[2, 1, 2, 1, 3, 1, 1]),
                full("stco", &[3, 8, 28, 68]),
                full("stss", &[2, 1, 4]),
            ],
            200,
        );
        let samples = read(&data).expect("valid");
        assert_eq!(
            samples.iter().map(|s| s.offset).collect::<Vec<_>>(),
            [8, 18, 28, 58, 68]
        );
        assert_eq!(samples.iter().map(|s| s.size).collect::<Vec<_>>(), [10, 20, 30, 40, 50]);
        assert_eq!(
            samples.iter().map(|s| s.dts).collect::<Vec<_>>(),
            [0, 1000, 2000, 3000, 3500]
        );
        assert_eq!(
            samples.iter().map(|s| s.duration).collect::<Vec<_>>(),
            [1000, 1000, 1000, 500, 500]
        );
        assert_eq!(
            samples.iter().map(|s| s.composition_offset).collect::<Vec<_>>(),
            [7, 7, 7, -3, -3]
        );
        assert_eq!(
            samples.iter().map(|s| s.sync).collect::<Vec<_>>(),
            [true, false, false, true, false]
        );
    }

    #[test]
    fn read_samples_fixed_size_and_co64_and_all_sync_without_stss() {
        let data = file(
            &[
                full("stts", &[1, 3, 10]),
                full("stsz", &[7, 3]),
                full("stsc", &[1, 1, 3, 1]),
                {
                    let mut co64 = vec![0, 0, 0, 0, 0, 0, 0, 1];
                    co64.extend_from_slice(&8u64.to_be_bytes());
                    boxed("co64", &co64)
                },
            ],
            64,
        );
        let samples = read(&data).expect("valid");
        assert_eq!(
            samples.iter().map(|s| (s.offset, s.size)).collect::<Vec<_>>(),
            [(8, 7), (15, 7), (22, 7)]
        );
        assert!(samples.iter().all(|s| s.sync && s.composition_offset == 0));
    }

    #[test]
    fn read_samples_hostile_tables_are_malformed() {
        let ok = |extra_stss: Option<Vec<u8>>, stco: Vec<u32>, stts: Vec<u32>, stsc: Vec<u32>| {
            let mut tables = vec![
                full("stts", &stts),
                full("stsz", &[5, 2]),
                full("stsc", &stsc),
                full("stco", &stco),
            ];
            tables.extend(extra_stss);
            read(&file(&tables, 32))
        };
        let reason = |r: Result<Vec<SampleRef>>| match r {
            Err(Error::Malformed(m)) => m.reason,
            other => panic!("expected Malformed, got {other:?}"),
        };
        // Sanity: this layout is valid.
        assert!(ok(None, vec![1, 8], vec![1, 2, 10], vec![1, 1, 2, 1]).is_ok());
        assert!(reason(ok(None, vec![1, 8], vec![1, 3, 10], vec![1, 1, 2, 1])).contains("more samples"));
        assert!(reason(ok(None, vec![1, 8], vec![1, 1, 10], vec![1, 1, 2, 1])).contains("fewer samples"));
        assert!(reason(ok(None, vec![1, 4000], vec![1, 2, 10], vec![1, 1, 2, 1])).contains("past the end"));
        assert!(reason(ok(None, vec![0], vec![1, 2, 10], vec![1, 1, 2, 1])).contains("fewer samples"));
        assert!(reason(ok(None, vec![1, 8], vec![1, 2, 10], vec![1, 2, 1, 1])).contains("stsc"));
        assert!(
            reason(ok(
                Some(full("stss", &[1, 9])),
                vec![1, 8],
                vec![1, 2, 10],
                vec![1, 1, 2, 1]
            ))
            .contains("stss")
        );
        // A table that claims more entries than the box holds, and one above the entry limit.
        assert!(reason(ok(None, vec![1, 8], vec![9, 2, 10], vec![1, 1, 2, 1])).contains("truncated stts"));
        assert!(reason(ok(None, vec![1, 8], vec![u32::MAX, 2, 10], vec![1, 1, 2, 1])).contains("limit"));
    }

    #[test]
    fn read_samples_missing_boxes_are_named() {
        let result = read(&file(&[full("stts", &[0])], 0));
        assert!(matches!(result, Err(Error::Malformed(m)) if m.reason.contains("stsz")));
        let no_stbl = [boxed("moov", &boxed("trak", &boxed("mdia", &boxed("minf", &[]))))].concat();
        assert!(matches!(read(&no_stbl), Err(Error::Malformed(m)) if m.reason.contains("sample table")));
    }
}
