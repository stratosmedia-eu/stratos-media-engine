// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The initialisation segment: `ftyp` and a `moov` with `mvhd`, one `trak` per track (`tkhd`, optional `edts/elst`, `mdia`
//! with `mdhd`, `hdlr`, `minf` and an empty sample table around the caller's sample entry) and `mvex/trex` marking the
//! file as fragmented. The layout and field values follow what the reference build writes for HLS fMP4 (`init.mp4`
//! of the tiny fixtures), without the `udta` encoder tag.

use super::write::{BoxBuf, Result, WriteError, write_ftyp};
use crate::limits::{MAX_INDEX_ENTRIES, MAX_TRACKS};

/// The kind of media of a track; selects the handler type, the media header and the track volume.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Handler {
    /// `vide`: `vmhd`, the track has a picture size.
    Video,
    /// `soun`: `smhd`, full volume.
    Audio,
    /// `subt`: `sthd` (the subtitle media header of ISO/IEC 14496-12).
    Subtitle,
}

impl Handler {
    fn code(self) -> &'static [u8; 4] {
        match self {
            Self::Video => b"vide",
            Self::Audio => b"soun",
            Self::Subtitle => b"subt",
        }
    }

    fn name(self) -> &'static [u8] {
        match self {
            Self::Video => b"VideoHandler\0",
            Self::Audio => b"SoundHandler\0",
            Self::Subtitle => b"SubtitleHandler\0",
        }
    }
}

/// One entry of an edit list (`elst`); the same fields as the reader's edit entry of the MP4 probe.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Edit {
    /// Length of the edit in movie time scale units.
    pub segment_duration: u64,
    /// Start in the media in media time scale units; `-1` is an empty edit (a delay).
    pub media_time: i64,
    /// Playback rate as 16.16 fixed point (`0x10000` is 1.0).
    pub media_rate: u32,
}

/// One track of the initialisation segment.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackInit {
    /// `track_ID`, unique and not zero.
    pub track_id: u32,
    /// Media type.
    pub handler: Handler,
    /// Ticks per second of the track's media, not zero.
    pub timescale: u32,
    /// Duration in media ticks; 0 for a fragmented file whose length is not known up front.
    pub duration: u64,
    /// ISO 639-2 language of three lowercase letters (`und` when unknown).
    pub language: [u8; 3],
    /// Picture size in pixels (video; written as 16.16 in `tkhd`); zero for audio.
    pub width: u16,
    /// Picture height in pixels (video).
    pub height: u16,
    /// The fraction of the `tkhd` width (the low 16 bits of its 16.16 value): the muxer writes the picture width times the
    /// sample aspect ratio, which need not be whole (VID-02b, a scaled picture); 0 for every copied track.
    pub width_fraction: u16,
    /// The complete sample entry box (`avc1` with its `avcC`, `mp4a` with its `esds`), as read from the source `stsd`.
    pub sample_entry: Vec<u8>,
    /// Edit list entries (movie time scale durations); empty writes no `edts` box.
    pub edits: Vec<Edit>,
}

/// What the initialisation segment says about the movie.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InitConfig {
    /// `ftyp` major brand.
    pub major_brand: [u8; 4],
    /// `ftyp` minor version.
    pub minor_version: u32,
    /// `ftyp` compatible brands.
    pub compatible_brands: Vec<[u8; 4]>,
    /// Ticks per second of the movie header, not zero.
    pub movie_timescale: u32,
    /// Movie duration in movie ticks; 0 when unknown.
    pub movie_duration: u64,
    /// The tracks, in order.
    pub tracks: Vec<TrackInit>,
}

fn check(config: &InitConfig) -> Result<()> {
    if config.movie_timescale == 0 {
        return Err(WriteError::new("movie time scale is zero"));
    }
    if config.tracks.is_empty() || config.tracks.len() > MAX_TRACKS {
        return Err(WriteError::new("track count is zero or above the limit"));
    }
    for (i, track) in config.tracks.iter().enumerate() {
        if track.track_id == 0 || track.timescale == 0 {
            return Err(WriteError::new("track ID or time scale is zero"));
        }
        if config
            .tracks
            .iter()
            .take(i)
            .any(|other| other.track_id == track.track_id)
        {
            return Err(WriteError::new("two tracks have the same ID"));
        }
        if !track.language.iter().all(u8::is_ascii_lowercase) {
            return Err(WriteError::new("language is not three lowercase letters"));
        }
        if track.sample_entry.len() < 16 {
            return Err(WriteError::new(
                "sample entry shorter than a box header and its fixed part",
            ));
        }
        if track.edits.len() as u64 > MAX_INDEX_ENTRIES {
            return Err(WriteError::new("edit list above the limit"));
        }
    }
    Ok(())
}

