// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! MP4 details the common probe model does not hold: edit lists (`elst`) and the codec configuration record of the
//! first sample entry (`avcC`, `hvcC`, `av1C`, `vpcC`, `esds`) with the profile and pixel format FFmpeg reports for it.
//! Profile and pixel format names follow `libavcodec/profiles.c` and the pixel format list of `libavutil`; both are
//! read from the configuration record, not from the bitstream (a missing record gives `None`, never a guess).
//! Every size is checked against what remains, loops advance on every iteration and nothing here recurses.

use crate::alac_config::AlacConfig;
use crate::codec_config::{VideoConfig, aac_profile, parse_av1, parse_avc, parse_hevc, parse_vp9};
use crate::flac_streaminfo::FlacStreamInfo;
use crate::limits::MAX_INDEX_ENTRIES;
use crate::malformed::{Malformed, Result};
use crate::probe::{Payload, StreamKind};

/// Child boxes read inside one sample entry; real files have fewer than ten.
const MAX_SAMPLE_ENTRY_CHILDREN: usize = 64;
/// A `dfLa` payload FFmpeg turns into 34 bytes of extradata: version and flags, one block header, one STREAMINFO.
const DFLA_PAYLOAD_BYTES: usize = 42;
/// Where the STREAMINFO starts in a `dfLa` payload.
const DFLA_STREAMINFO_AT: usize = 8;
/// Nested descriptors read in an `esds` box (ES, DecoderConfig, DecoderSpecificInfo, SLConfig): more means a loop.
const MAX_DESCRIPTORS: usize = 16;

/// One entry of an edit list.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct EditEntry {
    /// Length of the edit in movie time scale units.
    pub segment_duration: u64,
    /// Start in the media in media time scale units; `-1` is an empty edit (a delay).
    pub media_time: i64,
    /// Playback rate as 16.16 fixed point (`0x10000` is 1.0).
    pub media_rate: u32,
}

/// Parses the payload of an `elst` box (versions 0 and 1).
pub fn parse_edit_list(data: &[u8], offset: u64) -> Result<Vec<EditEntry>> {
    let bad = Malformed::new(offset, "truncated elst");
    let mut p = Payload::new(data);
    let version = p.u32().ok_or(bad)? >> 24;
    if version > 1 {
        return Err(Malformed::new(offset, "unsupported elst version").into());
    }
    let count = u64::from(p.u32().ok_or(bad)?);
    let entry_size: u64 = if version == 1 { 20 } else { 12 };
    if count > MAX_INDEX_ENTRIES || count.checked_mul(entry_size).is_none_or(|n| n > p.remaining() as u64) {
        return Err(Malformed::new(offset, "elst entry count does not fit the box").into());
    }
    let mut entries = Vec::with_capacity(count as usize);
    for _ in 0..count {
        let (segment_duration, media_time) = if version == 1 {
            (p.u64().ok_or(bad)?, p.u64().ok_or(bad)? as i64)
        } else {
            (u64::from(p.u32().ok_or(bad)?), i64::from(p.u32().ok_or(bad)? as i32))
        };
        entries.push(EditEntry {
            segment_duration,
            media_time,
            media_rate: p.u32().ok_or(bad)?,
        });
    }
    Ok(entries)
}

/// What the first sample entry of a track says about the codec.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct CodecConfig {
    /// The payload of the configuration box (`avcC`, `hvcC`, `av1C`, `vpcC`, `esds`), empty when there is none.
    pub config: Vec<u8>,
    /// The profile name `ffprobe` prints (`High`, `Main 10`, `LC`).
    pub profile: Option<&'static str>,
    /// The pixel format name (`yuv420p`, `yuv420p10le`) of a video track.
    pub pix_fmt: Option<&'static str>,
    /// ffprobe's `level` (H.264, HEVC and AV1 records).
    pub level: Option<i32>,
    /// H.264's `bits_per_raw_sample`.
    pub bits_per_raw_sample: Option<u32>,
    /// H.264's NAL length prefix size.
    pub nal_length_size: Option<u32>,
    /// MPEG audio / AAC object type indication from `esds` (0x40 for AAC, 0x6B/0x69 for MP3).
    pub object_type: Option<u8>,
    /// FLAC's STREAMINFO from a `dfLa` box that holds exactly that one block (T78).
    pub flac: Option<FlacStreamInfo>,
    /// ALAC's cookie from an `alac` box (T78).
    pub alac: Option<AlacConfig>,
}

