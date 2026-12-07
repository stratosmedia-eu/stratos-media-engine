// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Hostile Matroska files for the packet source: a laced block with a `BlockDuration` near 2^63 (S36) and a
//! file of more empty clusters than the limit (S35). The files are built here, element by element.

use sme_media::malformed::{Error, Result};
use sme_media::remux::mkv_source::MatroskaPacketSource;
use sme_media::source::{ByteSource, SliceSource};

/// An element with an 8-byte size.
fn element(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.push(0x01);
    out.extend_from_slice(&(payload.len() as u64).to_be_bytes()[1..]);
    out.extend_from_slice(payload);
    out
}

/// The EBML header and the start of a segment of unknown size with one AAC audio track (number 1).
fn head() -> Vec<u8> {
    let mut out = element(&[0x1A, 0x45, 0xDF, 0xA3], &element(&[0x42, 0x82], b"matroska"));
    let track = [
        element(&[0xD7], &[1]),                // TrackNumber
        element(&[0x73, 0xC5], &[1]),          // TrackUID
        element(&[0x83], &[2]),                // TrackType: audio
        element(&[0x86], b"A_AAC"),            // CodecID
        element(&[0x63, 0xA2], &[0x12, 0x10]), // CodecPrivate: AAC-LC 44.1 kHz stereo
        element(
            &[0xE1],
            &[element(&[0xB5], &44_100f64.to_be_bytes()), element(&[0x9F], &[2])].concat(),
        ),
    ]
    .concat();
    let tracks = element(&[0x16, 0x54, 0xAE, 0x6B], &element(&[0xAE], &track));
    // Segment of unknown size: everything after it belongs to it.
    out.extend_from_slice(&[0x18, 0x53, 0x80, 0x67, 0x01, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF, 0xFF]);
    // Info with the default time scale, so that the probe stops at the first cluster.
    out.extend_from_slice(&element(
        &[0x15, 0x49, 0xA9, 0x66],
        &element(&[0x2A, 0xD7, 0xB1], &1_000_000u32.to_be_bytes()),
    ));
    out.extend_from_slice(&tracks);
    out
}

/// the share of each lace in the block's duration was `duration * (index + 1)` in 64 bits, which overflows
/// (a panic in a debug build, a wrapped duration in a release build) for a `BlockDuration` near 2^63.
#[test]
fn a_laced_block_with_a_huge_duration_returns_a_result() {
    // Block: track 1, time 0, Xiph lacing (flags 0x02), two frames: the first 1 byte, the second the rest (2 bytes).
    let block = [0x81, 0x00, 0x00, 0x02, 0x01, 0x01, 0xAA, 0xBB, 0xCC];
    let group = [
        element(&[0xA1], &block),
        element(&[0x9B], &(i64::MAX as u64).to_be_bytes()),
    ]
    .concat();
    let cluster = element(
        &[0x1F, 0x43, 0xB6, 0x75],
        &[element(&[0xE7], &[0]), element(&[0xA0], &group)].concat(),
    );
    let mut file = head();
    file.extend_from_slice(&cluster);
    // A result, not a panic; the frames are there with durations that fit.
    let source = MatroskaPacketSource::open(&mut SliceSource::new(&file), &[]);
    assert!(source.is_ok_and(|s| s.len() == 2), "both frames read");
}

/// A file that is the head followed by empty clusters (`1F 43 B6 75 80`) up to `len` bytes, produced on demand.
struct EmptyClusters {
    head: Vec<u8>,
    len: u64,
}

impl ByteSource for EmptyClusters {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        const CLUSTER: [u8; 5] = [0x1F, 0x43, 0xB6, 0x75, 0x80];
        for (i, byte) in buf.iter_mut().enumerate() {
            let at = offset + i as u64;
            let head = self.head.len() as u64;
            *byte = match self.head.get(at as usize) {
                Some(&b) if at < head => b,
                _ => CLUSTER[((at - head) % 5) as usize],
            };
        }
        Ok(())
    }
}

/// every cluster's start was kept, empty ones too, without a limit (a 5-byte cluster cost 8 bytes of
/// memory, so the list grew faster than the file). Past `MAX_INDEX_ENTRIES` (10^6) clusters the file is refused.
#[test]
fn more_empty_clusters_than_the_limit_are_refused() {
    let head = head();
    let len = head.len() as u64 + 5 * 1_000_100;
    let result = MatroskaPacketSource::open(&mut EmptyClusters { head, len }, &[]);
    assert!(
        matches!(result, Err(Error::Malformed(_))),
        "refused: {}",
        result.is_err()
    );
}