/// A sample entry with the bit rates the reference muxer writes. `mov_write_btrt_tag` and `mov_write_esds_tag`
/// in libavformat/movenc.c take them from `calculate_mpeg4_bit_rates`: the buffer size 0 and both the maximum and the
/// average bit rate equal to the stream's bit rate (`par->bit_rate`; the demuxer's figure for a copied stream), where
/// the source file's own `btrt` and `esds` hold what its encoder wrote. An existing `btrt` and the `esds` of `mp4a` are
/// changed; an entry without a `btrt` gets one at its end (`mov_write_btrt_tag` writes it last, buffer 0, both rates the
/// stream's: measured on `mov_qt.mov`, `h264_aac_fmp4.mp4` and `h264_two_audio_aac.mp4`) when the rate is not
/// zero; an entry that does not parse, or has other trailing bytes, is returned as it is.
pub fn with_bit_rate(entry: &[u8], bit_rate: u64) -> Vec<u8> {
    let plain = plain_mp4a(entry);
    let entry = plain.as_deref().unwrap_or(entry);
    let mut out = entry.to_vec();
    // A QuickTime video entry carries the vendor `FFMP` and two quality words after the version and revision; the MP4
    // muxer writes zeros there (`mov_write_video_tag`, `MODE_MOV` only has them; measured on `mov_qt.mov`).
    if matches!(
        entry.get(4..8),
        Some(b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"av01" | b"vp09")
    ) {
        put(&mut out, 16, &[0; 16]);
    }
    let rate = u32::try_from(bit_rate).unwrap_or(u32::MAX).to_be_bytes();
    let be16 = |at: usize| {
        entry
            .get(at..at + 2)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_be_bytes)
    };
    let be32 = |at: usize| {
        entry
            .get(at..at + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .map(u32::from_be_bytes)
    };
    let Some(fourcc) = entry.get(4..8) else { return out };
    // Where the child boxes start: after the sample entry fields (video 78 bytes, audio 28, more for versions 1 and 2).
    let children = match fourcc {
        b"mp4a" | b"ac-3" | b"ec-3" | b"fLaC" => {
            8 + 28
                + match be16(16) {
                    Some(1) => 16,
                    Some(2) => 36,
                    _ => 0,
                }
        }
        b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"av01" | b"vp09" => 8 + 78,
        _ => return out,
    };
    let mut at = children;
    let mut has_btrt = false;
    while let (Some(size), Some(kind)) = (
        be32(at).and_then(|s| usize::try_from(s).ok()),
        entry.get(at + 4..at + 8),
    ) {
        if size < 8 || at + size > entry.len() {
            break;
        }
        match kind {
            b"btrt" if size == 20 => {
                has_btrt = true;
                put(&mut out, at + 8, &[0; 4]);
                put(&mut out, at + 12, &rate);
                put(&mut out, at + 16, &rate);
            }
            b"esds" => {
                if let Some(body) = out.get_mut(at + 8..at + size) {
                    patch_esds(body, rate);
                }
            }
            _ => {}
        }
        at += size;
    }
    // Every child parsed and none is a `btrt`: the reference appends one.
    if !has_btrt && at == entry.len() && bit_rate != 0 {
        out.extend_from_slice(&[0, 0, 0, 20]);
        out.extend_from_slice(b"btrt");
        out.extend_from_slice(&[0; 4]);
        out.extend_from_slice(&rate);
        out.extend_from_slice(&rate);
        let size = u32::try_from(out.len()).unwrap_or(u32::MAX).to_be_bytes();
        put(&mut out, 0, &size);
    }
    out
}

/// Where the child boxes of an audio sample entry start: after the entry fields (28 bytes, more for sound description
/// versions 1 and 2).
fn audio_children_start(entry: &[u8]) -> Option<usize> {
    let version = u16::from_be_bytes(entry.get(16..18)?.try_into().ok()?);
    Some(
        8 + 28
            + match version {
                1 => 16,
                2 => 36,
                _ => 0,
            },
    )
}

/// The first child box called `name` among the boxes that fill `entry` from `from` to its end, by their sizes (never by
/// searching for the four bytes: they may appear inside another box): its offset and size. `None` when the boxes do not
/// parse.
fn child_box(entry: &[u8], from: usize, name: &[u8; 4]) -> Option<(usize, usize)> {
    let mut at = from;
    while at < entry.len() {
        let size = usize::try_from(u32::from_be_bytes(entry.get(at..at + 4)?.try_into().ok()?)).ok()?;
        if size < 8 || at.checked_add(size)? > entry.len() {
            return None;
        }
        if entry.get(at + 4..at + 8)? == name {
            return Some((at, size));
        }
        at += size;
    }
    None
}

/// The codec configuration box `name` of an audio entry (`esds`, `dac3`): a child of the entry, or of its QuickTime
/// `wave` box, where the demuxer reads it too (`mov_read_wave`); offset and size.
fn config_box(entry: &[u8], name: &[u8; 4]) -> Option<(usize, usize)> {
    let from = audio_children_start(entry)?;
    child_box(entry, from, name).or_else(|| {
        let (wave, size) = child_box(entry, from, b"wave")?;
        let inside = entry.get(..wave + size)?;
        child_box(inside, wave + 8, name)
    })
}

/// The `esds` of an `mp4a` entry (see [`config_box`]).
fn esds_box(entry: &[u8]) -> Option<(usize, usize)> {
    config_box(entry, b"esds")
}

/// The `mp4a` entry with the output track's ID in its `esds` (`ES_ID`; `mov_write_esds_tag` writes `track->track_id`, which
/// numbers the output tracks from 1 in map order), where the source file's holds its own track ID.
pub fn with_es_id(entry: &[u8], track_id: u32) -> Vec<u8> {
    let mut out = entry.to_vec();
    if entry.get(4..8) != Some(b"mp4a".as_slice()) {
        return out;
    }
    let Some((at, size)) = esds_box(entry) else {
        return out;
    };
    let id = u16::try_from(track_id).unwrap_or(u16::MAX).to_be_bytes();
    if let Some(body) = out.get_mut(at + 8..(at + size).min(entry.len())) {
        // After version and flags: tag 3, a length of up to four 7-bit groups, then the ES_ID.
        let mut end = 5;
        while body.get(end).is_some_and(|b| b & 0x80 != 0) && end < 8 {
            end += 1;
        }
        if body.get(4) == Some(&3) {
            put(body, end + 1, &id);
        }
    }
    out
}

