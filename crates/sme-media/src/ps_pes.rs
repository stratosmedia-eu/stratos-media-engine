// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: program-stream PES headers and DVD navigation validation, TS-06.
// Derived from: ffmpeg/libavformat/mpeg.c @ 1041abdc962f

//! MPEG program-stream pack and PES headers.

use crate::malformed::{Error, Malformed, Result};

/// Maximum bytes scanned for a start code in one call (FFmpeg's MAX_SYNC_SIZE).
const MAX_SYNC_BYTES: usize = 100_000;
/// A PES packet's 16-bit length bounds its contents to this many bytes.
const MAX_PES_BYTES: usize = u16::MAX as usize;

/// Codec suggested by the program-stream header alone.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PsCodec {
    /// MPEG audio stream; the decoder must still verify the actual bitstream.
    MpegAudio,
    /// The video payload needs probing to distinguish MPEG-1, MPEG-2 and other video codecs.
    VideoNeedsProbe,
    /// AC-3 (an EVOB substream may instead contain E-AC-3).
    Ac3,
    /// DTS.
    Dts,
    /// DVD PCM audio.
    PcmDvd,
    /// Meridian Lossless Packing audio.
    Mlp,
    /// TrueHD audio.
    TrueHd,
    /// DVD bitmap subtitle.
    DvdSubtitle,
    /// A recognized PCI or DSI DVD navigation packet.
    DvdNav,
    /// VC-1 video selected by a PES extension.
    Vc1,
    /// Other or unrecognized private substream.
    Unknown,
}

/// A program-stream PES packet header and its bounded payload.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PsPes {
    /// FFmpeg-style stream id: 0x1e0 for video, 0x1c0 for MPEG audio, or private substream id.
    pub stream_id: u16,
    /// Presentation timestamp, in units of 1/90000 seconds.
    pub pts: Option<u64>,
    /// Decode timestamp, in units of 1/90000 seconds.
    pub dts: Option<u64>,
    /// Start of the PES start code in the input.
    pub packet_offset: usize,
    /// Start of the elementary-stream payload in the input.
    pub payload_offset: usize,
    /// Number of payload bytes present in this PES packet.
    pub payload_len: usize,
    /// Position at which to resume scanning.
    pub next_offset: usize,
    /// Header-only codec indication, which may require payload probing.
    pub codec: PsCodec,
}

fn bad(offset: usize, reason: &'static str) -> Error {
    Error::Malformed(Malformed::new(u64::try_from(offset).unwrap_or(u64::MAX), reason))
}
fn byte(data: &[u8], p: usize) -> Result<u8> {
    data.get(p).copied().ok_or_else(|| bad(p, "truncated program stream"))
}
fn be16(data: &[u8], p: usize) -> Result<usize> {
    let a = byte(data, p)?;
    let b = byte(data, p.checked_add(1).ok_or_else(|| bad(p, "offset overflow"))?)?;
    Ok(usize::from(u16::from_be_bytes([a, b])))
}
fn advance(p: usize, n: usize, end: usize) -> Result<usize> {
    p.checked_add(n)
        .filter(|v| *v <= end)
        .ok_or_else(|| bad(p, "truncated header"))
}
fn timestamp(data: &[u8], pos: usize, end: usize) -> Result<u64> {
    advance(pos, 5, end)?;
    let a = byte(data, pos)?;
    let b = byte(data, pos + 1)?;
    let c = byte(data, pos + 2)?;
    let d = byte(data, pos + 3)?;
    let e = byte(data, pos + 4)?;
    // ff_parse_pes_pts ignores the marker bits when reconstructing the timestamp.
    Ok((u64::from((a >> 1) & 7) << 30)
        | (u64::from(u16::from_be_bytes([b, c]) >> 1) << 15)
        | u64::from(u16::from_be_bytes([d, e]) >> 1))
}

/// Scan from `offset` for the next bounded PES packet, skipping pack/system and padding headers.
///
/// No payload codec probing or program stream map interpretation is performed.
pub fn next_pes(data: &[u8], offset: usize) -> Result<Option<PsPes>> {
    scan_pes(data, offset, false)
}

