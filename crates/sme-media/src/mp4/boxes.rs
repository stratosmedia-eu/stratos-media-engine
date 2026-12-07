// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The box reader and walker: header (32-bit size, 64-bit `largesize`, `uuid`, size 0 = to the end of the parent), and an
//! explicit-stack walk of the whole tree with the limits of [`crate::limits`]. Only headers are read; payloads are never
//! loaded here. A broken file is [`Malformed`] with an offset and a fixed reason.

use crate::limits::{MAX_BOXES, MAX_METADATA_BOX_SIZE, MAX_TRACKS};
use crate::malformed::{Malformed, Result};
use crate::source::{ByteSource, check_depth};

/// A four-character box code.
pub type FourCc = [u8; 4];

/// Boxes that only hold other boxes and are walked into: the "container only" rows of `corpus/golden/specs/mp4-boxes.json`.
pub const CONTAINERS: [FourCc; 10] = [
    *b"moov", *b"trak", *b"edts", *b"mdia", *b"minf", *b"stbl", *b"udta", *b"mvex", *b"moof", *b"traf",
];

/// Boxes whose payload is media or padding: read as a range, never loaded, so the metadata size limit does not apply.
pub const STREAMED: [FourCc; 4] = [*b"mdat", *b"free", *b"skip", *b"wide"];

/// A box header with its extent validated against the parent.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxHeader {
    /// Offset of the first header byte.
    pub offset: u64,
    /// The four-character code.
    pub fourcc: FourCc,
    /// Header length: 8, 16 (64-bit size), 24 or 32 (with the 16-byte `uuid` type).
    pub header_size: u8,
    /// Total box size, header included.
    pub size: u64,
    /// The 16-byte user type of a `uuid` box.
    pub extended_type: Option<[u8; 16]>,
    /// The size field was 0: the box runs to the end of its parent.
    pub extends_to_end: bool,
}

impl BoxHeader {
    /// Offset of the first payload byte.
    pub fn payload_offset(&self) -> u64 {
        self.offset + u64::from(self.header_size)
    }

    /// Offset just after the box.
    pub fn end(&self) -> u64 {
        self.offset + self.size
    }

    /// Payload length in bytes.
    pub fn payload_size(&self) -> u64 {
        self.size - u64::from(self.header_size)
    }

    /// The code as text; bytes outside printable ASCII show as `?` (messages never echo file content).
    pub fn type_name(&self) -> String {
        self.fourcc
            .iter()
            .map(|&b| if (0x20..0x7F).contains(&b) { b as char } else { '?' })
            .collect()
    }
}

/// One box of the walked tree; the tree is a flat list in file order (pre-order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BoxNode {
    /// The header.
    pub header: BoxHeader,
    /// 0 for a top-level box.
    pub depth: usize,
    /// Index of the parent in the list, `None` at the top level.
    pub parent: Option<usize>,
}

/// Reads and validates the box header at `offset`; the box must end inside `parent_end`.
pub fn read_header(source: &mut dyn ByteSource, offset: u64, parent_end: u64) -> Result<BoxHeader> {
    let available = parent_end.saturating_sub(offset);
    if available < 8 {
        return Err(Malformed::new(offset, "fewer than 8 bytes left for a box header").into());
    }
    let mut head = [0u8; 8];
    source.read_exact_at(offset, &mut head)?;
    let mut size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
    let fourcc = [head[4], head[5], head[6], head[7]];
    let mut header_size: u8 = 8;
    let mut extends_to_end = false;
    if size == 1 {
        header_size = 16;
        if available < 16 {
            return Err(Malformed::new(offset, "truncated 64-bit box size").into());
        }
        let mut large = [0u8; 8];
        source.read_exact_at(offset + 8, &mut large)?;
        size = u64::from_be_bytes(large);
        if size > i64::MAX as u64 {
            return Err(Malformed::new(offset, "64-bit box size out of range").into());
        }
    } else if size == 0 {
        extends_to_end = true;
        size = available;
    }
    let mut extended_type = None;
    if fourcc == *b"uuid" {
        if available < u64::from(header_size) + 16 {
            return Err(Malformed::new(offset, "truncated uuid box header").into());
        }
        let mut user = [0u8; 16];
        source.read_exact_at(offset + u64::from(header_size), &mut user)?;
        extended_type = Some(user);
        header_size += 16;
    }
    if size < u64::from(header_size) {
        return Err(Malformed::new(offset, "box size smaller than its header").into());
    }
    if size > available {
        return Err(Malformed::new(offset, "box extends past the end of its parent").into());
    }
    Ok(BoxHeader {
        offset,
        fourcc,
        header_size,
        size,
        extended_type,
        extends_to_end,
    })
}