/// A QuickTime `mp4a` or `ac-3` entry (sound description version 1 or 2, with a `wave` box and `chan`) as the reference
/// muxer writes it for an MP4 output: version 0, the channel count and rate of the source, 16 bits, and the codec
/// configuration box alone, `esds` or `dac3` (`mov_write_audio_tag`; measured on `mov_qt.mov`, and on a MOV
/// with AC-3 in `wave`, VID-04). `None` for any other entry.
fn plain_mp4a(entry: &[u8]) -> Option<Vec<u8>> {
    let fourcc = entry.get(4..8)?;
    let config = match fourcc {
        b"mp4a" => b"esds",
        b"ac-3" => b"dac3",
        _ => return None,
    };
    if u16::from_be_bytes(entry.get(16..18)?.try_into().ok()?) == 0 {
        return None;
    }
    // The configuration is a child of the `wave` box in a QuickTime entry, or a direct child after the version fields.
    let (at, size) = config_box(entry, config)?;
    let esds = entry.get(at..at.checked_add(size)?)?;
    let mut out = Vec::with_capacity(36 + esds.len());
    out.extend_from_slice(&[0, 0, 0, 0]);
    out.extend_from_slice(fourcc);
    out.extend_from_slice(entry.get(8..16)?); // reserved and data reference index
    out.extend_from_slice(&[0; 8]); // version 0, revision, vendor
    out.extend_from_slice(entry.get(24..26)?); // channel count
    out.extend_from_slice(&16u16.to_be_bytes());
    out.extend_from_slice(&[0; 4]); // compression id, packet size
    out.extend_from_slice(entry.get(32..36)?); // sample rate
    out.extend_from_slice(esds);
    let total = u32::try_from(out.len()).ok()?.to_be_bytes();
    out.get_mut(..4)?.copy_from_slice(&total);
    Some(out)
}

/// What the reference muxer knows about a video stream when it writes the sample entry.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoEntryMeta {
    /// The codec is H.264: its entry never carries a `fiel` box (`mov_write_video_tag`).
    pub h264: bool,
    /// The decoder says the pictures are progressive (a `fiel` box, count 1, for the other codecs).
    pub progressive: bool,
    /// Primaries, transfer, matrix and full range when all three colour fields are specified (a `colr` `nclx` box then).
    pub colour: Option<(u16, u16, u16, bool)>,
}

/// The video sample entry with the `fiel` and `colr` boxes the reference muxer writes from its own stream parameters
/// (`mov_write_video_tag`: the codec configuration box, `fiel` for codecs but H.264, `colr` only when primaries, transfer
/// and matrix are all specified, then `clli`/`mdcv`, `pasp`, `clap`, `btrt`): the source's own `fiel` and `colr` are
/// replaced, the other boxes keep their order. An entry that does not parse is returned as it is.
pub fn with_video_boxes(entry: &[u8], meta: VideoEntryMeta) -> Vec<u8> {
    const CHILDREN: usize = 8 + 78;
    if !matches!(entry.get(4..8), Some(b"avc1" | b"avc3" | b"hvc1" | b"hev1" | b"av01")) {
        return entry.to_vec();
    }
    let mut kept: Vec<(&[u8], &[u8])> = Vec::new(); // (type, whole box)
    let mut at = CHILDREN;
    while at < entry.len() {
        let Some(size) = entry
            .get(at..at + 4)
            .and_then(|b| <[u8; 4]>::try_from(b).ok())
            .and_then(|b| usize::try_from(u32::from_be_bytes(b)).ok())
        else {
            return entry.to_vec();
        };
        let (Some(kind), Some(whole)) = (entry.get(at + 4..at + 8), entry.get(at..at.saturating_add(size))) else {
            return entry.to_vec();
        };
        if size < 8 {
            return entry.to_vec();
        }
        kept.push((kind, whole));
        at += size;
    }
    let mut new_boxes: Vec<Vec<u8>> = Vec::new();
    if !meta.h264 && meta.progressive {
        new_boxes.push([&[0, 0, 0, 10][..], b"fiel", &[1, 0]].concat());
    }
    if let Some((primaries, transfer, matrix, full_range)) = meta.colour {
        let mut colr = vec![0, 0, 0, 19];
        colr.extend_from_slice(b"colr");
        colr.extend_from_slice(b"nclx");
        for value in [primaries, transfer, matrix] {
            colr.extend_from_slice(&value.to_be_bytes());
        }
        colr.push(u8::from(full_range) << 7);
        new_boxes.push(colr);
    }
    let after_config = [
        &b"clli"[..],
        b"mdcv",
        b"amve",
        b"vexu",
        b"hfov",
        b"dvcC",
        b"dvvC",
        b"pasp",
        b"clap",
        b"btrt",
    ];
    let Some(head) = entry.get(..CHILDREN) else {
        return entry.to_vec();
    };
    let mut out = head.to_vec();
    let mut inserted = false;
    for (kind, whole) in &kept {
        if *kind == b"fiel" || *kind == b"colr" {
            continue;
        }
        if !inserted && after_config.contains(kind) {
            new_boxes.iter().for_each(|b| out.extend_from_slice(b));
            inserted = true;
        }
        out.extend_from_slice(whole);
    }
    if !inserted {
        new_boxes.iter().for_each(|b| out.extend_from_slice(b));
    }
    let size = u32::try_from(out.len()).unwrap_or(u32::MAX).to_be_bytes();
    put(&mut out, 0, &size);
    out
}

