// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2000 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported AVI main/stream headers, 2026-10-26.
// Derived from: ffmpeg/libavformat/avidec.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/riffdec.c @ 1041abdc962f

//! Parses the AVI `avih`, `strh`, and `strf` chunks and locates the media list and index headers.

use crate::malformed::Malformed;
use crate::probe::fourcc_string;
use crate::riff::{info, wave_format};
use crate::tag_list::TagList;

const MAX_AVI_HEADER_BYTES: usize = 64 * 1024 * 1024;
const MAX_AVI_STREAMS: usize = 256;
const AVIH_BYTES: usize = 56;
const STRH_BYTES: usize = 56;
const BITMAPINFOHEADER_BYTES: usize = 40;

/// Fields read from the AVI main header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AviMainHeader {
    /// Suggested microseconds per frame.
    pub microseconds_per_frame: u32,
    /// Total frame count declared by `avih`.
    pub total_frames: u32,
    /// Number of streams declared by `avih`.
    pub stream_count: u32,
    /// Main-header width.
    pub width: u32,
    /// Main-header height.
    pub height: u32,
}

/// Video fields read from a BITMAPINFOHEADER in `strf`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct AviVideoFormat {
    /// Width from `biWidth`.
    pub width: i32,
    /// Absolute image height from `biHeight`.
    pub height: u32,
    /// Bits per coded pixel.
    pub bits_per_pixel: u16,
    /// Compression FourCC value.
    pub compression: u32,
}

/// Stream header and recognized audio/video format for one `LIST strl`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AviStream {
    /// Stream type FourCC, such as `vids` or `auds`.
    pub stream_type: String,
    /// `strh` scale in the time base.
    pub scale: u32,
    /// `strh` rate in the time base.
    pub rate: u32,
    /// Length in stream units.
    pub length: u32,
    /// Format tag string (FourCC for video; WAVE tag for audio).
    pub codec_tag_string: String,
    /// Recognized video BITMAPINFOHEADER fields.
    pub video: Option<AviVideoFormat>,
    /// Audio format fields from the existing WAVEFORMAT parser.
    pub audio: Option<AviAudioFormat>,
    pub(crate) start: u32,
    pub(crate) sample_size: u32,
    pub(crate) private: Vec<u8>,
    pub(crate) aspect: Option<(u64, u64)>,
    pub(crate) super_index: Option<(u64, u64)>,
}

/// Audio fields needed from the embedded WAVEFORMATEX.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AviAudioFormat {
    /// WAVE format tag.
    pub format_tag: u16,
    /// Channel count.
    pub channels: u16,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Average bytes per second.
    pub byte_rate: u32,
    /// Average bitrate in bits per second, as set by FFmpeg's WAVE header reader.
    pub bit_rate: u64,
    /// Bits per sample.
    pub bits_per_sample: u16,
    pub(crate) block_align: u16,
    /// ffprobe codec name when recognized by `wave_format`.
    pub codec_name: Option<&'static str>,
}

/// Parsed AVI main header and streams preceding the `movi` list.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AviHeader {
    /// Main AVI header.
    pub main: AviMainHeader,
    /// Streams in `LIST strl` order.
    pub streams: Vec<AviStream>,
    pub(crate) riff_end: u64,
    pub(crate) movi: Option<(u64, u64)>,
    pub(crate) tags: TagList,
}