/// Walks every box of the file with an explicit stack (no recursion on file data).
///
/// Fails with the first problem: a bad header, nesting deeper than [`crate::limits::MAX_CONTAINER_DEPTH`], more than [`MAX_TRACKS`]
/// `trak` boxes or [`MAX_BOXES`] boxes, a metadata box above [`MAX_METADATA_BOX_SIZE`], a size-0 box that is not a
/// last top-level `mdat`, or trailing bytes shorter than a header.
pub fn walk(source: &mut dyn ByteSource) -> Result<Vec<BoxNode>> {
    let mut nodes: Vec<BoxNode> = Vec::new();
    // (next offset, end of the enclosing box, index of the enclosing box)
    let mut stack: Vec<(u64, u64, Option<usize>)> = vec![(0, source.len(), None)];
    let mut tracks = 0usize;
    while let Some((next, end, parent)) = stack.pop() {
        if next >= end {
            continue;
        }
        let header = read_header(source, next, end)?;
        let depth = stack.len();
        if nodes.len() >= MAX_BOXES {
            return Err(Malformed::new(header.offset, "more boxes than the limit").into());
        }
        if header.extends_to_end && (header.fourcc != *b"mdat" || depth != 0) {
            return Err(Malformed::new(header.offset, "size 0 on a box that is not the last top-level mdat").into());
        }
        if header.size > MAX_METADATA_BOX_SIZE && !STREAMED.contains(&header.fourcc) {
            return Err(Malformed::new(header.offset, "metadata box larger than the limit").into());
        }
        if header.fourcc == *b"trak" {
            tracks += 1;
            if tracks > MAX_TRACKS {
                return Err(Malformed::new(header.offset, "more tracks than the limit").into());
            }
        }
        let is_container = CONTAINERS.contains(&header.fourcc);
        let (box_end, payload) = (header.end(), header.payload_offset());
        let offset = header.offset;
        nodes.push(BoxNode { header, depth, parent });
        stack.push((box_end, end, parent));
        if is_container {
            check_depth(offset, depth + 1)?;
            stack.push((payload, box_end, Some(nodes.len() - 1)));
        }
    }
    Ok(nodes)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::malformed::Error;
    use crate::source::SliceSource;

    fn boxed(kind: &str, payload: &[u8]) -> Vec<u8> {
        let mut out = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
        out.extend_from_slice(kind.as_bytes());
        out.extend_from_slice(payload);
        out
    }

    fn ftyp() -> Vec<u8> {
        boxed("ftyp", b"isom\0\0\0\0isom")
    }

    fn walk_bytes(parts: &[&[u8]]) -> Result<Vec<BoxNode>> {
        let data: Vec<u8> = parts.concat();
        walk(&mut SliceSource::new(&data))
    }

    fn reason(result: Result<Vec<BoxNode>>) -> Malformed {
        match result {
            Err(Error::Malformed(m)) => m,
            other => panic!("expected Malformed, got {other:?}"),
        }
    }

    fn names(nodes: &[BoxNode]) -> Vec<String> {
        nodes.iter().map(|n| n.header.type_name()).collect()
    }

    #[test]
    fn walk_ftyp_moov_trak_mdat_returns_the_tree_in_file_order() {
        let moov = boxed(
            "moov",
            &[boxed("mvhd", &[0; 4]), boxed("trak", &boxed("tkhd", &[0; 4]))].concat(),
        );
        let nodes = walk_bytes(&[&ftyp(), &moov, &boxed("mdat", &[0; 10])]).expect("valid");
        assert_eq!(names(&nodes), ["ftyp", "moov", "mvhd", "trak", "tkhd", "mdat"]);
        assert_eq!(nodes.iter().map(|n| n.depth).collect::<Vec<_>>(), [0, 0, 1, 1, 2, 0]);
        assert_eq!(nodes[4].parent, Some(3));
    }

    #[test]
    fn read_header_sixty_four_bit_size_and_uuid() {
        let mut big = 1u32.to_be_bytes().to_vec();
        big.extend_from_slice(b"free");
        big.extend_from_slice(&20u64.to_be_bytes());
        big.extend_from_slice(&[0; 4]);
        let nodes = walk_bytes(&[&ftyp(), &big]).expect("valid");
        assert_eq!((nodes[1].header.header_size, nodes[1].header.size), (16, 20));

        let mut uuid = 26u32.to_be_bytes().to_vec();
        uuid.extend_from_slice(b"uuid");
        uuid.extend((1..=16).map(|b| b as u8));
        uuid.extend_from_slice(&[0, 0]);
        let nodes = walk_bytes(&[&ftyp(), &uuid]).expect("valid");
        assert_eq!(nodes[1].header.header_size, 24);
        assert_eq!(
            nodes[1].header.extended_type,
            Some(core::array::from_fn(|i| i as u8 + 1))
        );
    }

    #[test]
    fn walk_size_zero_is_valid_only_on_the_last_top_level_mdat() {
        let mut mdat = vec![0, 0, 0, 0];
        mdat.extend_from_slice(b"mdat");
        mdat.extend_from_slice(&[0; 6]);
        let nodes = walk_bytes(&[&ftyp(), &mdat]).expect("valid");
        assert!(nodes[1].header.extends_to_end);
        assert_eq!(nodes[1].header.end() - nodes[1].header.offset, 14);

        let mut ftyp0 = ftyp();
        ftyp0[..4].copy_from_slice(&0u32.to_be_bytes());
        let m = reason(walk_bytes(&[&ftyp0, &boxed("moov", &[])])); // M03
        assert_eq!(m.offset, 0);
    }

    #[test]
    fn walk_hostile_sizes_are_malformed_at_the_box() {
        let cut = ftyp()[..16].to_vec(); // M01
        assert!(reason(walk_bytes(&[&cut])).reason.contains("past the end"));

        let mut moov = boxed("moov", &[]);
        moov[..4].copy_from_slice(&u32::MAX.to_be_bytes()); // M07
        let f = ftyp();
        assert_eq!(reason(walk_bytes(&[&f, &moov])).offset, f.len() as u64);

        let mut max = 1u32.to_be_bytes().to_vec(); // M06
        max.extend_from_slice(b"ftyp");
        max.extend_from_slice(&u64::MAX.to_be_bytes());
        reason(walk_bytes(&[&max]));

        let mut small = boxed("free", &[0; 4]);
        small[..4].copy_from_slice(&7u32.to_be_bytes());
        reason(walk_bytes(&[&ftyp(), &small]));
        reason(walk_bytes(&[&ftyp(), &[1, 2, 3]]));
    }

    #[test]
    fn walk_metadata_box_above_the_limit_is_refused_before_any_payload_read() {
        let mut header = 1u32.to_be_bytes().to_vec();
        header.extend_from_slice(b"stsd");
        header.extend_from_slice(&(MAX_METADATA_BOX_SIZE + 1).to_be_bytes());
        // A source that claims the size without holding the bytes.
        struct Sparse(Vec<u8>, u64);
        impl ByteSource for Sparse {
            fn len(&self) -> u64 {
                self.1
            }
            fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
                for (i, b) in buf.iter_mut().enumerate() {
                    *b = self.0.get(offset as usize + i).copied().unwrap_or(0);
                }
                Ok(())
            }
        }
        let m = reason(walk(&mut Sparse(header, MAX_METADATA_BOX_SIZE + 1)));
        assert!(m.reason.contains("larger than the limit"));
    }

    #[test]
    fn walk_depth_limit_16_ok_17_and_deeper_malformed() {
        for (depth, ok) in [(16, true), (17, false), (50, false), (150, false)] {
            let mut inner = boxed("free", &[]);
            for i in 0..depth {
                inner = boxed(if i % 2 == 0 { "trak" } else { "mdia" }, &inner);
            }
            let result = walk_bytes(&[&ftyp(), &inner]);
            // trak boxes are counted as tracks too: at most 128, fine here.
            assert_eq!(result.is_ok(), ok, "depth {depth}");
            if !ok {
                assert!(reason(result).reason.contains("deeper"));
            }
        }
    }

    #[test]
    fn walk_more_tracks_than_the_limit_is_malformed() {
        let traks = (0..=MAX_TRACKS)
            .map(|_| boxed("trak", &[]))
            .collect::<Vec<_>>()
            .concat();
        let m = reason(walk_bytes(&[&ftyp(), &boxed("moov", &traks)]));
        assert!(m.reason.contains("tracks"));
    }

    #[test]
    fn walk_empty_file_has_no_boxes() {
        assert!(walk_bytes(&[]).expect("empty").is_empty());
    }

    #[test]
    fn type_name_shows_non_printable_bytes_as_question_marks() {
        let header = BoxHeader {
            offset: 0,
            fourcc: [0x00, 0xFF, b'A', b'B'],
            header_size: 8,
            size: 8,
            extended_type: None,
            extends_to_end: false,
        };
        assert_eq!(header.type_name(), "??AB");
    }

    #[test]
    fn containers_are_the_container_only_rows_of_the_spec() {
        assert_eq!(CONTAINERS.len(), 10);
        for name in ["moov", "trak", "mdia", "minf", "stbl", "mvex", "moof", "traf"] {
            assert!(
                CONTAINERS.contains(&name.as_bytes().try_into().expect("four bytes")),
                "{name}"
            );
        }
    }
}