/// The bit rate the reference's demuxer states for an `ac-3` or `ec-3` entry, from its `dac3` (the bit rate code) or `dec3`
/// (`data_rate`, in kbit/s) box: what `movenc.c` writes into `btrt` (it uses `par->bit_rate`, which the demuxer set from
/// this box), where the container-derived average of the probe differs. `None` for other entries.
pub fn ac3_box_bit_rate(entry: &[u8]) -> Option<u64> {
    const AC3_KBPS: [u64; 19] = [
        32, 40, 48, 56, 64, 80, 96, 112, 128, 160, 192, 224, 256, 320, 384, 448, 512, 576, 640,
    ];
    let payload = |name: &[u8; 4], length: usize| {
        let (at, size) = config_box(entry, name)?;
        entry.get(at + 8..at + 8 + length.min(size - 8))
    };
    match entry.get(4..8)? {
        b"ac-3" => {
            let &[_, second, third] = payload(b"dac3", 3)? else {
                return None;
            };
            let code = (usize::from(second & 3) << 3) | usize::from(third >> 5);
            AC3_KBPS.get(code).map(|k| k * 1000)
        }
        b"ec-3" => {
            let &[first, second] = payload(b"dec3", 2)? else {
                return None;
            };
            Some(((u64::from(first) << 5) | u64::from(second >> 3)) * 1000)
        }
        _ => None,
    }
}

/// The `objectTypeIndication` of an `mp4a` entry's `DecoderConfigDescriptor` (`0x40` is MPEG-4 AAC, `0x6B` MP3, ...);
/// `None` for another entry or one without an `esds` that parses.
pub fn mp4a_object_type(entry: &[u8]) -> Option<u8> {
    if entry.get(4..8)? != b"mp4a" {
        return None;
    }
    let (at, size) = esds_box(entry)?;
    let body = entry.get(at + 8..at + size)?;
    // version and flags (4), the ES descriptor (tag 3, a length of up to four bytes, ES_ID, flags), then tag 4, its length.
    let mut i = 4;
    if *body.get(i)? != 3 {
        return None;
    }
    i += 1;
    while body.get(i)? & 0x80 != 0 {
        i += 1;
        if i > 8 {
            return None;
        }
    }
    i += 1 + 3; // the last length byte, ES_ID (2), flags (1)
    if *body.get(i)? != 4 {
        return None;
    }
    i += 1;
    while body.get(i)? & 0x80 != 0 {
        i += 1;
        if i > 16 {
            return None;
        }
    }
    body.get(i + 1).copied()
}

/// The `array_completeness` bit of the VPS, SPS and PPS arrays in an `hvc1`/`hev1` entry's `hvcC`: the reference sets it for
/// `hvc1` (the parameter sets are all in the record) and clears it for `hev1` (`ff_isom_write_hvcc`); other arrays (SEI)
/// are left as they are. An entry that does not parse is returned as it is.
pub fn with_hevc_array_completeness(entry: &[u8]) -> Vec<u8> {
    let mut out = entry.to_vec();
    let complete = match entry.get(4..8) {
        Some(b"hvc1") => true,
        Some(b"hev1") => false,
        _ => return out,
    };
    let Some(config) = entry
        .windows(4)
        .position(|w| w == b"hvcC")
        .and_then(|p| p.checked_sub(4))
    else {
        return out;
    };
    let Some(size) = entry
        .get(config..config + 4)
        .and_then(|b| <[u8; 4]>::try_from(b).ok())
        .and_then(|b| usize::try_from(u32::from_be_bytes(b)).ok())
    else {
        return out;
    };
    // The record starts after the 8-byte box header; 22 bytes of fields, then the array count.
    let record = config + 8;
    let end = (config + size).min(out.len());
    let Some(&count) = out.get(record + 22) else { return out };
    let mut at = record + 23;
    for _ in 0..count {
        let Some(&head) = out.get(at) else {
            return entry.to_vec();
        };
        let Some(nals) = out
            .get(at + 1..at + 3)
            .and_then(|b| <[u8; 2]>::try_from(b).ok())
            .map(u16::from_be_bytes)
        else {
            return entry.to_vec();
        };
        if matches!(head & 0x3F, 32..=34) {
            let flagged = if complete { head | 0x80 } else { head & 0x7F };
            put(&mut out, at, &[flagged]);
        }
        at += 3;
        for _ in 0..nals {
            let Some(length) = out
                .get(at..at + 2)
                .and_then(|b| <[u8; 2]>::try_from(b).ok())
                .map(|b| usize::from(u16::from_be_bytes(b)))
            else {
                return entry.to_vec();
            };
            at += 2 + length;
            if at > end {
                return entry.to_vec();
            }
        }
    }
    out
}

/// Overwrites the bytes at `at` (nothing when they are not there).
fn put(data: &mut [u8], at: usize, bytes: &[u8]) {
    if let Some(target) = data.get_mut(at..at + bytes.len()) {
        target.copy_from_slice(bytes);
    }
}

/// Sets buffer size 0 and the two bit rates in the `DecoderConfigDescriptor` of an `esds` body (after version and flags
/// come the `ES_Descriptor` (tag 3) and in it the `DecoderConfigDescriptor` (tag 4)).
fn patch_esds(body: &mut [u8], rate: [u8; 4]) {
    // A descriptor is a tag byte and a length of up to four 7-bit groups; returns where its content starts.
    let header = |body: &[u8], at: usize, tag: u8| -> Option<usize> {
        if *body.get(at)? != tag {
            return None;
        }
        let mut length_end = at + 1;
        while body.get(length_end)? & 0x80 != 0 && length_end < at + 4 {
            length_end += 1;
        }
        Some(length_end + 1)
    };
    let Some(after_es) = header(body, 4, 3) else { return };
    // ES_ID (2 bytes) and flags (1 byte); the stream-dependence, URL and OCR fields are not used by the muxer.
    let Some(config) = header(body, after_es + 3, 4) else {
        return;
    };
    // objectTypeIndication (1), streamType (1), bufferSizeDB (3), maxBitrate (4), avgBitrate (4)
    put(body, config + 2, &[0; 3]);
    put(body, config + 5, &rate);
    put(body, config + 9, &rate);
}