/// The child boxes of the first sample entry of an `stsd` payload (after the entry's fixed fields), `None` for a track
/// without a supported sample entry layout.
fn entry_children(stsd: &[u8], offset: u64, kind: StreamKind) -> Result<Option<&[u8]>> {
    let bad = Malformed::new(offset, "truncated sample entry");
    let mut p = Payload::new(stsd);
    p.skip(8).ok_or(bad)?; // version/flags, entry count
    let size = p.u32().ok_or(bad)? as usize;
    p.skip(4).ok_or(bad)?; // format
    let body = p.remaining();
    if size < 16 || size - 8 > body {
        return Err(bad.into());
    }
    let entry = stsd.get(16..8 + size).ok_or(bad)?; // after size and format; `size` counts them
    // Bytes before the child boxes: video 78, audio 28 (+16 for QuickTime sound version 1, +36 for version 2).
    let fixed = match kind {
        StreamKind::Video => 78,
        StreamKind::Audio => {
            let version = entry
                .get(8..10)
                .and_then(|v| <[u8; 2]>::try_from(v).ok())
                .map_or(0, u16::from_be_bytes);
            28 + match version {
                1 => 16,
                2 => 36,
                _ => 0,
            }
        }
        StreamKind::Subtitle if stsd.get(12..16) == Some(b"mp4s") => 8,
        _ => return Ok(None),
    };
    Ok(Some(entry.get(fixed..).ok_or(bad)?))
}

/// The four-character codes of the child boxes of the first sample entry (`avcC`, `pasp`, `colr`, `dvcC`, ...), at
/// most `MAX_SAMPLE_ENTRY_CHILDREN`; empty when the sample entry has no supported child layout. A child that does not fit ends
/// the list (the codec configuration reader reports it).
pub fn sample_entry_boxes(stsd: &[u8], offset: u64, kind: StreamKind) -> Result<Vec<[u8; 4]>> {
    let Some(children) = entry_children(stsd, offset, kind)? else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    let mut at = 0usize;
    for _ in 0..MAX_SAMPLE_ENTRY_CHILDREN {
        let Some(head) = children
            .get(at..at.saturating_add(8))
            .and_then(|h| <[u8; 8]>::try_from(h).ok())
        else {
            break;
        };
        let size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if size < 8 {
            break;
        }
        out.push([head[4], head[5], head[6], head[7]]);
        at = at.saturating_add(size);
    }
    Ok(out)
}

