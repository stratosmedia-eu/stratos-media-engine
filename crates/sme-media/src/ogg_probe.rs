// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2005  Michael Ahlberg, Måns Rullgård
// Copyright (c) 2012 Nicolas George
// Copyright (C) 2005  Matthieu CASTET
// Copyright (C) 2005  Matthieu CASTET, Alex Beregszaszi
// Copyright (C) 2008  Reimar Döffinger
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the Ogg probe (TAIL-07), 2026-10-30, 2026-11-14.
// Derived from: ffmpeg/libavformat/oggdec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/oggparsevorbis.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/oggparseopus.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/oggparseflac.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/oggparsespeex.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/oggparsetheora.c @ 1041abdc962f

// MIT license notice from oggdec.c, oggparsevorbis.c, oggparsetheora.c, and oggparsespeex.c:
// Permission is hereby granted, free of charge, to any person obtaining a copy of this software and associated
// documentation files (the "Software"), to deal in the Software without restriction, including without limitation
// the rights to use, copy, modify, merge, publish, distribute, sublicense, and/or sell copies of the Software, and
// to permit persons to whom the Software is furnished to do so, subject to the following conditions:
// The above copyright notice and this permission notice shall be included in all copies or substantial portions
// of the Software. THE SOFTWARE IS PROVIDED "AS IS", WITHOUT WARRANTY OF ANY KIND, EXPRESS OR IMPLIED, INCLUDING
// BUT NOT LIMITED TO THE WARRANTIES OF MERCHANTABILITY, FITNESS FOR A PARTICULAR PURPOSE AND NONINFRINGEMENT.
// IN NO EVENT SHALL THE AUTHORS OR COPYRIGHT HOLDERS BE LIABLE FOR ANY CLAIM, DAMAGES OR OTHER LIABILITY, WHETHER
// IN AN ACTION OF CONTRACT, TORT OR OTHERWISE, ARISING FROM, OUT OF OR IN CONNECTION WITH THE SOFTWARE OR THE USE
// OR OTHER DEALINGS IN THE SOFTWARE.

//! The Ogg probe (TAIL-07): what `ogg_read_header`, `ogg_get_length`, and the Vorbis, Opus, FLAC, Speex, and
//! Theora parsers make of an Ogg file with one logical stream.
//!
//! **Served:** a file whose only logical stream is:
//! - Vorbis or Opus (mapping family 0 or 1 with a named layout),
//! - Ogg FLAC (`\x7fFLAC` mapping version 1, 16-bit or 24-bit, 1..=8 channels, sample rate up to 655350 Hz),
//! - Speex (`Speex   ` >= 80 bytes accepted by `speexdec`, `frames_per_packet` in `1..=64`), or
//! - Theora (`\x80theora` version in `0x030100..0x030400`, frame rate in `5..101` fps so `avg_frame_rate` is `0/0`),
//!
//! with every checked page's checksum right, the header packets ending on a page boundary, the first media page
//! starting a packet, and `start_pts == 0`. Duration comes from the last granule in the final 65307 bytes
//! (`ogg_get_length`).
//! **Falls back** ([`Error::Unsupported`] with the reason): legacy `fLaC` Ogg FLAC, Theora outside `5..101` fps or
//! version >= 3.4, Speex rejected by `speexdec`, a second logical stream or a chained one, a bad checksum, comments
//! FFmpeg acts on (chapters, pictures, ReplayGain, R128), a start time other than zero, and any header the walk below
//! cannot follow.

use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::ogg_page::{checksum_ok, parse_page};
use crate::probe::{
    AnalysisNeeded, Container, Disposition, FormatInfo, ProbeResult, Rational, StreamExtra, StreamInfo, StreamKind,
    TimeValue,
};
use crate::source::ByteSource;
use crate::tag_list::TagList;
use crate::vorbis_setup::{VorbisPacketParser, VorbisSetup};
use crate::{frame_rate, ogg_flac, ogg_opus, ogg_speex, opus_head, theora_header, vorbis_comment, vorbis_header};

/// Bytes read from the start: the header pages and the first media page must lie inside (a bigger header is left to ffprobe).
const HEAD_BYTES: u64 = 1 << 20;
/// `MAX_PAGE_SIZE` of oggdec.c: `ogg_get_length` starts scanning this far before the end.
const TAIL_BYTES: u64 = 65_307;
/// Most pages walked before the first media page.
const MAX_HEAD_PAGES: usize = 256;
/// The page header flags.
const FLAG_CONTINUED: u8 = 0x01;
const FLAG_BOS: u8 = 0x02;
const FLAG_EOS: u8 = 0x04;
/// The granule of a page on which no packet ends.
const NO_GRANULE: u64 = u64::MAX;
/// Opus granules count 48 kHz samples.
const OPUS_RATE: u32 = 48_000;
/// Maximum FLAC sample rate FFmpeg serves cleanly.
const FLAC_MAX_RATE: u32 = 655_350;

fn unsupported<T>(reason: &'static str) -> Result<T> {
    Err(Error::Unsupported(reason))
}

/// The codecs this probe reads.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Kind {
    Vorbis,
    Opus,
    Flac,
    Speex,
    Theora,
}

/// One page, checked: version 0 and the right checksum.
struct Page {
    flags: u8,
    granule: u64,
    serial: u32,
    segments: Vec<u8>,
    body: Vec<u8>,
    len: u64,
}