/// The 3x3 identity matrix in 16.16 / 2.30 fixed point, as the `mvhd` and `tkhd` boxes hold it.
const MATRIX: [u32; 9] = [0x0001_0000, 0, 0, 0, 0x0001_0000, 0, 0, 0, 0x4000_0000];

/// Packs three lowercase letters into the 15-bit `mdhd` language code.
fn pack_language(language: [u8; 3]) -> u16 {
    language.iter().fold(0u16, |acc, &b| (acc << 5) | u16::from(b - 0x60))
}

/// Writes `ftyp` and `moov`.
///
/// Fails when the values do not fit: no tracks or too many, a zero time scale or track ID, duplicate IDs, a language that
/// is not three lowercase letters, a sample entry that cannot be one.
pub fn write_init(config: &InitConfig) -> Result<Vec<u8>> {
    check(config)?;
    let mut out = write_ftyp(config.major_brand, config.minor_version, &config.compatible_brands)?;
    let mut buf = BoxBuf::new();
    buf.begin(b"moov");
    write_mvhd(&mut buf, config)?;
    for track in &config.tracks {
        write_trak(&mut buf, track)?;
    }
    buf.begin(b"mvex");
    for track in &config.tracks {
        buf.begin_full(b"trex", 0, 0);
        buf.u32(track.track_id);
        buf.u32(1); // default_sample_description_index
        buf.u32(0); // default_sample_duration
        buf.u32(0); // default_sample_size
        buf.u32(0); // default_sample_flags
        buf.end()?;
    }
    buf.end()?;
    buf.end()?;
    out.extend_from_slice(&buf.finish()?);
    Ok(out)
}

fn write_mvhd(buf: &mut BoxBuf, config: &InitConfig) -> Result<()> {
    let wide = u32::try_from(config.movie_duration).is_err();
    buf.begin_full(b"mvhd", u8::from(wide), 0);
    if wide {
        buf.u64(0);
        buf.u64(0);
        buf.u32(config.movie_timescale);
        buf.u64(config.movie_duration);
    } else {
        buf.u32(0); // creation time
        buf.u32(0); // modification time
        buf.u32(config.movie_timescale);
        buf.u32(config.movie_duration as u32);
    }
    buf.u32(0x0001_0000); // rate 1.0
    buf.u16(0x0100); // volume 1.0
    buf.zeros(10);
    for value in MATRIX {
        buf.u32(value);
    }
    buf.zeros(24);
    // `mov_write_mvhd_tag` in libavformat/movenc.c: with `empty_moov` (every fragmented init segment) the largest track ID
    // is taken as 1, so the next track ID is always 2, whatever the tracks' IDs are.
    buf.u32(2);
    buf.end()
}

fn write_trak(buf: &mut BoxBuf, track: &TrackInit) -> Result<()> {
    buf.begin(b"trak");
    // tkhd: enabled and in movie; the duration is in movie ticks (0 for fragmented files).
    buf.begin_full(b"tkhd", 0, 3);
    buf.u32(0);
    buf.u32(0);
    buf.u32(track.track_id);
    buf.u32(0);
    buf.u32(0); // duration: unknown in a fragmented file
    buf.zeros(8);
    buf.u16(0); // layer
    buf.u16(u16::from(track.handler == Handler::Audio)); // alternate group: the audio tracks are alternatives, as the reference muxer sets it
    buf.u16(if track.handler == Handler::Audio { 0x0100 } else { 0 });
    buf.u16(0);
    for value in MATRIX {
        buf.u32(value);
    }
    buf.u32((u32::from(track.width) << 16) | u32::from(track.width_fraction));
    buf.u32(u32::from(track.height) << 16);
    buf.end()?;

    if !track.edits.is_empty() {
        buf.begin(b"edts");
        write_elst(buf, &track.edits)?;
        buf.end()?;
    }

    buf.begin(b"mdia");
    buf.begin_full(b"mdhd", 0, 0);
    buf.u32(0);
    buf.u32(0);
    buf.u32(track.timescale);
    buf.u32(u32::try_from(track.duration).map_err(|_| WriteError::new("media duration needs a 64-bit mdhd"))?);
    buf.u16(pack_language(track.language));
    buf.u16(0);
    buf.end()?;

    buf.begin_full(b"hdlr", 0, 0);
    buf.u32(0);
    buf.bytes(track.handler.code());
    buf.zeros(12);
    buf.bytes(track.handler.name());
    buf.end()?;

    buf.begin(b"minf");
    match track.handler {
        Handler::Video => {
            buf.begin_full(b"vmhd", 0, 1);
            buf.zeros(8); // graphics mode and opcolor
            buf.end()?;
        }
        Handler::Audio => {
            buf.begin_full(b"smhd", 0, 0);
            buf.zeros(4); // balance and reserved
            buf.end()?;
        }
        Handler::Subtitle => {
            buf.begin_full(b"sthd", 0, 0);
            buf.end()?;
        }
    }
    buf.begin(b"dinf");
    buf.begin_full(b"dref", 0, 0);
    buf.u32(1);
    buf.begin_full(b"url ", 0, 1); // media data is in the same file
    buf.end()?;
    buf.end()?;
    buf.end()?;
    buf.begin(b"stbl");
    buf.begin_full(b"stsd", 0, 0);
    buf.u32(1);
    buf.bytes(&track.sample_entry);
    buf.end()?;
    for table in [b"stts", b"stsc"] {
        buf.begin_full(table, 0, 0);
        buf.u32(0);
        buf.end()?;
    }
    buf.begin_full(b"stsz", 0, 0);
    buf.u32(0);
    buf.u32(0);
    buf.end()?;
    buf.begin_full(b"stco", 0, 0);
    buf.u32(0);
    buf.end()?;
    buf.end()?; // stbl
    buf.end()?; // minf
    buf.end()?; // mdia
    buf.end() // trak
}

