// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The EBML reader (RFC 8794): element IDs and sizes as variable-length integers, element headers checked against the
//! parent, unknown sizes, and an explicit-stack walk of the whole tree with the limits of [`crate::limits`]. Only
//! headers are read by the walker; payloads are read on request ([`read_payload`]) after the size limit check. A
//! broken file is [`Malformed`] with an offset and a fixed reason, never a panic.

use super::elements::{self, Kind};
use crate::limits::{MAX_BOXES, MAX_ELEMENT_ID_BYTES, MAX_TRACKS, MAX_VINT_BYTES};
use crate::malformed::{Malformed, Result};
use crate::source::{ByteSource, check_depth, read_loadable};

/// `TrackEntry` ID: counted against [`MAX_TRACKS`].
const TRACK_ENTRY: u32 = 0xAE;

/// A variable-length integer read from the file.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Vint {
    /// Length in bytes, 1 to 8.
    pub length: u8,
    /// The bytes as a number, length marker kept (an element ID such as `0x1A45DFA3`).
    pub raw: u64,
    /// The value without the marker bit (a size).
    pub value: u64,
}

impl Vint {
    /// All data bits set: the reserved "unknown size" of RFC 8794 section 6.
    pub fn is_unknown(&self) -> bool {
        self.value == (1u64 << (7 * u32::from(self.length))) - 1
    }
}

/// Decodes the variable-length integer at the start of `bytes`; `max_length` is the limit for this field (4 for an ID,
/// 8 for a size). `offset` is only used in the error.
pub fn decode_vint(bytes: &[u8], offset: u64, max_length: usize) -> std::result::Result<Vint, Malformed> {
    let first = *bytes
        .first()
        .ok_or(Malformed::new(offset, "no byte left for a variable-length integer"))?;
    if first == 0 {
        return Err(Malformed::new(
            offset,
            "variable-length integer starts with a zero byte",
        ));
    }
    let length = first.leading_zeros() as usize + 1; // 1 to 8 as `first` is not 0
    if length > max_length {
        return Err(Malformed::new(offset, "variable-length integer longer than its limit"));
    }
    let raw_bytes = bytes
        .get(..length)
        .ok_or(Malformed::new(offset, "variable-length integer cut short"))?;
    let raw = raw_bytes.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b));
    let value = raw & ((1u64 << (7 * length)) - 1);
    Ok(Vint {
        length: length as u8,
        raw,
        value,
    })
}

/// An element header with its extent checked against the parent.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ElementHeader {
    /// Offset of the first ID byte.
    pub offset: u64,
    /// The ID with its length marker (`0x1A45DFA3`).
    pub id: u32,
    /// ID length plus size field length, 2 to 12.
    pub header_size: u8,
    /// Payload length. For an unknown size: up to the end of the parent when read alone, up to where the walker saw the
    /// element end after [`walk`].
    pub data_size: u64,
    /// The size field was the reserved "unknown" value.
    pub unknown_size: bool,
}

impl ElementHeader {
    /// Offset of the first payload byte.
    pub fn data_offset(&self) -> u64 {
        self.offset + u64::from(self.header_size)
    }

    /// Offset just after the element.
    pub fn end(&self) -> u64 {
        self.data_offset() + self.data_size
    }

    /// The name of the ID in the element table, if it has one.
    pub fn name(&self) -> Option<&'static str> {
        elements::name(self.id)
    }
}

/// One element of the walked tree; the tree is a flat list in file order (pre-order).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ElementNode {
    /// The header.
    pub header: ElementHeader,
    /// 0 for a top-level element.
    pub depth: usize,
    /// Index of the parent in the list, `None` at the top level.
    pub parent: Option<usize>,
}

/// Reads and validates the element header at `offset`; a sized element must end inside `parent_end`.
pub fn read_header(source: &mut dyn ByteSource, offset: u64, parent_end: u64) -> Result<ElementHeader> {
    read_header_with(source, offset, parent_end, false)
}

/// Like [`read_header`], but an element that claims more bytes than `parent_end` leaves is cut to what is there (a
/// download that stopped early: its `Segment` header is intact, its end is not). Callers see it by comparing sizes.
pub fn read_header_clamped(source: &mut dyn ByteSource, offset: u64, parent_end: u64) -> Result<ElementHeader> {
    read_header_with(source, offset, parent_end, true)
}