/// Reads the page at `offset`; `None` when there is none there (too short, no capture pattern, a bad checksum, a reserved
/// flag or a version other than 0): FFmpeg drops such a page and goes on looking.
fn page_at(source: &mut dyn ByteSource, offset: u64) -> Result<Option<Page>> {
    let total = source.len();
    if offset.saturating_add(27) > total {
        return Ok(None);
    }
    let mut head = [0u8; 27];
    source.read_exact_at(offset, &mut head)?;
    if head.get(..4) != Some(b"OggS".as_slice()) {
        return Ok(None);
    }
    let segment_count = usize::from(head[26]);
    let mut table = vec![0u8; segment_count];
    if offset + 27 + segment_count as u64 > total {
        return Ok(None);
    }
    source.read_exact_at(offset + 27, &mut table)?;
    let body_len: u64 = table.iter().map(|&s| u64::from(s)).sum();
    let page_len = 27 + segment_count as u64 + body_len;
    if offset.saturating_add(page_len) > total {
        return Ok(None);
    }
    let mut bytes = vec![0u8; usize::try_from(page_len).unwrap_or(0)];
    source.read_exact_at(offset, &mut bytes)?;
    let Ok(page) = parse_page(&bytes) else {
        return Ok(None);
    };
    if !checksum_ok(&bytes) {
        return Ok(None);
    }
    Ok(Some(Page {
        flags: page.header_type,
        granule: page.granule_position,
        serial: page.serial_number,
        segments: page.segments,
        body: page.body.to_vec(),
        len: page_len,
    }))
}

/// The packets that end on `page`, given where each starts: the complete packets of a page that does not continue one.
fn packets_of(page: &Page) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut start = 0usize;
    let mut size = 0usize;
    for &segment in &page.segments {
        size += usize::from(segment);
        if segment < 255 {
            if let Some(packet) = page.body.get(start..start + size) {
                out.push(packet);
            }
            start += size;
            size = 0;
        }
    }
    out
}

/// Codec-specific stream fields beyond common container metadata.
enum CodecSpecific {
    Audio {
        sample_rate: u32,
        channels: u32,
        channel_layout: Option<&'static str>,
        sample_fmt: &'static str,
        initial_padding: u32,
        bits_per_raw_sample: Option<u32>,
    },
    Video {
        width: u32,
        height: u32,
        coded_size: (u32, u32),
        pix_fmt: &'static str,
        sample_aspect_ratio: Option<Rational>,
        display_aspect_ratio: Option<Rational>,
        color_space: Option<&'static str>,
        color_transfer: Option<&'static str>,
        color_primaries: Option<&'static str>,
    },
}

/// What a codec's header packets give the stream, and how it validates start time and computes duration.
struct StreamFacts {
    codec: CodecId,
    codec_long_name: &'static str,
    mime_codec_string: &'static str,
    time_base: Rational,
    r_frame_rate: Rational,
    avg_frame_rate: Rational,
    extradata_size: usize,
    bit_rate: Option<u64>,
    tags_packet: Vec<u8>,
    framing_bit: bool,
    specific: CodecSpecific,
    timing: TimingRule,
}

/// Per-codec start-time and end-granule rules (`vorbis_packet`, `opus_packet`, `flac_packet`, `speex_packet`,
/// `theora_packet` / `theora_gptopts`).
enum TimingRule {
    Vorbis(VorbisPacketParser),
    Opus,
    Flac,
    Speex { packet_samples: i64 },
    Theora { gpshift: u8, version: u32 },
}

impl TimingRule {
    fn check_first_page(&mut self, first: &Page, serial: u32) -> Result<()> {
        if first.serial != serial || first.flags & (FLAG_CONTINUED | FLAG_BOS) != 0 {
            return unsupported("a media page that continues a packet or starts a stream");
        }
        match self {
            Self::Vorbis(parser) => {
                if first.flags & FLAG_EOS == 0 {
                    let sum = sum_audio_durations(first, |p| parser.packet_duration(p).ok().map(u64::from))?;
                    if first.granule > sum {
                        return unsupported("a start time other than zero");
                    }
                }
            }
            Self::Opus => {
                if first.flags & FLAG_EOS == 0 {
                    let sum = sum_audio_durations(first, |p| ogg_opus::packet_duration(p).ok().map(u64::from))?;
                    if first.granule != sum {
                        return unsupported("a start time other than zero");
                    }
                }
            }
            Self::Flac => {
                if first.body.first().copied() != Some(0xff) {
                    return unsupported("an Ogg FLAC first audio page without a sync frame");
                }
            }
            Self::Speex { packet_samples } => {
                // `speex_packet` initializes `lastpts` even when the first audio page is also EOS.
                if first.granule == NO_GRANULE || first.granule == 0 {
                    return unsupported("a first audio page without a usable granule");
                }
                let packets = packets_of(first).len();
                if packets == 0 {
                    return unsupported("a first audio page without complete packets");
                }
                if ogg_speex::first_packet_position(first.granule, *packet_samples, packets) != Some(0) {
                    return unsupported("a start time other than zero");
                }
            }
            Self::Theora { gpshift, version } => {
                if first.flags & FLAG_EOS == 0 {
                    if first.granule == NO_GRANULE {
                        return unsupported("a first video page without a usable granule");
                    }
                    let packets = packets_of(first).len();
                    if packets == 0 {
                        return unsupported("a first video page without complete packets");
                    }
                    let Some(pts_end) = theora_gptopts(first.granule, *gpshift, *version) else {
                        return unsupported("a Theora granule overflow");
                    };
                    if pts_end != u64::try_from(packets).unwrap_or(u64::MAX) {
                        return unsupported("a start time other than zero");
                    }
                }
            }
        }
        Ok(())
    }