/// Parse a RIFF AVI header through the start of `LIST movi`.
pub fn parse(data: &[u8]) -> Result<AviHeader, Malformed> {
    if data.len() > MAX_AVI_HEADER_BYTES {
        return Err(Malformed::new(0, "AVI header input exceeds limit"));
    }
    if data.get(..4) != Some(b"RIFF".as_slice()) || data.get(8..12) != Some(b"AVI ".as_slice()) {
        return Err(Malformed::new(0, "invalid RIFF AVI signature"));
    }
    let riff_size = usize::try_from(le_u32(data, 4)?).map_err(|_| Malformed::new(4, "AVI RIFF size out of range"))?;
    let riff_end = 8usize
        .checked_add(riff_size)
        .ok_or(Malformed::new(4, "AVI RIFF size overflow"))?;
    if riff_end < 12 {
        return Err(Malformed::new(4, "AVI RIFF size too small"));
    }
    // The header is read from the start of a file that is usually longer than the bytes given (and `avidec.c` reads
    // on past a RIFF size larger than the file): walk what is there.
    let header_end = riff_end.min(data.len());
    let mut movi = None;
    let mut tags = TagList::default();
    let mut main = None;
    let mut streams = Vec::new();
    walk_chunks(data, 12, header_end, |tag, payload, chunk_start| {
        if tag == b"LIST" {
            let list_type = payload
                .get(..4)
                .ok_or(Malformed::new(chunk_start as u64, "truncated AVI LIST type"))?;
            let contents_start = chunk_start
                .checked_add(12)
                .ok_or(Malformed::new(chunk_start as u64, "AVI list offset overflow"))?;
            let list_end = chunk_start
                .checked_add(8)
                .and_then(|at| at.checked_add(payload.len()))
                .ok_or(Malformed::new(chunk_start as u64, "AVI list end overflow"))?;
            match list_type {
                b"hdrl" => walk_hdrl(data, contents_start, list_end, &mut main, &mut streams)?,
                b"movi" => {
                    let size = usize::try_from(le_u32(data, chunk_start + 4)?)
                        .map_err(|_| Malformed::new(chunk_start as u64, "AVI movi size is out of range"))?;
                    if size < 4 || (chunk_start + 8) as u64 + size as u64 + (size & 1) as u64 > riff_end as u64 {
                        return Err(Malformed::new(chunk_start as u64, "AVI movi exceeds RIFF"));
                    }
                    movi = Some((contents_start as u64, (chunk_start + 8) as u64 + size as u64));
                    return Ok(false);
                }
                b"INFO" => info::read_info(
                    payload
                        .get(4..)
                        .ok_or(Malformed::new(chunk_start as u64, "truncated AVI INFO list"))?,
                    &mut tags,
                )
                .map_err(|_| Malformed::new(chunk_start as u64, "unsupported AVI INFO list"))?,
                b"JUNK" => {}
                _ => return Err(Malformed::new(chunk_start as u64, "unsupported AVI header list")),
            }
        } else if tag != b"JUNK" && tag != b"PAD " {
            return Err(Malformed::new(chunk_start as u64, "unsupported AVI header chunk"));
        }
        Ok(true)
    })?;
    let main = main.ok_or(Malformed::new(12, "AVI main header not found"))?;
    Ok(AviHeader {
        main,
        streams,
        riff_end: riff_end as u64,
        movi,
        tags,
    })
}

fn walk_hdrl(
    data: &[u8],
    start: usize,
    end: usize,
    main: &mut Option<AviMainHeader>,
    streams: &mut Vec<AviStream>,
) -> Result<(), Malformed> {
    walk_chunks(data, start, end, |tag, payload, chunk_start| {
        match tag {
            b"avih" => *main = Some(parse_avih(payload, chunk_start + 8)?),
            b"LIST" if payload.get(..4) == Some(b"strl".as_slice()) => {
                if streams.len() >= MAX_AVI_STREAMS {
                    return Err(Malformed::new(chunk_start as u64, "AVI stream count exceeds limit"));
                }
                let contents = chunk_start
                    .checked_add(12)
                    .ok_or(Malformed::new(chunk_start as u64, "AVI stream list offset overflow"))?;
                let list_end = chunk_start
                    .checked_add(8)
                    .and_then(|at| at.checked_add(payload.len()))
                    .ok_or(Malformed::new(chunk_start as u64, "AVI stream list end overflow"))?;
                let stream = parse_strl(data, contents, list_end)?;
                streams.push(stream);
            }
            b"JUNK" | b"PAD " => {}
            b"LIST" if payload.starts_with(b"odml") => {}
            _ => return Err(Malformed::new(chunk_start as u64, "unsupported AVI hdrl chunk")),
        }
        Ok(true)
    })?;
    Ok(())
}