/// Reads side data child boxes (`dvcC`, `dvvC`, `dvwC`, `mdcv`, `SmDm`, `clli`, `CoLL`) from a sample entry.
/// Returns `Ok(Some(list))` with parsed side data, or `Ok(None)` if an entry side data box is malformed
/// or unsupported.
pub fn hdr_side_data(stsd: &[u8], offset: u64, kind: StreamKind) -> Result<Option<Vec<crate::probe::SideData>>> {
    let bad = Malformed::new(offset, "truncated sample entry");
    let Some(children) = entry_children(stsd, offset, kind)? else {
        return Ok(Some(Vec::new()));
    };
    let mut dovi: Option<crate::dovi_config::DoviConfig> = None;
    let mut mastering: Option<crate::probe::MasteringDisplayMetadata> = None;
    let mut light: Option<crate::probe::ContentLightLevelMetadata> = None;
    let mut at = 0usize;
    for _ in 0..MAX_SAMPLE_ENTRY_CHILDREN {
        let Some(head) = children
            .get(at..at.saturating_add(8))
            .and_then(|h| <[u8; 8]>::try_from(h).ok())
        else {
            break;
        };
        let child_size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if child_size < 8 {
            return Err(Malformed::new(offset, "sample entry child box smaller than its header").into());
        }
        let payload = children
            .get(at + 8..at.checked_add(child_size).ok_or(bad)?)
            .ok_or(Malformed::new(
                offset,
                "sample entry child box past the end of the entry",
            ))?;
        let fourcc = [head[4], head[5], head[6], head[7]];
        match &fourcc {
            b"dvcC" | b"dvvC" | b"dvwC" if dovi.is_none() => {
                let Ok(parsed) = crate::dovi_config::parse_dovi_config(payload) else {
                    return Ok(None);
                };
                dovi = Some(parsed);
            }
            b"mdcv" | b"SmDm" if mastering.is_none() => {
                let Ok(parsed) = crate::mp4::hdr_boxes::parse_hdr_box(fourcc, payload) else {
                    return Ok(None);
                };
                match parsed {
                    crate::mp4::hdr_boxes::HdrBox::Mdcv(m) | crate::mp4::hdr_boxes::HdrBox::SmDm(m) => {
                        mastering = Some(crate::probe::MasteringDisplayMetadata {
                            primaries: m.primaries,
                            white_point: m.white_point,
                            min_luminance: m.min_luminance,
                            max_luminance: m.max_luminance,
                            chroma_denominator: m.chroma_denominator,
                            min_luminance_denominator: m.min_luminance_denominator,
                            max_luminance_denominator: m.max_luminance_denominator,
                        });
                    }
                    _ => {}
                }
            }
            b"clli" | b"CoLL" if light.is_none() => {
                let Ok(parsed) = crate::mp4::hdr_boxes::parse_hdr_box(fourcc, payload) else {
                    return Ok(None);
                };
                match parsed {
                    crate::mp4::hdr_boxes::HdrBox::Clli(c) | crate::mp4::hdr_boxes::HdrBox::CoLl(c) => {
                        light = Some(crate::probe::ContentLightLevelMetadata {
                            max_content: u64::from(c.max_cll),
                            max_average: u64::from(c.max_fall),
                        });
                    }
                    _ => {}
                }
            }
            _ => {}
        }
        at = at.saturating_add(child_size);
    }
    let mut out = Vec::new();
    if let Some(d) = dovi {
        out.push(crate::probe::SideData::DoviConfiguration(d));
    }
    if let Some(m) = mastering {
        out.push(crate::probe::SideData::MasteringDisplay(m));
    }
    if let Some(l) = light {
        out.push(crate::probe::SideData::ContentLightLevel(l));
    }
    Ok(Some(out))
}

/// Reads the channel layout from an audio sample entry's `chan` box (or inside `wave`), if present.
/// Returns `Ok(Some(layout))` when parsed, `Ok(None)` when no `chan` box is present,
/// or `Err(...)` if a `chan` box is malformed or unsupported.
pub fn chan_layout(
    stsd: &[u8],
    offset: u64,
    declared_channels: Option<u8>,
) -> Result<Option<crate::mp4::chan::ChannelLayout>> {
    let Some(children) = entry_children(stsd, offset, StreamKind::Audio)? else {
        return Ok(None);
    };
    let chan_payload = child_payload(children, b"chan").or_else(|| {
        let wave = child_payload(children, b"wave")?;
        child_payload(wave, b"chan")
    });
    let Some(payload) = chan_payload else {
        return Ok(None);
    };
    crate::mp4::chan::parse_chan_box(payload, declared_channels).map(Some)
}

/// Whether the first audio sample entry has a `wave` box with an `enda` that says little-endian (`mov_read_enda`).
pub fn enda_little_endian(stsd: &[u8], offset: u64) -> Result<bool> {
    let Some(children) = entry_children(stsd, offset, StreamKind::Audio)? else {
        return Ok(false);
    };
    let enda = child_payload(children, b"wave").and_then(|wave| child_payload(wave, b"enda"));
    Ok(enda.and_then(|p| p.get(..2)).is_some_and(|b| b.get(1) == Some(&1)))
}