    fn granule_to_ticks(&self, last_granule: u64) -> Option<u64> {
        match *self {
            Self::Vorbis(_) | Self::Opus | Self::Flac | Self::Speex { .. } => Some(last_granule),
            Self::Theora { gpshift, version } => theora_gptopts(last_granule, gpshift, version),
        }
    }
}

fn sum_audio_durations<F>(first: &Page, mut duration_of: F) -> Result<u64>
where
    F: FnMut(&[u8]) -> Option<u64>,
{
    if first.granule == NO_GRANULE || first.granule == 0 {
        return unsupported("a first audio page without a usable granule");
    }
    let mut sum = 0u64;
    for packet in packets_of(first) {
        match duration_of(packet) {
            Some(duration) => sum = sum.saturating_add(duration),
            None => return unsupported("an audio packet whose duration the parser does not give"),
        }
    }
    Ok(sum)
}

fn theora_gptopts(granule: u64, gpshift: u8, version: u32) -> Option<u64> {
    let shift = u32::from(gpshift);
    let mut iframe = if shift >= 64 { 0 } else { granule >> shift };
    let mask = if shift >= 64 { u64::MAX } else { (1_u64 << shift) - 1 };
    let pframe = granule & mask;
    if version < 0x03_02_01 {
        iframe = iframe.checked_add(1)?;
    }
    iframe.checked_add(pframe)
}

/// What the header packets say.
struct Headers {
    kind: Kind,
    packets: Vec<Vec<u8>>,
    data_offset: u64,
    serial: u32,
}

fn detect_kind(first: &[u8]) -> Result<Kind> {
    if first.starts_with(b"\x01vorbis") {
        Ok(Kind::Vorbis)
    } else if first.starts_with(b"OpusHead") {
        Ok(Kind::Opus)
    } else if first.starts_with(b"\x7fFLAC") {
        Ok(Kind::Flac)
    } else if first.starts_with(b"Speex   ") {
        Ok(Kind::Speex)
    } else if first.starts_with(b"\x80theora") {
        Ok(Kind::Theora)
    } else if first.starts_with(b"fLaC") {
        unsupported("legacy Ogg FLAC")
    } else {
        unsupported("an Ogg codec this probe does not read")
    }
}

/// Walks the pages from the start up to the first media page.
fn read_headers(source: &mut dyn ByteSource) -> Result<Headers> {
    let total = source.len().min(HEAD_BYTES);
    let mut offset = 0u64;
    let mut kind: Option<Kind> = None;
    let mut serial = 0u32;
    let mut packets: Vec<Vec<u8>> = Vec::new();
    let mut partial: Vec<u8> = Vec::new();
    for index in 0..MAX_HEAD_PAGES {
        if offset >= total {
            return unsupported("the header pages are not inside the first mebibyte");
        }
        let Some(page) = page_at(source, offset)? else {
            return unsupported("a page with a wrong checksum or no page where one should be");
        };
        if index == 0 {
            if page.flags != FLAG_BOS {
                return unsupported("a first page that is not a lone beginning-of-stream page");
            }
            serial = page.serial;
            let first = packets_of(&page).first().copied().unwrap_or_default();
            kind = Some(detect_kind(first)?);
        } else {
            if page.serial != serial || page.flags & FLAG_BOS != 0 {
                return unsupported("a second logical stream");
            }
            if (page.flags & FLAG_CONTINUED != 0) != !partial.is_empty() {
                return unsupported("a packet continued where none is open, or a new page inside an open packet");
            }
            // Ogg FLAC stops its header phase as soon as a new page begins with an audio sync byte (`0xff`).
            if kind == Some(Kind::Flac) && partial.is_empty() && page.body.first().copied() == Some(0xff) {
                return Ok(Headers {
                    kind: Kind::Flac,
                    packets,
                    data_offset: offset,
                    serial,
                });
            }
        }
        let prev_packets = packets.len();
        let mut start = 0usize;
        let mut size = 0usize;
        for &segment in &page.segments {
            size += usize::from(segment);
            if segment < 255 {
                let Some(piece) = page.body.get(start..start + size) else {
                    return unsupported("a page body shorter than its lacing table");
                };
                partial.extend_from_slice(piece);
                packets.push(std::mem::take(&mut partial));
                start += size;
                size = 0;
            }
        }
        // The rest of the body belongs to a packet that goes on in the next page.
        if let Some(rest) = page.body.get(start..) {
            partial.extend_from_slice(rest);
        }
        offset += page.len;
        let Some(current_kind) = kind else {
            return unsupported("an Ogg codec this probe does not read");
        };
        if current_kind == Kind::Flac {
            let has_audio = packets
                .get(prev_packets..)
                .is_some_and(|added| added.iter().any(|p| p.first().copied() == Some(0xff)))
                || partial.first().copied() == Some(0xff);
            if has_audio {
                return unsupported("audio data on a header page");
            }
            continue;
        }
        let needed = match current_kind {
            Kind::Vorbis | Kind::Theora => 3,
            Kind::Opus | Kind::Speex => 2,
            Kind::Flac => unreachable!(),
        };
        if packets.len() > needed {
            return unsupported("media data on a header page");
        }
        if packets.len() == needed {
            if !partial.is_empty() {
                return unsupported("media data on a header page");
            }
            return Ok(Headers {
                kind: current_kind,
                packets,
                data_offset: offset,
                serial,
            });
        }
    }
    unsupported("too many header pages")
}