fn read_header_with(source: &mut dyn ByteSource, offset: u64, parent_end: u64, clamp: bool) -> Result<ElementHeader> {
    let available = parent_end.saturating_sub(offset);
    // At most 4 ID bytes and 8 size bytes; fewer when the parent ends earlier.
    let want = available.min((MAX_ELEMENT_ID_BYTES + MAX_VINT_BYTES) as u64) as usize;
    if want < 2 {
        return Err(Malformed::new(offset, "fewer than 2 bytes left for an element header").into());
    }
    let mut head = [0u8; MAX_ELEMENT_ID_BYTES + MAX_VINT_BYTES];
    let short = || Malformed::new(offset, "fewer bytes than an element header");
    let head = head.get_mut(..want).ok_or_else(short)?;
    source.read_exact_at(offset, head)?;
    let id = decode_vint(head, offset, MAX_ELEMENT_ID_BYTES)?;
    // `decode_vint` read `id.length` bytes of `head`, so the size field starts inside it.
    let size_bytes = head.get(usize::from(id.length)..).ok_or_else(short)?;
    let size = decode_vint(size_bytes, offset + u64::from(id.length), MAX_VINT_BYTES)?;
    let header_size = id.length + size.length;
    let body = available - u64::from(header_size).min(available);
    let id_value = u32::try_from(id.raw).map_err(|_| Malformed::new(offset, "element ID does not fit 32 bits"))?;
    let unknown_size = size.is_unknown();
    let mut data_size = if unknown_size { body } else { size.value };
    if data_size > body {
        if !clamp {
            return Err(Malformed::new(offset, "element extends past the end of its parent").into());
        }
        data_size = body;
    }
    if unknown_size && elements::lookup(id_value).is_some_and(|e| e.kind != Kind::Master) {
        return Err(Malformed::new(offset, "unknown size on an element that cannot have one").into());
    }
    Ok(ElementHeader {
        offset,
        id: id_value,
        header_size,
        data_size,
        unknown_size,
    })
}

/// One frame of the walker's stack: a master element being read.
struct Frame {
    /// Index of the element in the node list.
    node: usize,
    /// Offset of the next child header.
    next: u64,
    /// End of the payload as far as it is known (the parent's end for an unknown size).
    end: u64,
}

/// True when `child` may appear directly inside a master element with ID `parent`: the table says so, or the table does
/// not know the child (global elements such as `Void` and `CRC-32`, and everything the table leaves out).
fn belongs_to(child: u32, parent: u32) -> bool {
    elements::lookup(child).is_none_or(|e| e.parent == Some(parent))
}

/// Walks every element of the file with an explicit stack (no recursion on file data).
///
/// Master elements of the table are entered, everything else is stepped over. An element with the unknown size ends
/// where the next element appears that the table does not allow inside it (a `Cluster` followed by a `Cluster`, a live
/// `Segment` followed by nothing: the end of its parent). Fails with the first problem: a bad header, nesting deeper
/// than [`MAX_CONTAINER_DEPTH`], more than [`MAX_TRACKS`] `TrackEntry` elements or [`MAX_BOXES`] elements.
pub fn walk(source: &mut dyn ByteSource) -> Result<Vec<ElementNode>> {
    let mut nodes: Vec<ElementNode> = Vec::new();
    let total = source.len();
    // The root has no element of its own: its frame points at a node index that is never used.
    let mut stack: Vec<Frame> = vec![Frame {
        node: usize::MAX,
        next: 0,
        end: total,
    }];
    let mut tracks = 0usize;
    while let Some(top) = stack.last() {
        let (next, end) = (top.next, top.end);
        let frame_node = nodes.get(top.node).filter(|_| stack.len() > 1);
        let in_unknown = frame_node.is_some_and(|n| n.header.unknown_size);
        let frame_id = frame_node.map(|n| n.header.id);
        if next >= end {
            close(&mut stack, &mut nodes, end);
            continue;
        }
        let header = read_header(source, next, end)?;
        if let Some(frame_id) = frame_id.filter(|_| in_unknown) {
            if !belongs_to(header.id, frame_id) {
                // The unknown-size element ended just before this one.
                close(&mut stack, &mut nodes, next);
                continue;
            }
        }
        if nodes.len() >= MAX_BOXES {
            return Err(Malformed::new(header.offset, "more elements than the limit").into());
        }
        if header.id == TRACK_ENTRY {
            tracks += 1;
            if tracks > MAX_TRACKS {
                return Err(Malformed::new(header.offset, "more tracks than the limit").into());
            }
        }
        let depth = stack.len() - 1;
        let parent = stack.last().map(|f| f.node).filter(|&n| n != usize::MAX);
        let index = nodes.len();
        let master = elements::is_master(header.id);
        nodes.push(ElementNode { header, depth, parent });
        if master {
            check_depth(header.offset, depth + 1)?;
            // The parent resumes after this element once the frame closes (known size: right away).
            if let Some(frame) = stack.last_mut() {
                frame.next = header.end();
            }
            stack.push(Frame {
                node: index,
                next: header.data_offset(),
                end: header.end(),
            });
        } else if let Some(frame) = stack.last_mut() {
            frame.next = header.end();
        }
    }
    Ok(nodes)
}