/// Reads the codec configuration of the first entry of an `stsd` payload.
pub fn codec_config(stsd: &[u8], offset: u64, kind: StreamKind) -> Result<CodecConfig> {
    let bad = Malformed::new(offset, "truncated sample entry");
    let Some(children) = entry_children(stsd, offset, kind)? else {
        return Ok(CodecConfig::default());
    };
    let mut at = 0usize;
    for _ in 0..MAX_SAMPLE_ENTRY_CHILDREN {
        let Some(head) = children.get(at..at + 8).and_then(|h| <[u8; 8]>::try_from(h).ok()) else {
            break;
        };
        let child_size = u32::from_be_bytes([head[0], head[1], head[2], head[3]]) as usize;
        if child_size < 8 {
            return Err(Malformed::new(offset, "sample entry child box smaller than its header").into());
        }
        let payload = children
            .get(at + 8..at.checked_add(child_size).ok_or(bad)?)
            .ok_or(Malformed::new(
                offset,
                "sample entry child box past the end of the entry",
            ))?;
        let mut fourcc = [head[4], head[5], head[6], head[7]];
        let mut payload = payload;
        // QuickTime sound (version 1) wraps `esds` in a `wave` box: look one level inside it.
        if &fourcc == b"wave" {
            if let Some(esds) = child_payload(payload, b"esds") {
                (fourcc, payload) = (*b"esds", esds);
            }
        }
        // Opus: the extradata FFmpeg's demuxer builds from `dOps` is an `OpusHead`.
        if &fourcc == b"dOps" {
            if let Some(head) = opus_head(payload) {
                return Ok(CodecConfig {
                    config: head,
                    ..CodecConfig::default()
                });
            }
        }
        // FLAC and ALAC (T78): FFmpeg's extradata is the STREAMINFO (34 bytes) and the whole `alac` atom (36 bytes).
        if &fourcc == b"dfLa" {
            let flac = (payload.len() == DFLA_PAYLOAD_BYTES)
                .then(|| crate::mp4::dfla::parse(payload).ok())
                .flatten();
            return Ok(CodecConfig {
                config: payload.get(DFLA_STREAMINFO_AT..).unwrap_or_default().to_vec(),
                flac,
                ..CodecConfig::default()
            });
        }
        if &fourcc == b"alac" {
            // A full box: version and flags (zero), then the 24-byte cookie.
            let alac = payload
                .split_first_chunk::<4>()
                .filter(|(head, _)| **head == [0; 4])
                .and_then(|(_, cookie)| crate::alac_config::parse(cookie).ok());
            return Ok(CodecConfig {
                config: payload.to_vec(),
                alac,
                ..CodecConfig::default()
            });
        }
        let (config, object_type) = match &fourcc {
            b"avcC" => (parse_avc(payload), None),
            b"hvcC" => (parse_hevc(payload), None),
            b"av1C" => (parse_av1(payload), None),
            b"vpcC" => (parse_vp9(payload), None),
            b"esds" => {
                let (profile, object_type) = esds_config(payload).unwrap_or((None, None));
                (
                    Some(VideoConfig {
                        profile,
                        ..VideoConfig::default()
                    }),
                    object_type,
                )
            }
            _ => (None, None),
        };
        if let Some(found) = config {
            // FFmpeg's extradata: the whole configuration record, but for `esds` only its decoder specific info
            // (MPEG-1/2 Audio 0x69/0x6B has none).
            let config = if &fourcc == b"esds" {
                if matches!(object_type, Some(0x69 | 0x6B)) {
                    Vec::new()
                } else {
                    aac_decoder_specific_info(payload).unwrap_or_default().to_vec()
                }
            } else {
                payload.to_vec()
            };
            return Ok(CodecConfig {
                config,
                profile: found.profile,
                pix_fmt: found.pix_fmt,
                level: found.level,
                bits_per_raw_sample: found.bits_per_raw_sample,
                nal_length_size: found.nal_length_size,
                object_type,
                flac: None,
                alac: None,
            });
        }
        at += child_size;
    }
    Ok(CodecConfig::default())
}