/// ff_vorbis_comment's keys that make FFmpeg do more than store a tag, and the duplicates its key conversion merges.
fn comment_tags(packet: &[u8], framing_bit: bool) -> Result<TagList> {
    // A Vorbis comment packet ends with a framing byte after the last comment, which the comment reader leaves unread.
    let body = match packet.split_last() {
        Some((1, rest)) if framing_bit => rest,
        _ => packet,
    };
    let Ok(comments) = vorbis_comment::parse(body) else {
        return unsupported("a comment header FFmpeg reads differently");
    };
    let tags = &comments.tags.entries;
    for (index, (key, _)) in tags.iter().enumerate() {
        let lower = key.to_ascii_lowercase();
        if lower.starts_with("chapter")
            || lower == "metadata_block_picture"
            || lower.starts_with("replaygain_")
            || lower.starts_with("r128_")
        {
            return unsupported("a comment FFmpeg turns into chapters, a picture or ReplayGain");
        }
        if tags
            .iter()
            .skip(index + 1)
            .any(|(other, _)| other.eq_ignore_ascii_case(key))
        {
            return unsupported("two comment keys that FFmpeg's key conversion merges");
        }
    }
    Ok(comments.tags)
}

/// The default layout of a Vorbis channel count (`ff_vorbis_ch_layouts`).
fn vorbis_layout(channels: u8) -> Option<&'static str> {
    Some(match channels {
        1 => "mono",
        2 => "stereo",
        3 => "3.0",
        4 => "quad",
        5 => "5.0",
        6 => "5.1",
        7 => "6.1",
        8 => "7.1",
        _ => return None,
    })
}

/// The last granule `ogg_get_length` finds: the checked pages of the final 65307 bytes, the last that has one.
fn last_granule(source: &mut dyn ByteSource, serial: u32) -> Result<u64> {
    let total = source.len();
    let from = total.saturating_sub(TAIL_BYTES);
    let mut tail = vec![0u8; usize::try_from(total - from).unwrap_or(0)];
    source.read_exact_at(from, &mut tail)?;
    let mut last = None;
    let mut at = 0usize;
    while let Some(found) = tail
        .get(at..)
        .and_then(|rest| rest.windows(4).position(|w| w == b"OggS"))
        .map(|p| p + at)
    {
        let page = tail.get(found..).and_then(|rest| parse_page(rest).ok());
        match page {
            Some(page) if tail.get(found..found + page.page_len).is_some_and(checksum_ok) => {
                if page.serial_number != serial {
                    return unsupported("a second or chained logical stream in the last pages");
                }
                if page.granule_position != NO_GRANULE && page.granule_position != 0 {
                    last = Some(page.granule_position);
                }
                at = found + page.page_len;
            }
            _ => at = found + 4,
        }
    }
    match last {
        Some(granule) => Ok(granule),
        None => unsupported("no page with a granule in the last 65307 bytes"),
    }
}

fn vorbis_facts(packets: &[Vec<u8>]) -> Result<StreamFacts> {
    let [ident, comment, setup] = packets else {
        return unsupported("a Vorbis stream without three header packets");
    };
    if !comment.starts_with(b"\x03vorbis") || !setup.starts_with(b"\x05vorbis") {
        return unsupported("Vorbis header packets of the wrong type");
    }
    let Ok(id) = vorbis_header::parse(ident) else {
        return unsupported("an identification header FFmpeg reads differently");
    };
    let Ok(setup_header) = VorbisSetup::parse(ident, setup) else {
        return unsupported("a setup header FFmpeg reads differently");
    };
    let Some(layout) = vorbis_layout(id.channels) else {
        return unsupported("a Vorbis stream of more than eight channels");
    };
    // `fixup_vorbis_headers`: the count byte, the Xiph lacing of the first two sizes, the three packets. The comment
    // packet is cut back to its vendor string, a zero count and the framing byte (`vorbis_header`,
    // oggparsevorbis.c:420) when that is shorter.
    let comment_len = comment
        .get(7..11)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .map(|b| usize::try_from(u32::from_le_bytes(b)).unwrap_or(usize::MAX))
        .and_then(|vendor| vendor.checked_add(7 + 4 + 4 + 1))
        .filter(|&cut| cut >= 16 && cut < comment.len())
        .unwrap_or(comment.len());
    let lacing = |n: usize| n / 255 + 1;
    // FFmpeg reads the nominal bitrate unsigned (`bytestream_get_le32`, oggparsevorbis.c:329): -2 prints 4294967294.
    let nominal = u64::from(u32::from_le_bytes(id.bitrate_nominal.to_le_bytes()));
    let mut parser = setup_header.packet_parser();
    // `vorbis_packet` resets the parser before the first audio page.
    parser.reset();
    Ok(StreamFacts {
        codec: CodecId::Vorbis,
        codec_long_name: "Vorbis",
        mime_codec_string: "vorbis",
        time_base: Rational {
            num: 1,
            den: u64::from(id.sample_rate),
        },
        r_frame_rate: Rational { num: 0, den: 0 },
        avg_frame_rate: Rational { num: 0, den: 0 },
        extradata_size: 1 + lacing(ident.len()) + lacing(comment_len) + ident.len() + comment_len + setup.len(),
        bit_rate: (nominal != 0).then_some(nominal),
        tags_packet: comment.get(7..).unwrap_or_default().to_vec(),
        framing_bit: true,
        specific: CodecSpecific::Audio {
            sample_rate: id.sample_rate,
            channels: u32::from(id.channels),
            channel_layout: Some(layout),
            sample_fmt: "fltp",
            initial_padding: 0,
            bits_per_raw_sample: None,
        },
        timing: TimingRule::Vorbis(parser),
    })
}