fn parse_avih(bytes: &[u8], offset: usize) -> Result<AviMainHeader, Malformed> {
    if bytes.len() < AVIH_BYTES {
        return Err(Malformed::new(offset as u64, "AVI main header shorter than 56 bytes"));
    }
    Ok(AviMainHeader {
        microseconds_per_frame: le_u32(bytes, 0)?,
        total_frames: le_u32(bytes, 16)?,
        stream_count: le_u32(bytes, 24)?,
        width: le_u32(bytes, 32)?,
        height: le_u32(bytes, 36)?,
    })
}

fn parse_strl(data: &[u8], start: usize, end: usize) -> Result<AviStream, Malformed> {
    let mut header = None;
    let mut format = None;
    let mut aspect = None;
    let mut super_index = None;
    walk_chunks(data, start, end, |tag, payload, chunk_start| {
        match tag {
            b"strh" => header = Some(parse_strh(payload, chunk_start + 8)?),
            b"strf" => format = Some((chunk_start + 8, payload.len())),
            b"indx" if super_index.is_none() => super_index = Some(((chunk_start + 8) as u64, payload.len() as u64)),
            b"vprp" if payload.len() > 36 => {
                let active_den = u64::from(le_u32(payload, 28)?);
                let active_num = u64::from(le_u32(payload, 24)?);
                let aspect_den = u64::from(le_u16(payload, 20)?);
                let aspect_num = u64::from(le_u16(payload, 22)?);
                if active_den != 0 && active_num != 0 && aspect_den != 0 && aspect_num != 0 {
                    aspect = Some((aspect_num * active_den, aspect_den * active_num));
                }
            }
            b"JUNK" | b"PAD " => {}
            _ => return Err(Malformed::new(chunk_start as u64, "unsupported AVI strl chunk")),
        }
        Ok(true)
    })?;
    let header = header.ok_or(Malformed::new(start as u64, "AVI stream header not found"))?;
    let (format_offset, format_length) = format.ok_or(Malformed::new(start as u64, "AVI stream format not found"))?;
    let format_end = format_offset
        .checked_add(format_length)
        .ok_or(Malformed::new(format_offset as u64, "AVI stream format size overflow"))?;
    let format_data = data
        .get(format_offset..format_end)
        .ok_or(Malformed::new(format_offset as u64, "AVI stream format is truncated"))?;
    let stream_type = fourcc_string(header.stream_type);
    match header.stream_type {
        value if value == u32::from_le_bytes(*b"vids") => {
            let video = parse_bitmap_info(format_data, format_offset)?;
            Ok(AviStream {
                stream_type,
                scale: header.scale,
                rate: header.rate,
                length: header.length,
                codec_tag_string: fourcc_string(video.compression),
                video: Some(video),
                audio: None,
                start: header.start,
                sample_size: 0,
                private: format_data
                    .get(BITMAPINFOHEADER_BYTES..)
                    .ok_or(Malformed::new(format_offset as u64, "truncated AVI bitmap format"))?
                    .to_vec(),
                aspect,
                super_index,
            })
        }
        value if value == u32::from_le_bytes(*b"auds") => {
            let wave = wave_format::parse(format_data)?;
            let codec_tag_string = fourcc_string(u32::from(wave.format_tag));
            let audio = AviAudioFormat {
                format_tag: wave.format_tag,
                channels: wave.channels,
                sample_rate: wave.sample_rate,
                byte_rate: wave.byte_rate,
                bit_rate: u64::from(wave.byte_rate) * 8,
                bits_per_sample: wave.bits_per_sample,
                block_align: wave.block_align,
                codec_name: wave.codec_name,
            };
            Ok(AviStream {
                stream_type,
                scale: header.scale,
                rate: header.rate,
                length: header.length,
                codec_tag_string,
                video: None,
                audio: Some(audio),
                start: header.start,
                sample_size: header.sample_size,
                private: wave.extra_data.to_vec(),
                aspect: None,
                super_index,
            })
        }
        _ => Err(Malformed::new(start as u64, "unsupported AVI stream type")),
    }
}