/// Pops the top frame; an unknown-size element gets its real end, and the parent resumes there.
fn close(stack: &mut Vec<Frame>, nodes: &mut [ElementNode], end: u64) {
    let Some(frame) = stack.pop() else { return };
    // The root frame's index (`usize::MAX`) is no node.
    let Some(node) = nodes.get_mut(frame.node) else { return };
    let header = &mut node.header;
    if header.unknown_size {
        header.data_size = end.saturating_sub(header.data_offset());
    }
    if let Some(parent) = stack.last_mut() {
        parent.next = header.end();
    }
}

/// The direct children of `parent`, read one level deep (no nesting): for masters the walker does not enter, such as
/// `Colour`. A child with an unknown size runs to the end of `parent`.
pub fn children(source: &mut dyn ByteSource, parent: &ElementHeader) -> Result<Vec<ElementHeader>> {
    let mut out = Vec::new();
    let end = parent.end();
    let mut at = parent.data_offset();
    while at < end {
        if out.len() >= MAX_BOXES {
            return Err(Malformed::new(at, "more elements than the limit").into());
        }
        let header = read_header(source, at, end)?;
        at = header.end();
        out.push(header);
    }
    Ok(out)
}

/// Reads the payload of an element whole, after the size limit check of [`read_loadable`].
pub fn read_payload(source: &mut dyn ByteSource, header: &ElementHeader) -> Result<Vec<u8>> {
    read_loadable(source, header.data_offset(), header.data_size)
}

/// An unsigned integer payload of 0 to 8 bytes (an empty payload is the default 0).
pub fn parse_uint(data: &[u8], offset: u64) -> std::result::Result<u64, Malformed> {
    if data.len() > 8 {
        return Err(Malformed::new(offset, "integer longer than 8 bytes"));
    }
    Ok(data.iter().fold(0u64, |acc, &b| (acc << 8) | u64::from(b)))
}

/// A float payload: 0 bytes is 0.0, 4 bytes `f32`, 8 bytes `f64`; other lengths are malformed.
pub fn parse_float(data: &[u8], offset: u64) -> std::result::Result<f64, Malformed> {
    match *data {
        [] => Ok(0.0),
        [a, b, c, d] => Ok(f64::from(f32::from_be_bytes([a, b, c, d]))),
        [a, b, c, d, e, f, g, h] => Ok(f64::from_be_bytes([a, b, c, d, e, f, g, h])),
        _ => Err(Malformed::new(offset, "float is not 0, 4 or 8 bytes")),
    }
}