/// The `OpusHead` the demuxer makes of a `dOps` payload (`mov_read_dops`): the magic and version 1, then the payload
/// after its own version byte, with the pre-skip, input rate and gain swapped to little-endian.
fn opus_head(dops: &[u8]) -> Option<Vec<u8>> {
    if dops.len() < 11 || dops.first() != Some(&0) {
        return None;
    }
    let mut head = b"OpusHead\x01".to_vec();
    head.extend_from_slice(dops.get(1..)?);
    head.get_mut(10..12)?.reverse();
    head.get_mut(12..16)?.reverse();
    head.get_mut(16..18)?.reverse();
    Some(head)
}

/// What the `dac3` (AC-3) or `dec3` (E-AC-3) box of the first audio sample entry says: the audio service type FFmpeg
/// prints as side data (`mov_read_dac3`, `mov_read_dec3`) and the channel mode the demuxer takes the layout from.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Ac3Config {
    /// `bsmod`, with 7 on a stream of more than one channel read as 8 (karaoke), as the demuxer does.
    pub service_type: u32,
    /// `acmod`: the audio coding mode.
    pub channel_mode: u32,
    /// `lfeon`: the low-frequency channel is present.
    pub lfe: bool,
}

/// Reads the `dac3` or `dec3` box (`eac3`) of the first entry of an `stsd` payload. `None` when the entry has no such box
/// or it is too short; the E-AC-3 box is read from its first independent substream only, as the demuxer does.
pub fn ac3_config(stsd: &[u8], offset: u64, eac3: bool) -> Result<Option<Ac3Config>> {
    let Some(children) = entry_children(stsd, offset, StreamKind::Audio)? else {
        return Ok(None);
    };
    let fourcc = if eac3 { b"dec3" } else { b"dac3" };
    // A QuickTime sound entry of version 1 keeps it inside `wave` (`mov_read_wave` reads that box's children, VID-05).
    let Some(payload) = child_payload(children, fourcc)
        .or_else(|| child_payload(children, b"wave").and_then(|wave| child_payload(wave, fourcc)))
    else {
        return Ok(None);
    };
    // `dac3`: three bytes (fscod 2, bsid 5, bsmod 3, acmod 3, lfeon 1, ...); `dec3`: a 16-bit data rate and substream
    // count, then fscod 2, bsid 5, reserved 1, asvc 1, bsmod 3, acmod 3, lfeon 1.
    let (bsmod, acmod, lfe) = if eac3 {
        let info = payload
            .get(2..5)
            .and_then(|b| <[u8; 3]>::try_from(b).ok())
            .map(|[a, b, c]| u32::from_be_bytes([0, a, b, c]));
        let Some(info) = info else { return Ok(None) };
        ((info >> 12) & 0x1f, (info >> 9) & 7, (info >> 8) & 1)
    } else {
        let info = payload
            .get(..3)
            .and_then(|b| <[u8; 3]>::try_from(b).ok())
            .map(|[a, b, c]| u32::from_be_bytes([0, a, b, c]));
        let Some(info) = info else { return Ok(None) };
        ((info >> 14) & 7, (info >> 11) & 7, (info >> 10) & 1)
    };
    // Channels: the audio coding mode's count plus the LFE; a mono-or-less layout keeps `bsmod` 7 as it is.
    let channels = [2u32, 1, 2, 3, 3, 4, 4, 5].get(acmod as usize).copied().unwrap_or(0) + lfe;
    let service_type = if channels > 1 && bsmod == 7 { 8 } else { bsmod };
    Ok(Some(Ac3Config {
        service_type,
        channel_mode: acmod,
        lfe: lfe == 1,
    }))
}