/// The probe refuses stream maps and unmodeled private/system data, since either can change the stream list.
pub(crate) fn probe_pes(data: &[u8], offset: usize) -> Result<Option<PsPes>> {
    scan_pes(data, offset, true)
}

/// `mpeg.c:284–318`, layouts and plausibility checks for DVD navigation private stream packets.
fn is_dvd_nav(data: &[u8]) -> bool {
    let (layout, pts_ok) = match (data.len(), data.first()) {
        (980, Some(0)) => (0x19, data.get(0x0d..0x11) <= data.get(0x11..0x15)),
        (1018, Some(1)) => (0x1d, true),
        _ => return false,
    };
    if !pts_ok || data.windows(6).any(|bytes| bytes == b"Sofdec") {
        return false;
    }
    let Some(time) = data.get(layout..layout + 3) else {
        return false;
    };
    time.iter()
        .zip([23, 59, 59])
        .all(|(&bcd, limit)| (bcd & 0x0f) < 10 && (bcd >> 4) * 10 + (bcd & 0x0f) <= limit)
}

fn is_supported_system_header(data: &[u8]) -> bool {
    let Some(entries) = data.get(6..) else {
        return false;
    };
    entries.chunks_exact(3).remainder().is_empty()
        && entries
            .chunks_exact(3)
            .all(|entry| matches!(entry, [id, scale, _] if id & 0x80 != 0 && scale & 0xc0 == 0xc0))
}