fn write_elst(buf: &mut BoxBuf, edits: &[Edit]) -> Result<()> {
    let wide = edits
        .iter()
        .any(|e| u32::try_from(e.segment_duration).is_err() || i32::try_from(e.media_time).is_err());
    buf.begin_full(b"elst", u8::from(wide), 0);
    buf.u32(edits.len() as u32); // at most MAX_INDEX_ENTRIES: checked by the caller's validation
    for edit in edits {
        if wide {
            buf.u64(edit.segment_duration);
            buf.u64(edit.media_time as u64);
        } else {
            buf.u32(edit.segment_duration as u32);
            buf.u32(edit.media_time as i32 as u32);
        }
        buf.u32(edit.media_rate);
    }
    buf.end()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn pack_language_is_the_mdhd_code() {
        assert_eq!(pack_language(*b"und"), 0x55C4);
        assert_eq!(pack_language(*b"eng"), 0x15C7);
    }

    fn hevc_entry(name: &[u8; 4], completeness: u8) -> Vec<u8> {
        let mut entry = vec![0, 0, 0, 0];
        entry.extend_from_slice(name);
        entry.extend_from_slice(&[0; 78]);
        let mut record = vec![1; 22];
        record.push(2); // two arrays: an SPS (33) and an SEI (39)
        record.extend_from_slice(&[completeness | 33, 0, 1, 0, 2, 0x42, 0x01]);
        record.extend_from_slice(&[39, 0, 1, 0, 2, 0x4E, 0x01]);
        entry.extend_from_slice(&u32::try_from(record.len() + 8).expect("small").to_be_bytes());
        entry.extend_from_slice(b"hvcC");
        entry.extend_from_slice(&record);
        let size = u32::try_from(entry.len()).expect("small").to_be_bytes();
        entry[..4].copy_from_slice(&size);
        entry
    }

    #[test]
    fn with_hevc_array_completeness_sets_it_for_hvc1_clears_it_for_hev1_and_leaves_sei() {
        let at = 86 + 8 + 23; // the first array's header byte
        let hvc1 = with_hevc_array_completeness(&hevc_entry(b"hvc1", 0));
        assert_eq!(hvc1[at], 0x80 | 33);
        assert_eq!(hvc1[at + 3 + 4], 39, "the SEI array is untouched");
        let hev1 = with_hevc_array_completeness(&hevc_entry(b"hev1", 0x80));
        assert_eq!(hev1[at], 33);
        // Not HEVC, or cut: returned as it is.
        let avc = hevc_entry(b"avc1", 0);
        assert_eq!(with_hevc_array_completeness(&avc), avc);
        let cut = &hevc_entry(b"hvc1", 0)[..86 + 8 + 25];
        assert_eq!(with_hevc_array_completeness(cut), cut);
    }

    #[test]
    fn with_video_boxes_writes_fiel_and_colr_in_the_reference_order_and_drops_the_sources() {
        let mut entry = hevc_entry(b"hvc1", 0x80);
        for extra in [
            &[0, 0, 0, 10, b'f', b'i', b'e', b'l', 2, 0][..],
            &[0, 0, 0, 16, b'p', b'a', b's', b'p', 0, 0, 0, 1, 0, 0, 0, 1],
        ] {
            entry.extend_from_slice(extra);
        }
        let size = u32::try_from(entry.len()).expect("small").to_be_bytes();
        entry[..4].copy_from_slice(&size);
        let meta = VideoEntryMeta {
            h264: false,
            progressive: true,
            colour: Some((1, 1, 1, false)),
        };
        let out = with_video_boxes(&entry, meta);
        let names: Vec<&[u8]> = {
            let mut found = Vec::new();
            let mut at = 86;
            while at + 8 <= out.len() {
                let size = usize::try_from(u32::from_be_bytes(out[at..at + 4].try_into().expect("4"))).expect("fits");
                found.push(&out[at + 4..at + 8]);
                at += size;
            }
            found
        };
        assert_eq!(names, [&b"hvcC"[..], b"fiel", b"colr", b"pasp"]);
        let fiel = out.windows(4).position(|w| w == b"fiel").expect("fiel");
        assert_eq!(
            &out[fiel + 4..fiel + 6],
            &[1, 0],
            "progressive, the source's two-field box is replaced"
        );
        assert_eq!(u32::from_be_bytes(out[..4].try_into().expect("4")) as usize, out.len());
        // H.264: no `fiel`; unspecified colour: no `colr`.
        let h264 = with_video_boxes(
            &entry,
            VideoEntryMeta {
                h264: true,
                progressive: true,
                colour: None,
            },
        );
        assert!(!h264.windows(4).any(|w| w == b"fiel" || w == b"colr"));
    }

    #[test]
    fn audio_entry_lookups_walk_the_child_boxes_and_ignore_fourcc_bytes_inside_other_boxes() {
        // D19 T44-a: four bytes that spell a box name inside another box's data are not that box.
        let boxed = |name: &[u8; 4], payload: &[u8]| {
            let mut b = ((payload.len() + 8) as u32).to_be_bytes().to_vec();
            b.extend_from_slice(name);
            b.extend_from_slice(payload);
            b
        };
        let entry = |fourcc: &[u8; 4], children: &[Vec<u8>]| {
            let mut e = vec![0, 0, 0, 0];
            e.extend_from_slice(fourcc);
            e.extend_from_slice(&[0; 28]);
            for c in children {
                e.extend_from_slice(c);
            }
            let size = (e.len() as u32).to_be_bytes();
            e[..4].copy_from_slice(&size);
            e
        };
        let decoy_dac3 = boxed(b"free", &[b'd', b'a', b'c', b'3', 0xFF, 0xFF, 0xFF]);
        let real_dac3 = boxed(b"dac3", &[0x10, 0x11, 0x00]);
        // Only the decoy: no bit rate. Decoy first, then the real box: the real one counts (code 8 = 128 kbit/s).
        assert_eq!(
            ac3_box_bit_rate(&entry(b"ac-3", std::slice::from_ref(&decoy_dac3))),
            None
        );
        assert_eq!(
            ac3_box_bit_rate(&entry(b"ac-3", &[decoy_dac3.clone(), real_dac3])),
            Some(128_000)
        );
        // An `esds` decoy inside a `free` box before the real one: the ES_ID and the object type come from the real one.
        let decoy_esds = boxed(
            b"free",
            &[b'e', b's', b'd', b's', 0, 0, 0, 0, 3, 0x80, 0x80, 0x80, 22, 0xAA, 0xAA],
        );
        let esds_body = [
            0, 0, 0, 0, 3, 0x80, 0x80, 0x80, 25, 0, 1, 0, 4, 0x80, 0x80, 0x80, 17, 0x40, 0x15,
        ];
        let real_esds = boxed(b"esds", &esds_body);
        let mp4a = entry(b"mp4a", &[decoy_esds, real_esds]);
        assert_eq!(mp4a_object_type(&mp4a), Some(0x40));
        let patched = with_es_id(&mp4a, 2);
        const BOX_HEADER_LEN: usize = 8;
        const FULL_BOX_HEADER_LEN: usize = 4;
        const ES_DESCRIPTOR_HEADER_LEN: usize = 5;
        let (esds_at, esds_size) = esds_box(&patched).expect("real esds box");
        assert_eq!(patched.get(esds_at + 4..esds_at + 8), Some(b"esds".as_slice()));
        assert!(esds_size >= BOX_HEADER_LEN);
        let at = esds_at + BOX_HEADER_LEN + FULL_BOX_HEADER_LEN + ES_DESCRIPTOR_HEADER_LEN;
        assert_eq!(
            patched.get(at..at + 2),
            Some([0, 2].as_slice()),
            "ES_ID of the real esds"
        );
        let children = audio_children_start(&patched).expect("audio children");
        let (decoy_at, decoy_size) = child_box(&patched, children, b"free").expect("decoy free box");
        assert_eq!(
            patched.get(decoy_at..decoy_at + decoy_size),
            mp4a.get(decoy_at..decoy_at + decoy_size),
            "the decoy is untouched"
        );
        // Boxes that do not parse (a size past the end): nothing is found.
        let mut broken = entry(b"mp4a", &[]);
        broken.extend_from_slice(&[0, 0, 1, 0, b'e', b's', b'd', b's']);
        assert_eq!(mp4a_object_type(&broken), None);
    }

    #[test]
    fn ac3_box_bit_rate_reads_the_dac3_code_and_the_dec3_data_rate() {
        let mut ac3 = vec![0, 0, 0, 0, b'a', b'c', b'-', b'3'];
        ac3.extend_from_slice(&[0; 28]);
        ac3.extend_from_slice(&[0, 0, 0, 11, b'd', b'a', b'c', b'3', 0x10, 0x11, 0x00]);
        assert_eq!(ac3_box_bit_rate(&ac3), Some(128_000), "bit_rate_code 8");
        let mut eac3 = vec![0, 0, 0, 0, b'e', b'c', b'-', b'3'];
        eac3.extend_from_slice(&[0; 28]);
        eac3.extend_from_slice(&[0, 0, 0, 13, b'd', b'e', b'c', b'3', 0x04, 0x00, 0x20, 0x04, 0x00]);
        assert_eq!(ac3_box_bit_rate(&eac3), Some(128_000), "data_rate 128");
        assert_eq!(ac3_box_bit_rate(&[0, 0, 0, 8, b'm', b'p', b'4', b'a']), None);
    }

    #[test]
    fn mp4a_object_type_reads_the_decoder_config_descriptor() {
        let mut aac = vec![0, 0, 0, 0, b'm', b'p', b'4', b'a'];
        aac.extend_from_slice(&[0; 28]);
        aac.extend_from_slice(&[0, 0, 0, 0, b'e', b's', b'd', b's', 0, 0, 0, 0]);
        aac.extend_from_slice(&[3, 0x80, 0x80, 0x80, 0x25, 0, 2, 0]);
        aac.extend_from_slice(&[4, 0x80, 0x80, 0x80, 0x17, 0x40, 0x15]);
        let esds_size = u32::try_from(aac.len() - 36).expect("small").to_be_bytes();
        aac[36..40].copy_from_slice(&esds_size);
        assert_eq!(mp4a_object_type(&aac), Some(0x40));
        let at = aac.len() - 2;
        aac[at] = 0x6B;
        assert_eq!(mp4a_object_type(&aac), Some(0x6B), "MP3 behind an mp4a entry");
        assert_eq!(mp4a_object_type(&aac[..aac.len() - 4]), None, "cut short");
    }

    #[test]
    fn with_es_id_writes_the_output_track_id_into_the_esds() {
        let mut aac = vec![0, 0, 0, 0, b'm', b'p', b'4', b'a'];
        aac.extend_from_slice(&[0; 28]);
        aac.extend_from_slice(&[
            0, 0, 0, 20, b'e', b's', b'd', b's', 0, 0, 0, 0, 3, 0x80, 0x80, 0x80, 5, 0, 3, 0, 4, 0,
        ]);
        let patched = with_es_id(&aac, 2);
        assert_eq!(patched.get(36 + 8 + 4 + 5..36 + 8 + 4 + 7), Some(&[0, 2][..]));
        assert_eq!(patched.len(), aac.len());
        // Not an `mp4a`, or cut short: returned as it is.
        assert_eq!(with_es_id(&[1, 2, 3], 2), vec![1, 2, 3]);
    }

    #[test]
    fn with_bit_rate_sets_buffer_zero_and_both_rates_in_btrt_and_esds() {
        // avc1: 78 bytes of fields after the header, then a btrt box with buffer 7, max 9, avg 8.
        let mut avc = vec![0, 0, 0, 0, b'a', b'v', b'c', b'1'];
        avc.extend_from_slice(&[0; 78]);
        avc.extend_from_slice(&[0, 0, 0, 20, b'b', b't', b'r', b't', 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0, 8]);
        let patched = with_bit_rate(&avc, 53_400);
        assert_eq!(
            patched.get(86 + 8..),
            Some(&[0, 0, 0, 0, 0, 0, 0xD0, 0x98, 0, 0, 0xD0, 0x98][..])
        );
        assert_eq!(patched.len(), avc.len());
        // mp4a: 28 bytes of fields, then esds with ES (3) and DecoderConfig (4) descriptors.
        let mut aac = vec![0, 0, 0, 0, b'm', b'p', b'4', b'a'];
        aac.extend_from_slice(&[0; 28]);
        let esds: Vec<u8> = [
            &[0u8, 0, 0, 0][..],
            &[3, 0x80, 0x80, 0x80, 21, 0, 2, 0],
            &[
                4, 0x80, 0x80, 0x80, 17, 0x40, 0x15, 0, 0, 5, 0, 0, 125, 0, 0, 0, 108, 59,
            ],
        ]
        .concat();
        aac.extend_from_slice(&(8 + esds.len() as u32).to_be_bytes());
        aac.extend_from_slice(b"esds");
        aac.extend_from_slice(&esds);
        let patched = with_bit_rate(&aac, 27_707);
        let at = 36 + 8 + 4 + 5 + 3 + 5 + 2;
        assert_eq!(
            patched.get(at..at + 11),
            Some(&[0, 0, 0, 0, 0, 108, 59, 0, 0, 108, 59][..])
        );
    }

    #[test]
    fn with_bit_rate_writes_a_quicktime_ac3_entry_as_version_0_with_its_dac3() {
        fn hex(text: &str) -> Vec<u8> {
            (0..text.len())
                .step_by(2)
                .filter_map(|i| text.get(i..i + 2).and_then(|b| u8::from_str_radix(b, 16).ok()))
                .collect()
        }
        // A MOV's sound description version 1 with `wave` (`frma`, `dac3`, terminator) and `chan`, and the entry the
        // reference wrote for it into `init.mp4` (VID-04).
        let quicktime = hex(concat!(
            "0000007361632d330000000000000001000100000000000000020010fffe0000bb80000000000000000000000000000000000002",
            "00000027776176650000000c66726d6161632d330000000b646163331011400000000800000000000000186368616e0000000000",
            "6500020000000000000000"
        ));
        let reference = hex(concat!(
            "0000004361632d33000000000000000100000000000000000002001000000000bb8000000000000b646163331011400000001462",
            "747274000000000002ee000002ee00"
        ));
        assert_eq!(ac3_box_bit_rate(&quicktime), Some(192_000));
        assert_eq!(with_bit_rate(&quicktime, 192_000), reference);
    }

    #[test]
    fn with_bit_rate_leaves_other_entries_and_broken_ones_alone() {
        let text = [0, 0, 0, 16, b't', b'x', b'3', b'g', 0, 0, 0, 0, 0, 0, 0, 0];
        assert_eq!(with_bit_rate(&text, 1), text);
        // An entry without a `btrt` gets one at its end, and its size grows by 20.
        let mut plain = vec![0, 0, 0, 0, b'a', b'v', b'c', b'1'];
        plain.extend_from_slice(&[0; 78]);
        let size = u32::try_from(plain.len()).expect("small").to_be_bytes();
        plain[..4].copy_from_slice(&size);
        let grown = with_bit_rate(&plain, 53_400);
        assert_eq!(grown.len(), plain.len() + 20);
        assert_eq!(
            grown.get(..4),
            Some(&u32::try_from(grown.len()).expect("small").to_be_bytes()[..])
        );
        assert_eq!(
            grown.get(plain.len()..),
            Some(
                &[
                    0, 0, 0, 20, b'b', b't', b'r', b't', 0, 0, 0, 0, 0, 0, 0xD0, 0x98, 0, 0, 0xD0, 0x98
                ][..]
            )
        );
        // No rate, no `btrt`.
        assert_eq!(with_bit_rate(&plain, 0), plain);
        // Every prefix of a video entry with a btrt: no panic.
        let mut avc = vec![0, 0, 0, 0, b'a', b'v', b'c', b'1'];
        avc.extend_from_slice(&[0; 78]);
        avc.extend_from_slice(&[0, 0, 0, 20, b'b', b't', b'r', b't', 0, 0, 0, 7, 0, 0, 0, 9, 0, 0, 0, 8]);
        for len in 0..avc.len() {
            let _ = with_bit_rate(&avc[..len], 1);
        }
    }

    #[test]
    fn handlers_have_distinct_codes_and_nul_terminated_names() {
        for handler in [Handler::Video, Handler::Audio, Handler::Subtitle] {
            assert_eq!(handler.name().last(), Some(&0));
            assert_eq!(handler.code().len(), 4);
        }
    }

    proptest::proptest! {
        #[test]
        fn random_bytes_never_panic_or_stall_in_child_box_walks(data in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let from = data.len() / 2;
            let _ = child_box(&data, from, b"esds");
            let _ = esds_box(&data);
        }
    }
}