fn opus_facts(packets: &[Vec<u8>]) -> Result<StreamFacts> {
    let [head, tags] = packets else {
        return unsupported("an Opus stream without two header packets");
    };
    if head.get(8).is_none_or(|v| v & 0xf0 != 0) || !tags.starts_with(b"OpusTags") {
        return unsupported("Opus header packets FFmpeg refuses");
    }
    let channels = head.get(9).copied().unwrap_or(0);
    let Ok(parsed) = opus_head::parse(Some(head), channels) else {
        return unsupported("an OpusHead FFmpeg reads differently");
    };
    if parsed.mapping_family > 1 {
        return unsupported("an Opus channel mapping family other than 0 and 1");
    }
    let Some(layout) = parsed.channel_layout else {
        return unsupported("an Opus layout without a name");
    };
    Ok(StreamFacts {
        codec: CodecId::Opus,
        codec_long_name: "Opus (Opus Interactive Audio Codec)",
        mime_codec_string: "opus",
        time_base: Rational {
            num: 1,
            den: u64::from(OPUS_RATE),
        },
        r_frame_rate: Rational { num: 0, den: 0 },
        avg_frame_rate: Rational { num: 0, den: 0 },
        extradata_size: head.len(),
        bit_rate: None,
        tags_packet: tags.get(8..).unwrap_or_default().to_vec(),
        framing_bit: false,
        specific: CodecSpecific::Audio {
            sample_rate: OPUS_RATE,
            channels: u32::from(parsed.channels),
            channel_layout: Some(layout),
            sample_fmt: "fltp",
            initial_padding: u32::from(parsed.pre_skip),
            bits_per_raw_sample: None,
        },
        timing: TimingRule::Opus,
    })
}

fn flac_facts(packets: &[Vec<u8>]) -> Result<StreamFacts> {
    let Some((ident, rest)) = packets.split_first() else {
        return unsupported("an Ogg FLAC stream without a mapping header");
    };
    let Ok(header) = ogg_flac::parse(ident) else {
        return unsupported("an Ogg FLAC mapping header FFmpeg reads differently");
    };
    let info = header.streaminfo;
    if info.sample_rate == 0 || info.sample_rate > FLAC_MAX_RATE {
        return unsupported("an Ogg FLAC sample rate outside FFmpeg's range");
    }
    let Some(layout) = ogg_flac::channel_layout_name(info.channels) else {
        return unsupported("an Ogg FLAC channel count outside 1..=8");
    };
    let sample_fmt = match info.bits_per_sample {
        16 => "s16",
        24 => "s32",
        _ => return unsupported("an Ogg FLAC bit depth other than 16 or 24"),
    };
    let mut comment_packet: Option<&[u8]> = None;
    for packet in rest {
        let Some(&tag) = packet.first() else {
            return unsupported("an empty Ogg FLAC metadata packet");
        };
        match tag & 0x7f {
            4 => {
                if comment_packet.is_some() || packet.len() < 4 {
                    return unsupported("multiple or truncated Ogg FLAC comment packets");
                }
                comment_packet = Some(packet);
            }
            1..=3 | 5 => {}
            _ => return unsupported("an Ogg FLAC metadata block this probe does not inspect"),
        }
    }
    let tags_packet = comment_packet.and_then(|p| p.get(4..)).unwrap_or_default().to_vec();
    Ok(StreamFacts {
        codec: CodecId::Flac,
        codec_long_name: "FLAC (Free Lossless Audio Codec)",
        mime_codec_string: "flac",
        time_base: Rational {
            num: 1,
            den: u64::from(info.sample_rate),
        },
        r_frame_rate: Rational { num: 0, den: 0 },
        avg_frame_rate: Rational { num: 0, den: 0 },
        extradata_size: 34,
        bit_rate: None,
        tags_packet,
        framing_bit: false,
        specific: CodecSpecific::Audio {
            sample_rate: info.sample_rate,
            channels: u32::from(info.channels),
            channel_layout: Some(layout),
            sample_fmt,
            initial_padding: 0,
            bits_per_raw_sample: Some(u32::from(info.bits_per_sample)),
        },
        timing: TimingRule::Flac,
    })
}

fn speex_facts(packets: &[Vec<u8>]) -> Result<StreamFacts> {
    let [ident, comment] = packets else {
        return unsupported("a Speex stream without two header packets");
    };
    let Ok(spx) = ogg_speex::parse_identification(ident) else {
        return unsupported("a Speex identification header FFmpeg refuses");
    };
    let Ok(dec) = ogg_speex::parse_decoder_extradata(ident) else {
        return unsupported("a Speex extradata header the decoder refuses");
    };
    Ok(StreamFacts {
        codec: CodecId::Speex,
        codec_long_name: "Speex",
        mime_codec_string: "",
        time_base: Rational {
            num: 1,
            den: u64::from(spx.sample_rate),
        },
        r_frame_rate: Rational { num: 0, den: 0 },
        avg_frame_rate: Rational { num: 0, den: 0 },
        extradata_size: spx.extra_data.len(),
        bit_rate: dec.bit_rate,
        tags_packet: comment.clone(),
        framing_bit: false,
        specific: CodecSpecific::Audio {
            sample_rate: spx.sample_rate,
            channels: spx.channels,
            // `speex_decode_init` resets `ch_layout.order` to `AV_CHANNEL_ORDER_UNSPEC`.
            channel_layout: None,
            sample_fmt: "flt",
            initial_padding: 0,
            bits_per_raw_sample: None,
        },
        timing: TimingRule::Speex {
            packet_samples: spx.packet_samples,
        },
    })
}