fn scan_pes(data: &[u8], offset: usize, probe: bool) -> Result<Option<PsPes>> {
    if offset > data.len() {
        return Err(bad(offset, "offset outside input"));
    }
    let limit = offset.saturating_add(MAX_SYNC_BYTES).min(data.len());
    let mut pos = offset;
    while pos.checked_add(4).is_some_and(|p| p <= limit) {
        if data.get(pos..pos + 3) != Some(&[0, 0, 1]) {
            pos += 1;
            continue;
        }
        let code = byte(data, pos + 3)?;
        let base = pos + 4;
        match code {
            0xba => {
                let first = byte(data, base)?;
                let n = if first & 0xc0 == 0x40 {
                    let fixed_end = advance(base, 10, data.len())?;
                    let stuffing = usize::from(byte(data, fixed_end - 1)? & 7);
                    10usize
                        .checked_add(stuffing)
                        .ok_or_else(|| bad(pos, "pack length overflow"))?
                } else if first & 0xf0 == 0x20 {
                    8
                } else {
                    return Err(bad(base, "invalid pack header"));
                };
                pos = advance(base, n, data.len())?;
                continue;
            }
            0xbb | 0xbc | 0xbe | 0xbf => {
                let len = be16(data, base)?;
                let start = advance(base, 2, data.len())?;
                let end = advance(start, len, data.len())?;
                if probe {
                    let payload = data
                        .get(start..end)
                        .ok_or_else(|| bad(start, "truncated system payload"))?;
                    match code {
                        0xbc => return Err(Error::Unsupported("MPEG-PS program stream map")),
                        0xbb if !is_supported_system_header(payload) => {
                            return Err(Error::Unsupported("unrecognized MPEG-PS system header"));
                        }
                        0xbf if is_dvd_nav(payload) => {
                            return Ok(Some(PsPes {
                                stream_id: 0x1bf,
                                pts: None,
                                dts: None,
                                packet_offset: pos,
                                payload_offset: start,
                                payload_len: len,
                                next_offset: end,
                                codec: PsCodec::DvdNav,
                            }));
                        }
                        0xbf => return Err(Error::Unsupported("unrecognized MPEG-PS private stream 2")),
                        _ => {}
                    }
                }
                pos = end;
                continue;
            }
            0xb9 => return Ok(None),
            0xbd | 0xc0..=0xef | 0xfd => (),
            _ => {
                pos += 4;
                continue;
            }
        }
        let length = be16(data, base)?;
        if length == 0 || length > MAX_PES_BYTES {
            return Err(bad(base, "invalid PES length"));
        }
        let start = advance(base, 2, data.len())?;
        let end = advance(start, length, data.len())?;
        let mut p = start;
        let mut c = byte(data, p)?;
        p = advance(p, 1, end)?;
        while c == 0xff {
            c = byte(data, p)?;
            p = advance(p, 1, end)?;
        }
        if c & 0xc0 == 0x40 {
            p = advance(p, 1, end)?;
            c = byte(data, p)?;
            p = advance(p, 1, end)?;
        }
        let mut pts = None;
        let mut dts = None;
        let mut stream_id = 0x100u16 | u16::from(code);
        if c & 0xe0 == 0x20 {
            let t = timestamp(data, p - 1, end)?;
            p = advance(p, 4, end)?;
            pts = Some(t);
            dts = Some(t);
            if c & 0x10 != 0 {
                dts = Some(timestamp(data, p, end)?);
                p = advance(p, 5, end)?;
            }
        } else if c & 0xc0 == 0x80 {
            let flags = byte(data, p)?;
            let header_len = usize::from(byte(data, p + 1)?);
            p = advance(p, 2, end)?;
            let header_end = advance(p, header_len, end)?;
            if flags & 0x80 != 0 {
                let t = timestamp(data, p, header_end)?;
                p = advance(p, 5, header_end)?;
                pts = Some(t);
                dts = Some(t);
                if flags & 0x40 != 0 {
                    dts = Some(timestamp(data, p, header_end)?);
                    p = advance(p, 5, header_end)?;
                }
            }
            if flags & 1 != 0 && p < header_end {
                let ext = byte(data, p)?;
                p = advance(p, 1, header_end)?;
                let mut skip = usize::from((ext >> 4) & 0x0b);
                skip += skip & 9;
                if ext & 0x40 != 0 || skip > header_end - p {
                    skip = 0;
                }
                p = advance(p, skip, header_end)?;
                if ext & 0x41 == 1 && p < header_end {
                    let ext_len = byte(data, p)?;
                    p = advance(p, 1, header_end)?;
                    if ext_len & 0x7f != 0 && p < header_end {
                        let id = byte(data, p)?;
                        if id & 0x80 == 0 {
                            stream_id = (u16::from(code) << 8) | u16::from(id);
                        }
                    }
                }
            }
            p = header_end;
        } else if c != 0x0f {
            return Err(bad(p - 1, "invalid PES header"));
        }
        let mut raw_ac3 = false;
        if code == 0xbd {
            if p >= end {
                return Err(bad(p, "missing private substream id"));
            }
            let sub = byte(data, p)?;
            if sub == 0x0b && p.checked_add(2).is_some_and(|v| v <= end) && data.get(p + 1) == Some(&0x77) {
                stream_id = 0x80;
                raw_ac3 = true;
            } else {
                stream_id = u16::from(sub);
                p = advance(p, 1, end)?;
            }
        }
        let codec = match stream_id {
            0x1c0..=0x1df => PsCodec::MpegAudio,
            0x1e0..=0x1ef => PsCodec::VideoNeedsProbe,
            0x80..=0x87 | 0xc0..=0xcf => PsCodec::Ac3,
            0x88..=0x8f | 0x98..=0x9f => PsCodec::Dts,
            0xa0..=0xaf => {
                let probe = advance(p, 6, end)?;
                if byte(data, probe - 1)? == 0x80 {
                    PsCodec::PcmDvd
                } else {
                    PsCodec::Mlp
                }
            }
            0xb0..=0xbf => PsCodec::TrueHd,
            0x20..=0x3f => PsCodec::DvdSubtitle,
            0xfd55..=0xfd5f => PsCodec::Vc1,
            _ => PsCodec::Unknown,
        };
        if !raw_ac3 && (0x80..=0xcf).contains(&stream_id) {
            p = advance(p, if (0xb0..=0xbf).contains(&stream_id) { 4 } else { 3 }, end)?;
            if codec == PsCodec::Mlp {
                p = advance(p, 6, end)?;
            }
        }
        return Ok(Some(PsPes {
            stream_id,
            pts,
            dts,
            packet_offset: pos,
            payload_offset: p,
            payload_len: end - p,
            next_offset: end,
            codec,
        }));
    }
    if limit < data.len() {
        Err(bad(limit, "start code scan limit"))
    } else {
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use proptest::prelude::*;

    fn first_streams(data: &[u8]) -> Result<(PsPes, PsPes)> {
        let mut cursor = 0;
        let mut video = None;
        let mut audio = None;
        while let Some(packet) = next_pes(data, cursor)? {
            if packet.stream_id == 0x1e0 && video.is_none() {
                video = Some(packet);
            }
            if matches!(packet.stream_id, 0x80 | 0x1c0) && audio.is_none() {
                audio = Some(packet);
            }
            if video.is_some() && audio.is_some() {
                break;
            }
            assert!(packet.next_offset > cursor);
            cursor = packet.next_offset;
        }
        Ok((
            video.ok_or_else(|| bad(cursor, "no video"))?,
            audio.ok_or_else(|| bad(cursor, "no audio"))?,
        ))
    }

    #[test]
    fn reference_vob_streams_and_pts() -> Result<()> {
        let (video, audio) = first_streams(include_bytes!("../tests/fixtures/ps/test.vob"))?;
        assert_eq!(
            (video.stream_id, video.codec, video.pts, video.dts),
            (0x1e0, PsCodec::VideoNeedsProbe, Some(48600), Some(45000))
        );
        assert_eq!(
            (audio.stream_id, audio.codec, audio.pts, audio.dts),
            (0x80, PsCodec::Ac3, Some(48120), Some(48120))
        );
        Ok(())
    }

    #[test]
    fn reference_mpeg_streams_and_pts() -> Result<()> {
        let (video, audio) = first_streams(include_bytes!("../tests/fixtures/ps/test.mpg"))?;
        assert_eq!(
            (video.stream_id, video.codec, video.pts, video.dts),
            (0x1e0, PsCodec::VideoNeedsProbe, Some(48600), Some(45000))
        );
        assert_eq!(
            (audio.stream_id, audio.codec, audio.pts, audio.dts),
            (0x1c0, PsCodec::MpegAudio, Some(47618), Some(47618))
        );
        Ok(())
    }

    #[test]
    fn malformed_headers_and_mutations_are_bounded() {
        let pes = [0, 0, 1, 0xc0, 0, 8, 0x80, 0x80, 5, 0x21, 0, 1, 0, 1];
        for n in 4..pes.len() {
            assert!(next_pes(&pes[..n], 0).is_err());
        }
        for index in 0..pes.len() {
            let mut changed = pes;
            changed[index] ^= 0xff;
            let _ = next_pes(&changed, 0);
        }
        assert!(next_pes(&pes, pes.len() + 1).is_err());
        // Bytes from a subsequent packet cannot supply a missing private stream id.
        let missing = [0, 0, 1, 0xbd, 0, 3, 0x80, 0, 0, 0x0b, 0x77];
        assert!(next_pes(&missing, 0).is_err());
    }
    #[test]
    fn private_stream_ids_and_extended_video() -> Result<()> {
        for (id, codec) in [
            (0x80, PsCodec::Ac3),
            (0x88, PsCodec::Dts),
            (0x98, PsCodec::Dts),
            (0x20, PsCodec::DvdSubtitle),
            (0xb0, PsCodec::TrueHd),
        ] {
            let packet = [0, 0, 1, 0xbd, 0, 8, 0x80, 0, 0, id, 0, 0, 0, 0];
            let parsed = next_pes(&packet, 0)?.ok_or_else(|| bad(0, "missing packet"))?;
            assert_eq!((parsed.stream_id, parsed.codec), (u16::from(id), codec));
        }
        let pcm = [0, 0, 1, 0xbd, 0, 10, 0x80, 0, 0, 0xa0, 0, 0, 0, 0, 0, 0x80];
        let parsed = next_pes(&pcm, 0)?.ok_or_else(|| bad(0, "missing PCM"))?;
        assert_eq!(parsed.codec, PsCodec::PcmDvd);
        let vc1 = [0, 0, 1, 0xfd, 0, 6, 0x80, 1, 3, 1, 0x81, 0x55];
        let parsed = next_pes(&vc1, 0)?.ok_or_else(|| bad(0, "missing VC1"))?;
        assert_eq!((parsed.stream_id, parsed.codec), (0xfd55, PsCodec::Vc1));
        Ok(())
    }
    proptest! {
        #[test]
        fn random_bytes_do_not_panic(data in proptest::collection::vec(any::<u8>(), 0..1024), offset in 0usize..1100) {
            let _ = next_pes(&data, offset);
        }
    }
}