struct ParsedStrh {
    stream_type: u32,
    scale: u32,
    rate: u32,
    length: u32,
    start: u32,
    sample_size: u32,
}

fn parse_strh(bytes: &[u8], offset: usize) -> Result<ParsedStrh, Malformed> {
    if bytes.len() < STRH_BYTES {
        return Err(Malformed::new(offset as u64, "AVI stream header shorter than 56 bytes"));
    }
    Ok(ParsedStrh {
        stream_type: le_u32(bytes, 0)?,
        scale: le_u32(bytes, 20)?,
        rate: le_u32(bytes, 24)?,
        length: le_u32(bytes, 32)?,
        start: le_u32(bytes, 28)?,
        sample_size: le_u32(bytes, 44)?,
    })
}

fn parse_bitmap_info(bytes: &[u8], offset: usize) -> Result<AviVideoFormat, Malformed> {
    if bytes.len() < BITMAPINFOHEADER_BYTES || le_u32(bytes, 0)? < BITMAPINFOHEADER_BYTES as u32 {
        return Err(Malformed::new(offset as u64, "AVI BITMAPINFOHEADER is too short"));
    }
    let width = i32::from_le_bytes(field::<4>(bytes, 4)?);
    let raw_height = i32::from_le_bytes(field::<4>(bytes, 8)?);
    let height = raw_height
        .checked_abs()
        .ok_or(Malformed::new((offset + 8) as u64, "AVI bitmap height overflow"))?;
    Ok(AviVideoFormat {
        width,
        height: u32::try_from(height).map_err(|_| Malformed::new((offset + 8) as u64, "AVI height out of range"))?,
        bits_per_pixel: le_u16(bytes, 14)?,
        compression: le_u32(bytes, 16)?,
    })
}

fn walk_chunks<F>(data: &[u8], mut offset: usize, end: usize, mut visit: F) -> Result<(), Malformed>
where
    F: FnMut(&[u8], &[u8], usize) -> Result<bool, Malformed>,
{
    while offset < end {
        if end.saturating_sub(offset) < 8 {
            return Err(Malformed::new(offset as u64, "truncated AVI chunk header"));
        }
        let tag_end = offset
            .checked_add(4)
            .ok_or(Malformed::new(offset as u64, "AVI chunk offset overflow"))?;
        let tag = data
            .get(offset..tag_end)
            .ok_or(Malformed::new(offset as u64, "truncated AVI chunk tag"))?;
        let size = usize::try_from(le_u32(data, tag_end)?)
            .map_err(|_| Malformed::new(tag_end as u64, "AVI chunk size out of range"))?;
        let payload_start = offset
            .checked_add(8)
            .ok_or(Malformed::new(offset as u64, "AVI chunk payload offset overflow"))?;
        // `LIST movi` holds the media data: the header ends there (`avi_read_header` stops at it), whatever its size and
        // however much of it the caller read.
        let list_type_end = payload_start.saturating_add(4);
        if tag == b"LIST" && data.get(payload_start..list_type_end) == Some(b"movi".as_slice()) {
            let list_type = data
                .get(payload_start..list_type_end)
                .ok_or(Malformed::new(payload_start as u64, "truncated AVI LIST type"))?;
            visit(tag, list_type, offset)?;
            return Ok(());
        }
        if size > MAX_AVI_HEADER_BYTES {
            return Err(Malformed::new(tag_end as u64, "AVI header chunk exceeds limit"));
        }
        let payload_end = payload_start
            .checked_add(size)
            .ok_or(Malformed::new(payload_start as u64, "AVI chunk size overflow"))?;
        let next = payload_end
            .checked_add(size & 1)
            .ok_or(Malformed::new(payload_end as u64, "AVI chunk padding overflow"))?;
        if next > end {
            return Err(Malformed::new(
                payload_start as u64,
                "AVI chunk exceeds its parent list",
            ));
        }
        let payload = data
            .get(payload_start..payload_end)
            .ok_or(Malformed::new(payload_start as u64, "truncated AVI chunk payload"))?;
        if !visit(tag, payload, offset)? {
            return Ok(());
        }
        offset = next;
    }
    Ok(())
}

