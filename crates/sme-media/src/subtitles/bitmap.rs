// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2014 Petri Hintukainen <phintuka@users.sourceforge.net>
// Copyright (c) 2009 Stephen Backway
// Copyright (c) 2005 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: bounded bitmap subtitle metadata and SUP records, SUB-04.
// Derived from: jellyfin-ffmpeg/libavformat/supenc.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/pgssubdec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/dvdsubdec.c @ 7250de8375a4

//! Bounded PGS segment framing, SUP output, and DVD subtitle extradata dimensions.

use crate::limits::MAX_PROBE_MEMORY_PER_FILE;

/// The `u8` type and big-endian `u16` size in every PGS segment (`supenc.c:46–47`).
const PGS_HEADER_BYTES: usize = 3;
/// One packed subtitle packet may hold many segments. Bound malformed sequences independently of their bytes.
const MAX_PGS_SEGMENTS: usize = 4096;
/// The 10-byte SUP prefix before the PGS segment header: magic, PTS and DTS (`supenc.c:55–58`).
const SUP_HEADER_BYTES: usize = 10;
/// Bound memory used by a single packed bitmap subtitle packet.
pub(crate) const MAX_BITMAP_PACKET_BYTES: u64 = 16 * 1024 * 1024;
/// The display canvas size limit for the supported DVD/BD presentation formats.
const MAX_BITMAP_CANVAS: u32 = 8192;
/// A VobSub size/palette header is a small text index. Bound its scan independently of the track's extradata limit.
const MAX_VOBSUB_PRIVATE_BYTES: usize = 64 * 1024;
/// Presentation Composition segment and its minimum header length (`pgssubdec.c`, `parse_presentation_segment`).
const PCS: u8 = 0x16;
const PCS_HEADER_BYTES: usize = 11;

fn pgs_segments(mut data: &[u8], mut segment: impl FnMut(&[u8]) -> Option<()>) -> Option<()> {
    if data.is_empty() || u64::try_from(data.len()).ok()? > MAX_BITMAP_PACKET_BYTES {
        return None;
    }
    for _ in 0..MAX_PGS_SEGMENTS {
        let &[_, hi, lo] = data.first_chunk::<PGS_HEADER_BYTES>()?;
        let end = PGS_HEADER_BYTES + usize::from(u16::from_be_bytes([hi, lo]));
        let (complete, rest) = data.split_at_checked(end)?;
        segment(complete)?;
        if rest.is_empty() {
            return Some(());
        }
        data = rest;
    }
    None
}

fn canvas(width: u32, height: u32) -> Option<(u32, u32)> {
    (width > 0 && height > 0 && width <= MAX_BITMAP_CANVAS && height <= MAX_BITMAP_CANVAS).then_some((width, height))
}

/// A complete PGS packet's canvas, when it contains a presentation segment. Failure means the packet is unsupported.
pub fn pgs_canvas(data: &[u8]) -> Option<Option<(u32, u32)>> {
    let mut size = None;
    pgs_segments(data, |segment| {
        if segment.first() == Some(&PCS) {
            let payload = segment.get(PGS_HEADER_BYTES..)?;
            if payload.len() < PCS_HEADER_BYTES {
                return None;
            }
            let &[w1, w0, h1, h0] = payload.first_chunk::<4>()?;
            let dimensions = canvas(
                u32::from(u16::from_be_bytes([w1, w0])),
                u32::from(u16::from_be_bytes([h1, h0])),
            )?;
            if size.is_some_and(|previous| previous != dimensions) {
                return None;
            }
            size = Some(dimensions);
        }
        Some(())
    })?;
    Some(size)
}

/// Append a packet as SUP records (`sup_write_packet`). Each segment gets its own PTS and DTS header.
/// If framing is invalid or capped, the output is restored to its original length.
pub fn append_sup_packet(output: &mut Vec<u8>, packet: &[u8], pts: u32, dts: u32) -> Option<()> {
    let before = output.len();
    let result = pgs_segments(packet, |segment| {
        let next = output.len().checked_add(SUP_HEADER_BYTES + segment.len())?;
        if u64::try_from(next).ok()? > MAX_PROBE_MEMORY_PER_FILE {
            return None;
        }
        output.extend_from_slice(b"PG");
        output.extend_from_slice(&pts.to_be_bytes());
        output.extend_from_slice(&dts.to_be_bytes());
        output.extend_from_slice(segment);
        Some(())
    });
    if result.is_none() {
        output.truncate(before);
    }
    result
}

/// Resolve the `size:` directive in `dvdsub_parse_extradata`. No directive leaves the canvas unspecified.
pub fn vobsub_canvas(codec_private: &[u8]) -> Option<Option<(u32, u32)>> {
    if codec_private.len() > MAX_VOBSUB_PRIVATE_BYTES {
        return None;
    }
    let text = codec_private.split(|&byte| byte == 0).next()?;
    let mut size = None;
    for line in text.split(|&byte| matches!(byte, b'\n' | b'\r')) {
        if let Some(value) = line.strip_prefix(b"size:") {
            let (width, height) = std::str::from_utf8(value).ok()?.trim().split_once('x')?;
            size = Some(canvas(width.parse().ok()?, height.parse().ok()?)?);
        }
    }
    Some(size)
}