/// The payload of the first direct child box `fourcc` in `data` (a run of boxes); at most
/// `MAX_SAMPLE_ENTRY_CHILDREN` boxes are looked at.
fn child_payload<'a>(data: &'a [u8], fourcc: &[u8; 4]) -> Option<&'a [u8]> {
    let mut at = 0usize;
    for _ in 0..MAX_SAMPLE_ENTRY_CHILDREN {
        let head: [u8; 8] = data.get(at..at.checked_add(8)?)?.try_into().ok()?;
        let size = usize::try_from(u32::from_be_bytes([head[0], head[1], head[2], head[3]])).ok()?;
        if size < 8 {
            return None;
        }
        let end = at.checked_add(size)?;
        if head.get(4..8) == Some(fourcc.as_slice()) {
            return data.get(at + 8..end);
        }
        at = end;
    }
    None
}

/// Reads an MPEG-4 descriptor length: 7 bits per byte, up to four bytes.
fn descriptor_length(p: &mut Payload) -> Option<usize> {
    let mut length = 0usize;
    for _ in 0..4 {
        let byte = p.u8()?;
        length = (length << 7) | usize::from(byte & 0x7F);
        if byte & 0x80 == 0 {
            return Some(length);
        }
    }
    None
}

/// The decoder specific info of an `esds` payload (descriptor tag 5 inside the decoder config descriptor, tag 4,
/// inside the ES descriptor, tag 3): the bytes FFmpeg keeps as the AAC extradata (`AudioSpecificConfig`).
fn aac_decoder_specific_info(data: &[u8]) -> Option<&[u8]> {
    let mut p = Payload::new(data.get(4..)?); // version and flags
    for _ in 0..MAX_DESCRIPTORS {
        let tag = p.u8()?;
        let length = descriptor_length(&mut p)?;
        match tag {
            // The ES descriptor: its fixed fields, then the nested descriptors follow in the same byte run.
            0x03 => {
                p.skip(2)?;
                let flags = p.u8()?;
                if flags & 0x80 != 0 {
                    p.skip(2)?;
                }
                if flags & 0x40 != 0 {
                    let url = usize::from(p.u8()?);
                    p.skip(url)?;
                }
                if flags & 0x20 != 0 {
                    p.skip(2)?;
                }
            }
            0x04 => p.skip(13)?, // object type, stream type, buffer size, max and average bit rate
            0x05 => return p.bytes(length),
            _ => p.skip(length)?,
        }
    }
    None
}