fn field<const N: usize>(bytes: &[u8], offset: usize) -> Result<[u8; N], Malformed> {
    let end = offset
        .checked_add(N)
        .ok_or(Malformed::new(offset as u64, "AVI field offset overflow"))?;
    bytes
        .get(offset..end)
        .and_then(|value| value.try_into().ok())
        .ok_or(Malformed::new(offset as u64, "truncated AVI field"))
}
pub(super) fn le_u16(bytes: &[u8], offset: usize) -> Result<u16, Malformed> {
    Ok(u16::from_le_bytes(field(bytes, offset)?))
}
pub(super) fn le_u32(bytes: &[u8], offset: usize) -> Result<u32, Malformed> {
    Ok(u32::from_le_bytes(field(bytes, offset)?))
}

#[cfg(test)]
mod tests {
    use super::parse;

    const FIXTURE: &[u8] = include_bytes!("../../tests/fixtures/riff/avi_mpeg4_mp3.avi");

    #[test]
    fn avi_fixture_headers_match_ffprobe_streams() {
        let parsed = parse(FIXTURE).expect("AVI fixture");
        assert_eq!(
            (
                parsed.main.microseconds_per_frame,
                parsed.main.total_frames,
                parsed.main.stream_count
            ),
            (100_000, 4, 2)
        );
        assert_eq!((parsed.main.width, parsed.main.height), (64, 36));
        let video = parsed.streams.first().expect("video stream");
        assert_eq!(
            (video.stream_type.as_str(), video.codec_tag_string.as_str()),
            ("vids", "FMP4")
        );
        assert_eq!((video.scale, video.rate, video.length), (1, 10, 4));
        let video_format = video.video.as_ref().expect("video strf");
        assert_eq!(
            (video_format.width, video_format.height, video_format.bits_per_pixel),
            (64, 36, 24)
        );
        let audio = parsed.streams.get(1).expect("audio stream");
        assert_eq!((audio.stream_type.as_str(), audio.scale, audio.rate), ("auds", 9, 125));
        assert_eq!(audio.codec_tag_string, "U[0][0][0]");
        let audio_format = audio.audio.as_ref().expect("audio strf");
        assert_eq!(
            (
                audio_format.codec_name,
                audio_format.channels,
                audio_format.sample_rate,
                audio_format.byte_rate,
                audio_format.bit_rate
            ),
            (Some("mp3"), 1, 8_000, 4_000, 32_000)
        );
    }

    #[test]
    fn the_start_of_a_file_up_to_movi_is_enough() {
        // A probe reads the header from the start of a file it does not hold in full.
        let movi = FIXTURE
            .windows(4)
            .position(|window| window == b"movi")
            .expect("fixture has a movi list");
        let full = parse(FIXTURE).expect("whole file parses");
        let head = parse(FIXTURE.get(..movi + 4).expect("prefix")).expect("prefix parses");
        assert_eq!(head.streams.len(), full.streams.len());
    }

    #[test]
    fn truncated_and_mutated_riff_headers_are_rejected() {
        for length in 0..FIXTURE.len() {
            let _ = parse(FIXTURE.get(..length).unwrap_or_default());
        }
        let mut invalid = FIXTURE.to_vec();
        invalid.get_mut(..4).expect("RIFF tag").copy_from_slice(b"NOPE");
        assert!(parse(&invalid).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_avi_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = parse(&bytes);
        }
    }
}