fn theora_facts(packets: &[Vec<u8>]) -> Result<StreamFacts> {
    let [ident, comment, setup] = packets else {
        return unsupported("a Theora stream without three header packets");
    };
    if ident.len() != 42 || !comment.starts_with(b"\x81theora") || !setup.starts_with(b"\x82theora") {
        return unsupported("Theora header packets FFmpeg refuses");
    }
    if packets.iter().any(|p| p.len() > usize::from(u16::MAX)) {
        return unsupported("a Theora header packet larger than 65535 bytes");
    }
    if theora_header::parse(ident).is_err() {
        return unsupported("a Theora identification header FFmpeg reads differently");
    }
    let Ok(dec) = theora_header::decoder_fields(ident) else {
        return unsupported("a Theora identification header the decoder refuses");
    };
    if !(0x03_01_00..0x03_04_00).contains(&dec.version) {
        return unsupported("a Theora version outside 3.1..3.4");
    }
    let Some(fps) = dec.frame_rate else {
        return unsupported("a Theora stream without a reduced frame rate");
    };
    // `libavformat/demux.c`: `tb_unreliable` makes `avformat_find_stream_info` set `avg_frame_rate` outside 5..101 fps.
    if fps.den == 0 || fps.num < 5 * fps.den || fps.num >= 101 * fps.den {
        return unsupported("a Theora frame rate outside 5..101 fps");
    }
    if !theora_header::setup_tables_valid(setup, dec.version) {
        return unsupported("a Theora setup header the decoder refuses");
    }
    let display_aspect_ratio = dec.sample_aspect_ratio.map(|sar| {
        frame_rate::reduce(
            u64::from(dec.width) * sar.num,
            u64::from(dec.height) * sar.den,
            1024 * 1024,
        )
    });
    Ok(StreamFacts {
        codec: CodecId::Theora,
        codec_long_name: "Theora",
        mime_codec_string: "",
        time_base: Rational {
            num: fps.den,
            den: fps.num,
        },
        r_frame_rate: fps,
        avg_frame_rate: Rational { num: 0, den: 0 },
        extradata_size: 6 + ident.len() + comment.len() + setup.len(),
        bit_rate: None,
        tags_packet: comment.get(7..).unwrap_or_default().to_vec(),
        framing_bit: false,
        specific: CodecSpecific::Video {
            width: dec.width,
            height: dec.height,
            coded_size: (dec.coded_width, dec.coded_height),
            pix_fmt: dec.pixel_format.name(),
            sample_aspect_ratio: dec.sample_aspect_ratio,
            display_aspect_ratio,
            color_space: dec.color_space,
            color_transfer: dec.color_transfer,
            color_primaries: dec.color_primaries,
        },
        timing: TimingRule::Theora {
            gpshift: dec.keyframe_granule_shift,
            version: dec.version,
        },
    })
}

/// Probes an Ogg file.
///
/// # Errors
///
/// [`Error::Unsupported`] for every shape described in the module documentation; [`Error::Io`] for a failing source.
pub fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    let len = source.len();
    let headers = read_headers(source)?;
    let mut facts = match headers.kind {
        Kind::Vorbis => vorbis_facts(&headers.packets)?,
        Kind::Opus => opus_facts(&headers.packets)?,
        Kind::Flac => flac_facts(&headers.packets)?,
        Kind::Speex => speex_facts(&headers.packets)?,
        Kind::Theora => theora_facts(&headers.packets)?,
    };

    let TagList {
        entries: tags,
        complete: tags_complete,
    } = if headers.kind == Kind::Flac && facts.tags_packet.is_empty() {
        TagList {
            entries: Vec::new(),
            complete: true,
        }
    } else {
        comment_tags(&facts.tags_packet, facts.framing_bit)?
    };

    let Some(first) = page_at(source, headers.data_offset)? else {
        return unsupported("no media page after the headers");
    };
    facts.timing.check_first_page(&first, headers.serial)?;

    let last = last_granule(source, headers.serial)?;
    let Some(ticks) = facts.timing.granule_to_ticks(last) else {
        return unsupported("a granule value that overflows");
    };
    if ticks == 0 {
        return unsupported("a stream of no length");
    }
    let time_base = facts.time_base;
    let Some(duration_us) = (TimeValue { ticks, time_base }).in_units(1_000_000) else {
        return unsupported("a duration that does not fit");
    };
    if duration_us == 0 {
        return unsupported("a duration under a microsecond");
    }
    // `ic->bit_rate`: the file's bits over its duration, as a double truncated to an integer.
    let format_bit_rate = (len as f64 * 8.0 * 1_000_000.0 / duration_us as f64) as u64;

    let stream = build_stream(facts, ticks, tags, tags_complete);
    Ok(ProbeResult {
        format: FormatInfo {
            container: Container::Ogg,
            duration: Some(TimeValue::new(duration_us, 1_000_000)),
            bit_rate: Some(format_bit_rate),
            probe_score: Some(100),
            start_time: Some(TimeValue::new(0, 1_000_000)),
            tags: Vec::new(),
            tags_complete: true,
            attachments_complete: true,
        },
        streams: vec![stream],
        chapters: Vec::new(),
        chapters_complete: true,
        analysis_needed: Some(AnalysisNeeded {
            bytes: headers.data_offset.saturating_add(first.len),
            micros: 0,
        }),
    })
}