/// `esds`: the AAC profile from the audio object type in the decoder specific info, and the object type indication from
/// the decoder configuration descriptor (0x40 for AAC, 0x6B/0x69 for MP3).
fn esds_config(data: &[u8]) -> Option<(Option<&'static str>, Option<u8>)> {
    let mut p = Payload::new(data.get(4..)?); // version and flags
    let mut object_type_indication = None;
    let mut profile = None;
    for _ in 0..MAX_DESCRIPTORS {
        let Some(tag) = p.u8() else { break };
        let length = descriptor_length(&mut p)?;
        match tag {
            0x03 => {
                p.skip(2)?; // ES_ID
                let flags = p.u8()?;
                if flags & 0x80 != 0 {
                    p.skip(2)?;
                }
                if flags & 0x40 != 0 {
                    let url = usize::from(p.u8()?);
                    p.skip(url)?;
                }
                if flags & 0x20 != 0 {
                    p.skip(2)?;
                }
            }
            0x04 => {
                object_type_indication = Some(p.u8()?);
                p.skip(12)?; // stream type, buffer size, max and average bit rate
            }
            0x05 => {
                if length <= p.remaining() {
                    let first = p.u16()?; // the first 16 bits hold the object type
                    let known = matches!(object_type_indication, Some(0x40 | 0x66..=0x68));
                    if known {
                        profile = aac_profile(first);
                    }
                }
                break;
            }
            _ => p.skip(length)?,
        }
    }
    Some((profile, object_type_indication))
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A video-less `stsd` payload with one audio sample entry holding one child box.
    fn audio_stsd(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
        let child_size = u32::try_from(8 + payload.len()).expect("small");
        let entry_size = 36 + child_size;
        let mut out = vec![0, 0, 0, 0, 0, 0, 0, 1];
        out.extend_from_slice(&entry_size.to_be_bytes());
        out.extend_from_slice(b"ac-3");
        out.extend_from_slice(&[0; 28]);
        out.extend_from_slice(&child_size.to_be_bytes());
        out.extend_from_slice(fourcc);
        out.extend_from_slice(payload);
        out
    }

    #[test]
    fn ac3_config_reads_dac3_service_type_and_layout() {
        // fscod 0, bsid 8, bsmod 5, acmod 7, lfeon 1: bits 00 01000 101 111 1 + padding.
        let info: u32 = (8 << 19) | (5 << 14) | (7 << 11) | (1 << 10);
        let stsd = audio_stsd(b"dac3", &info.to_be_bytes()[1..]);
        let config = ac3_config(&stsd, 0, false).expect("walks").expect("dac3");
        assert_eq!(
            config,
            Ac3Config {
                service_type: 5,
                channel_mode: 7,
                lfe: true
            }
        );
    }

    #[test]
    fn ac3_config_finds_the_dac3_inside_a_quicktime_wave() {
        // A version 1 sound entry (16 more fixed bytes) whose `dac3` sits in `wave` after `frma`, as QuickTime writes it.
        let info: u32 = (8 << 19) | (2 << 11);
        let dac3 = [&[0u8, 0, 0, 11][..], b"dac3", &info.to_be_bytes()[1..]].concat();
        let frma = [&[0u8, 0, 0, 12][..], b"frma", b"ac-3"].concat();
        let wave_size = u32::try_from(8 + frma.len() + dac3.len()).expect("small");
        let wave = [&wave_size.to_be_bytes()[..], b"wave", &frma, &dac3].concat();
        let entry_size = u32::try_from(8 + 28 + 16 + wave.len()).expect("small");
        let mut fixed = [0u8; 44];
        fixed[9] = 1; // sound entry version 1
        let stsd = [
            &[0u8, 0, 0, 0, 0, 0, 0, 1][..],
            &entry_size.to_be_bytes(),
            b"ac-3",
            &fixed,
            &wave,
        ]
        .concat();
        let config = ac3_config(&stsd, 0, false).expect("walks").expect("dac3 in wave");
        assert_eq!((config.channel_mode, config.lfe), (2, false));
    }

    #[test]
    fn ac3_config_reads_a_service_type_of_7_on_several_channels_as_karaoke() {
        let multi: u32 = (7 << 14) | (2 << 11);
        let mono: u32 = (7 << 14) | (1 << 11);
        let karaoke = |info: u32| {
            ac3_config(&audio_stsd(b"dac3", &info.to_be_bytes()[1..]), 0, false)
                .expect("walks")
                .map(|c| c.service_type)
        };
        assert_eq!(karaoke(multi), Some(8));
        assert_eq!(karaoke(mono), Some(7));
    }

    #[test]
    fn ac3_config_reads_dec3_after_the_data_rate() {
        // data rate and substream count (2 bytes), then fscod 2, bsid 5, reserved 1, asvc 1, bsmod 3, acmod 3, lfeon 1.
        let info: u32 = (16 << 19) | (2 << 12) | (2 << 9) | (1 << 8);
        let mut payload = vec![0x06, 0x00];
        payload.extend_from_slice(&info.to_be_bytes()[1..]);
        let config = ac3_config(&audio_stsd(b"dec3", &payload), 0, true)
            .expect("walks")
            .expect("dec3");
        assert_eq!(
            config,
            Ac3Config {
                service_type: 2,
                channel_mode: 2,
                lfe: true
            }
        );
    }

    #[test]
    fn ac3_config_without_the_box_or_with_a_short_one_is_none() {
        assert_eq!(
            ac3_config(&audio_stsd(b"dac3", &[0x10, 0x11]), 0, false).expect("walks"),
            None
        );
        assert_eq!(
            ac3_config(&audio_stsd(b"dec3", &[0, 0, 0x10]), 0, true).expect("walks"),
            None
        );
        assert_eq!(
            ac3_config(&audio_stsd(b"dac3", &[0x10, 0x11, 0]), 0, true).expect("walks"),
            None
        );
        assert_eq!(
            ac3_config(&audio_stsd(b"esds", &[0; 8]), 0, false).expect("walks"),
            None
        );
    }

    #[test]
    fn parse_edit_list_versions_0_and_1_and_hostile_counts() {
        let mut v0 = vec![0, 0, 0, 0, 0, 0, 0, 1];
        v0.extend_from_slice(&1000u32.to_be_bytes());
        v0.extend_from_slice(&(-1i32).to_be_bytes());
        v0.extend_from_slice(&[0, 1, 0, 0]);
        let edits = parse_edit_list(&v0, 0).expect("v0");
        assert_eq!(
            edits,
            [EditEntry {
                segment_duration: 1000,
                media_time: -1,
                media_rate: 0x10000
            }]
        );
        let mut v1 = vec![1, 0, 0, 0, 0, 0, 0, 1];
        v1.extend_from_slice(&5u64.to_be_bytes());
        v1.extend_from_slice(&1024i64.to_be_bytes());
        v1.extend_from_slice(&[0, 1, 0, 0]);
        assert_eq!(parse_edit_list(&v1, 0).expect("v1")[0].media_time, 1024);
        assert!(parse_edit_list(&[0, 0, 0, 0, 0xFF, 0xFF, 0xFF, 0xFF], 0).is_err());
        assert!(parse_edit_list(&[0, 0, 0, 0, 0, 0, 0, 1, 0], 0).is_err());
        assert!(parse_edit_list(&[2, 0, 0, 0, 0, 0, 0, 0], 0).is_err());
        assert!(parse_edit_list(&[0], 0).is_err());
    }

    #[test]
    fn esds_config_reads_the_audio_object_type() {
        // esds: ES_Descriptor(ES_ID, flags 0) > DecoderConfig(0x40, 12 bytes) > DecoderSpecificInfo(0x12 0x10 = LC).
        let mut esds = vec![0, 0, 0, 0, 0x03, 0x19, 0, 1, 0, 0x04, 0x11, 0x40, 0x15];
        esds.extend_from_slice(&[0; 11]); // buffer size, max and average bit rate
        esds.extend_from_slice(&[0x05, 0x02, 0x12, 0x10]);
        assert_eq!(esds_config(&esds), Some((Some("LC"), Some(0x40))));
        let mut other = esds.clone();
        other[11] = 0x6B; // an MPEG-1 audio object type indication: not AAC
        assert_eq!(esds_config(&other), Some((None, Some(0x6B))));
        assert_eq!(esds_config(&[0, 0, 0, 0, 0x03, 0x80]), None);
        assert_eq!(esds_config(&[0, 0]), None);
    }

    #[test]
    fn codec_config_hostile_entries_are_malformed_or_empty() {
        assert!(codec_config(&[0; 4], 0, StreamKind::Video).is_err());
        let mut stsd = vec![0, 0, 0, 0, 0, 0, 0, 1];
        stsd.extend_from_slice(&(16u32).to_be_bytes());
        stsd.extend_from_slice(b"avc1");
        stsd.extend_from_slice(&[0; 8]);
        // The entry is shorter than a video sample entry: no child boxes to read.
        assert!(codec_config(&stsd, 0, StreamKind::Video).is_err());
        assert_eq!(
            codec_config(&stsd, 0, StreamKind::Subtitle).expect("subtitles have none"),
            CodecConfig::default()
        );
        // Declared entry size past the payload.
        let mut big = stsd.clone();
        big[8..12].copy_from_slice(&u32::MAX.to_be_bytes());
        assert!(codec_config(&big, 0, StreamKind::Video).is_err());
    }
}