/// A text payload: the bytes before the first NUL (padding), which must be valid UTF-8.
pub fn parse_string(data: &[u8], offset: u64) -> std::result::Result<&str, Malformed> {
    let text = data.split(|&b| b == 0).next().unwrap_or_default();
    std::str::from_utf8(text).map_err(|_| Malformed::new(offset, "text is not valid UTF-8"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::malformed::Error;
    use crate::source::SliceSource;

    fn walk_bytes(data: &[u8]) -> Result<Vec<ElementNode>> {
        walk(&mut SliceSource::new(data))
    }

    fn reason<T: std::fmt::Debug>(result: Result<T>) -> Malformed {
        match result {
            Err(Error::Malformed(m)) => m,
            other => panic!("expected Malformed, got {other:?}"),
        }
    }

    /// An element with a one-byte size (payload under 127 bytes).
    fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.push(0x80 | payload.len() as u8);
        out.extend_from_slice(payload);
        out
    }

    fn unknown_size(id: &[u8], payload: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.push(0xFF);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn decode_vint_all_lengths_and_the_unknown_value() {
        let v = decode_vint(&[0x81], 0, 8).expect("1 byte");
        assert_eq!((v.length, v.raw, v.value), (1, 0x81, 1));
        let v = decode_vint(&[0x40, 0x02], 0, 8).expect("2 bytes");
        assert_eq!((v.length, v.value), (2, 2));
        let v = decode_vint(&[0x1A, 0x45, 0xDF, 0xA3], 0, 4).expect("ID");
        assert_eq!((v.length, v.raw), (4, 0x1A45DFA3));
        let v = decode_vint(&[0x01, 0, 0, 0, 0, 0, 0, 5], 0, 8).expect("8 bytes");
        assert_eq!((v.length, v.value), (8, 5));
        assert!(decode_vint(&[0xFF], 0, 8).expect("unknown").is_unknown());
        assert!(decode_vint(&[0x7F, 0xFF], 0, 8).expect("unknown").is_unknown());
        assert!(!decode_vint(&[0x7F, 0xFE], 0, 8).expect("max").is_unknown());
        assert!(
            decode_vint(&[0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF], 0, 8)
                .expect("unknown")
                .is_unknown()
        );
    }

    #[test]
    fn decode_vint_bad_input_is_malformed() {
        assert!(decode_vint(&[], 7, 8).is_err());
        assert_eq!(decode_vint(&[0x00, 0x01], 3, 8).expect_err("zero").offset, 3);
        assert!(decode_vint(&[0x10, 0, 0], 0, 8).is_err()); // 4 bytes announced, 3 there
        assert!(decode_vint(&[0x08, 0, 0, 0, 0], 0, 4).is_err()); // 5-byte ID above the ID limit
    }

    #[test]
    fn walk_nested_masters_returns_the_tree_in_file_order() {
        let track = element(&[0xAE], &[element(&[0xD7], &[1]), element(&[0x83], &[2])].concat());
        let tracks = element(&[0x16, 0x54, 0xAE, 0x6B], &track);
        let segment = element(&[0x18, 0x53, 0x80, 0x67], &tracks);
        let data = [
            element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"webm")),
            segment,
        ]
        .concat();
        let nodes = walk_bytes(&data).expect("valid");
        let names: Vec<_> = nodes.iter().map(|n| n.header.name().unwrap_or("?")).collect();
        assert_eq!(
            names,
            [
                "EBML",
                "DocType",
                "Segment",
                "Tracks",
                "TrackEntry",
                "TrackNumber",
                "TrackType"
            ]
        );
        assert_eq!(nodes.iter().map(|n| n.depth).collect::<Vec<_>>(), [0, 1, 0, 1, 2, 3, 3]);
        assert_eq!(nodes[5].parent, Some(4));
    }

    #[test]
    fn walk_unknown_size_cluster_ends_at_the_next_cluster() {
        let cluster1 = unknown_size(&[0x1F, 0x43, 0xB6, 0x75], &element(&[0xE7], &[0]));
        let cluster2 = unknown_size(&[0x1F, 0x43, 0xB6, 0x75], &element(&[0xE7], &[9]));
        let segment = unknown_size(
            &[0x18, 0x53, 0x80, 0x67],
            &[cluster1.clone(), cluster2.clone()].concat(),
        );
        let nodes = walk_bytes(&segment).expect("valid");
        let kinds: Vec<_> = nodes
            .iter()
            .map(|n| (n.header.name().unwrap_or("?"), n.depth))
            .collect();
        assert_eq!(
            kinds,
            [
                ("Segment", 0),
                ("Cluster", 1),
                ("Timestamp", 2),
                ("Cluster", 1),
                ("Timestamp", 2)
            ]
        );
        assert!(nodes[0].header.unknown_size);
        assert_eq!(nodes[0].header.end(), segment.len() as u64);
        assert_eq!(nodes[1].header.end(), nodes[3].header.offset);
        assert_eq!(nodes[3].header.end(), segment.len() as u64);
    }

    #[test]
    fn walk_unknown_size_on_a_leaf_of_the_table_is_malformed() {
        let data = unknown_size(&[0xD7], &[1]);
        assert!(reason(walk_bytes(&data)).reason.contains("unknown size"));
    }

    #[test]
    fn walk_hostile_sizes_are_malformed_at_the_element() {
        let mut data = element(&[0x18, 0x53, 0x80, 0x67], &element(&[0xAE], &[]));
        data[4] = 0xFE; // Segment claims 126 bytes, 3 are there
        assert_eq!(reason(walk_bytes(&data)).offset, 0);
        assert_eq!(reason(walk_bytes(&[0x1A])).offset, 0);
        assert_eq!(reason(walk_bytes(&[0x00, 0x80])).offset, 0);
        // 8-byte size of 2^56 - 2 (the largest sized value): past the parent.
        let huge = [0xEC, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFE];
        assert!(reason(walk_bytes(&huge)).reason.contains("past the end"));
        // Trailing single byte.
        let mut tail = element(&[0xEC], &[0]);
        tail.push(0x80);
        assert_eq!(reason(walk_bytes(&tail)).offset, 3);
    }

    #[test]
    fn walk_depth_limit_16_ok_17_and_deeper_malformed() {
        for (depth, ok) in [(16usize, true), (17, false), (200, false)] {
            // Video (E0) inside Video: the walker enters every master of the table, whatever its parent.
            let mut inner = element(&[0xEC], &[]);
            for _ in 0..depth {
                inner = element(&[0xE0], &inner);
            }
            let result = walk_bytes(&inner);
            assert_eq!(result.is_ok(), ok, "depth {depth}");
            if !ok {
                assert!(reason(result).reason.contains("deeper"));
            }
        }
    }

    #[test]
    fn walk_more_tracks_than_the_limit_is_malformed() {
        let entries: Vec<u8> = (0..=MAX_TRACKS).flat_map(|_| element(&[0xAE], &[])).collect();
        // Tracks and Segment sizes above 127 need longer fields: build with a 2-byte size.
        let mut seg = vec![0x18, 0x53, 0x80, 0x67];
        let body = [
            vec![
                0x16,
                0x54,
                0xAE,
                0x6B,
                0x40 | (entries.len() >> 8) as u8,
                entries.len() as u8,
            ],
            entries,
        ]
        .concat();
        seg.extend_from_slice(&[0x40 | (body.len() >> 8) as u8, body.len() as u8]);
        seg.extend_from_slice(&body);
        assert!(reason(walk_bytes(&seg)).reason.contains("tracks"));
    }

    #[test]
    fn walk_empty_file_has_no_elements() {
        assert!(walk_bytes(&[]).expect("empty").is_empty());
    }

    #[test]
    fn children_reads_one_level_and_read_payload_the_bytes() {
        let colour = element(
            &[0x55, 0xB0],
            &[element(&[0x55, 0xB1], &[9]), element(&[0x55, 0xB9], &[1])].concat(),
        );
        let mut src = SliceSource::new(&colour);
        let header = read_header(&mut src, 0, colour.len() as u64).expect("header");
        let kids = children(&mut src, &header).expect("children");
        assert_eq!(kids.iter().map(|k| k.id).collect::<Vec<_>>(), [0x55B1, 0x55B9]);
        assert_eq!(read_payload(&mut src, &kids[0]).expect("payload"), [9]);
    }

    #[test]
    fn parse_values() {
        assert_eq!(parse_uint(&[], 0).expect("empty"), 0);
        assert_eq!(parse_uint(&[1, 0], 0).expect("two"), 256);
        assert!(parse_uint(&[0; 9], 0).is_err());
        assert_eq!(parse_float(&1.5f32.to_be_bytes(), 0).expect("f32"), 1.5);
        assert_eq!(parse_float(&48000.0f64.to_be_bytes(), 0).expect("f64"), 48000.0);
        assert!(parse_float(&[1, 2, 3], 0).is_err());
        assert_eq!(parse_string(b"eng\0\0", 0).expect("padded"), "eng");
        assert!(parse_string(&[0xFF, 0xFE], 0).is_err());
    }
}