fn build_stream(facts: StreamFacts, ticks: u64, tags: Vec<(String, String)>, tags_complete: bool) -> StreamInfo {
    let time_base = facts.time_base;
    let is_video = matches!(facts.specific, CodecSpecific::Video { .. });
    let mut stream = StreamInfo {
        index: 0,
        kind: if is_video { StreamKind::Video } else { StreamKind::Audio },
        codec: facts.codec,
        profile: None,
        width: None,
        height: None,
        pix_fmt: None,
        sample_rate: None,
        channels: None,
        channel_layout: None,
        level: None,
        bits_per_raw_sample: None,
        nal_length_size: None,
        codec_tag: 0,
        r_frame_rate: Some(facts.r_frame_rate),
        avg_frame_rate: Some(facts.avg_frame_rate),
        time_base,
        duration: Some(TimeValue { ticks, time_base }),
        language: None,
        disposition: Disposition::default(),
        bit_rate: facts.bit_rate,
        nb_frames: None,
        tags,
        tags_complete,
        side_data: Vec::new(),
        side_data_absent: true,
        ffprobe_extra: Some(StreamExtra {
            codec_long_name: facts.codec_long_name,
            mime_codec_string: facts.mime_codec_string.to_owned(),
            coded_size: None,
            has_b_frames: None,
            chroma_location: None,
            sample_fmt: None,
            bits_per_sample: 0,
            initial_padding: 0,
            id: None,
            start_pts: 0,
            duration_ts: Some(ticks),
            extradata_size: facts.extradata_size,
            audio_service_type: None,
        }),
        sample_aspect_ratio: None,
        display_aspect_ratio: None,
        field_order: None,
        color_range: None,
        color_space: None,
        color_transfer: None,
        color_primaries: None,
        video_signal_known: true,
        codec_private: Vec::new(),
    };
    match facts.specific {
        CodecSpecific::Audio {
            sample_rate,
            channels,
            channel_layout,
            sample_fmt,
            initial_padding,
            bits_per_raw_sample,
        } => {
            stream.sample_rate = Some(sample_rate);
            stream.channels = Some(channels);
            stream.channel_layout = channel_layout;
            stream.bits_per_raw_sample = bits_per_raw_sample;
            if let Some(extra) = stream.ffprobe_extra.as_mut() {
                extra.sample_fmt = Some(sample_fmt);
                extra.initial_padding = initial_padding;
            }
        }
        CodecSpecific::Video {
            width,
            height,
            coded_size,
            pix_fmt,
            sample_aspect_ratio,
            display_aspect_ratio,
            color_space,
            color_transfer,
            color_primaries,
        } => {
            stream.width = Some(width);
            stream.height = Some(height);
            stream.pix_fmt = Some(pix_fmt.to_owned());
            stream.level = Some(-99);
            stream.sample_aspect_ratio = sample_aspect_ratio;
            stream.display_aspect_ratio = display_aspect_ratio;
            stream.color_space = color_space;
            stream.color_transfer = color_transfer;
            stream.color_primaries = color_primaries;
            if let Some(extra) = stream.ffprobe_extra.as_mut() {
                extra.coded_size = Some(coded_size);
                extra.has_b_frames = Some(0);
                extra.chroma_location = Some("center");
            }
        }
    }
    stream
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::source::SliceSource;

    const VORBIS: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_vorbis.ogg");
    const OPUS: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_opus.ogg");
    const FLAC: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_flac.ogg");
    const THEORA: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_theora.ogg");
    const CHAINED: &[u8] = include_bytes!("../tests/fixtures/ogg/ogg_chained_opus.ogg");

    fn probed(bytes: &[u8]) -> ProbeResult {
        probe(&mut SliceSource::new(bytes)).expect("a served file")
    }

    #[test]
    fn a_vorbis_file_gives_the_identification_header_the_comment_tags_and_the_last_granule() {
        let result = probed(VORBIS);
        assert_eq!(result.format.container, Container::Ogg);
        let stream = result.streams.first().expect("one stream");
        assert_eq!(stream.codec, CodecId::Vorbis);
        assert_eq!((stream.sample_rate, stream.channels), (Some(8000), Some(1)));
        assert_eq!(stream.bit_rate, Some(16_800));
        assert_eq!(stream.duration.map(|d| d.ticks), Some(1600));
        assert_eq!(
            stream.tags,
            vec![("encoder".to_owned(), "Lavc62.28.103 libvorbis".to_owned())]
        );
        assert_eq!(stream.ffprobe_extra.as_ref().map(|e| e.extradata_size), Some(2538));
    }

    #[test]
    fn an_opus_file_has_the_pre_skip_as_padding_and_the_granule_as_duration() {
        let result = probed(OPUS);
        let stream = result.streams.first().expect("one stream");
        assert_eq!(stream.codec, CodecId::Opus);
        assert_eq!(stream.channel_layout, Some("mono"));
        assert_eq!(stream.ffprobe_extra.as_ref().map(|e| e.initial_padding), Some(312));
        assert_eq!(stream.duration.map(|d| d.ticks), Some(9912));
        assert_eq!(result.format.probe_score, Some(100));
    }

    fn ogg_crc32(bytes: &[u8]) -> u32 {
        let mut crc = 0u32;
        for &b in bytes {
            crc ^= u32::from(b) << 24;
            for _ in 0..8 {
                crc = if (crc & 0x8000_0000) != 0 {
                    (crc << 1) ^ 0x04C1_1DB7
                } else {
                    crc << 1
                };
            }
        }
        crc
    }

    fn build_ogg_page(serial: u32, seq: u32, header_type: u8, granule: u64, packets: &[&[u8]]) -> Vec<u8> {
        let mut lacing = Vec::new();
        for pkt in packets {
            let mut rem = pkt.len();
            while rem >= 255 {
                lacing.push(255u8);
                rem -= 255;
            }
            lacing.push(u8::try_from(rem).unwrap_or(0));
        }
        let mut page = Vec::new();
        page.extend_from_slice(b"OggS\x00");
        page.push(header_type);
        page.extend_from_slice(&granule.to_le_bytes());
        page.extend_from_slice(&serial.to_le_bytes());
        page.extend_from_slice(&seq.to_le_bytes());
        page.extend_from_slice(&[0u8; 4]);
        page.push(u8::try_from(lacing.len()).unwrap_or(0));
        page.extend_from_slice(&lacing);
        for pkt in packets {
            page.extend_from_slice(pkt);
        }
        let crc = ogg_crc32(&page).to_le_bytes();
        if let Some(slot) = page.get_mut(22..26) {
            slot.copy_from_slice(&crc);
        }
        page
    }

    fn synthetic_speex(frames_per_packet: i32) -> Vec<u8> {
        let mut ident = [0u8; 80];
        ident[0..8].copy_from_slice(b"Speex   ");
        ident[8..17].copy_from_slice(b"speex-1.2");
        ident[28..32].copy_from_slice(&1i32.to_le_bytes());
        ident[32..36].copy_from_slice(&80i32.to_le_bytes());
        ident[36..40].copy_from_slice(&16_000i32.to_le_bytes());
        ident[40..44].copy_from_slice(&1i32.to_le_bytes());
        ident[44..48].copy_from_slice(&4i32.to_le_bytes());
        ident[48..52].copy_from_slice(&1i32.to_le_bytes());
        ident[52..56].copy_from_slice(&27_800i32.to_le_bytes());
        ident[56..60].copy_from_slice(&320i32.to_le_bytes());
        ident[64..68].copy_from_slice(&frames_per_packet.to_le_bytes());

        let mut comment = Vec::new();
        comment.extend_from_slice(&3u32.to_le_bytes());
        comment.extend_from_slice(b"sme");
        comment.extend_from_slice(&0u32.to_le_bytes());

        let mut out = Vec::new();
        out.extend_from_slice(&build_ogg_page(1, 0, 0x02, 0, &[&ident]));
        out.extend_from_slice(&build_ogg_page(1, 1, 0x00, 0, &[&comment]));
        out.extend_from_slice(&build_ogg_page(1, 2, 0x04, 320, &[&[0x10; 20]]));
        out
    }

    #[test]
    fn ogg_flac_and_theora_fixtures_are_served() {
        let flac = probed(FLAC);
        assert_eq!(flac.streams[0].codec, CodecId::Flac);
        assert_eq!(flac.streams[0].sample_rate, Some(8_000));

        let flac48 = probed(include_bytes!("../tests/fixtures/ogg/ogg_flac_st_48k24.ogg"));
        assert_eq!(flac48.streams[0].codec, CodecId::Flac);
        assert_eq!(flac48.streams[0].bits_per_raw_sample, Some(24));

        let theora = probed(THEORA);
        assert_eq!(theora.streams[0].codec, CodecId::Theora);
        assert_eq!(theora.streams[0].width, Some(64));
        assert_eq!(theora.streams[0].height, Some(36));
    }

    #[test]
    fn synthetic_speex_is_served() {
        let res = probed(&synthetic_speex(1));
        assert_eq!(res.streams[0].codec, CodecId::Speex);
        assert_eq!(res.streams[0].sample_rate, Some(16_000));
        assert_eq!(res.streams[0].bit_rate, Some(27_800));
        assert_eq!(res.streams[0].duration.as_ref().map(|d| d.ticks), Some(320));
    }

    #[test]
    fn chained_and_unsupported_ogg_shapes_fall_back_with_a_reason() {
        let legacy_flac = build_ogg_page(1, 0, 0x02, 0, &[b"fLaC\x00\x00\x00\x22"]);
        let bad_speex = synthetic_speex(0);
        let unknown_magic = build_ogg_page(1, 0, 0x02, 0, &[b"\x01UNKNOWN_OGG_CODEC"]);
        for (bytes, reason) in [
            (CHAINED, "chained"),
            (&legacy_flac[..], "legacy"),
            (&bad_speex[..], "Speex extradata"),
            (&unknown_magic[..], "does not read"),
        ] {
            match probe(&mut SliceSource::new(bytes)) {
                Err(Error::Unsupported(text)) => assert!(text.contains(reason), "{text}"),
                other => panic!("expected a fallback for {reason}, got {other:?}"),
            }
        }
    }

    #[test]
    fn a_flipped_byte_in_any_header_page_or_the_first_audio_page_is_never_served_wrongly() {
        // A broken checksum drops the page; the walk then has no header or no audio page and falls back.
        for at in [0usize, 30, 60, 200, 1500, 2700] {
            let mut bytes = VORBIS.to_vec();
            if let Some(byte) = bytes.get_mut(at) {
                *byte ^= 0xff;
            }
            assert!(
                probe(&mut SliceSource::new(&bytes)).is_err(),
                "flipped byte {at} was served"
            );
        }
    }

    #[test]
    fn every_prefix_of_a_served_file_is_handled_without_a_panic() {
        for bytes in [VORBIS, OPUS, FLAC, THEORA] {
            for cut in 0..bytes.len() {
                let _ = probe(&mut SliceSource::new(bytes.get(..cut).unwrap_or_default()));
            }
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..2048)) {
            let mut data = b"OggS\0\x02".to_vec();
            data.extend(bytes);
            let _ = probe(&mut SliceSource::new(&data));
        }
    }
}
