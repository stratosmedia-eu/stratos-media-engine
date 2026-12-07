// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Jellyfin's keyframe probe (CLI-07, vector V13): `ffprobe -fflags +genpts -v error -skip_frame nokey -show_entries
//! format=duration -show_entries stream=duration -show_entries packet=pts_time,flags -select_streams v -of csv <file>`.
//!
//! The answer comes from the file's index, without reading a packet: the packet sources of MP4 and Matroska give every
//! packet's time and key flag. One `packet,<pts_time>,<flags>` line per packet of the video stream in the demuxer's order
//! (`K__` for a key frame, `___` for any other), then `stream,<duration>` and `format,<duration>`, all as ffprobe's CSV
//! writer prints them. Anything the index cannot answer exactly goes to ffprobe: more than one video stream, a cover
//! picture, a packet without a time or before zero, a file whose packets the source refuses, an unknown duration.

use crate::args::CommandLine;
use crate::input::{Input, locate, whitelist};
use sme_media::codec::CodecId;
use sme_media::matroska::ebml::read_header;
use sme_media::matroska::probe::probe_detailed as mkv_probe;
use sme_media::mp4::probe::probe_detailed as mp4_probe;
use sme_media::probe::{Container, Rational, StreamKind, TimeValue};
use sme_media::remux::mkv_source::MatroskaPacketSource;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::session::{Packet, PacketSource};
use sme_media::source::{ByteSource, ReaderSource};
use std::fmt::Write;

/// What `sme` does with a keyframe probe command.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum KeyframeAnswer {
    /// Print this text on stdout and exit 0.
    Csv(String),
    /// Hand the command to the configured ffprobe; the reason is for the log only.
    Fallback(String),
}

/// The `pts_time` field: `pts × time base` as ffprobe prints it, `None` for a time it would not print the same way.
fn pts_time(pts: i64, time_base: Rational) -> Option<String> {
    let ticks = u64::try_from(pts).ok()?;
    TimeValue { ticks, time_base }.ffprobe_seconds()
}

/// The CSV text for the packets of one video stream.
fn csv(
    packets: &[Packet],
    time_base: Rational,
    stream: Option<TimeValue>,
    format: Option<TimeValue>,
) -> Option<String> {
    let mut out = String::new();
    for packet in packets {
        let time = pts_time(packet.pts?, time_base)?;
        let flags = if packet.keyframe { "K__" } else { "___" };
        // Writing to a String cannot fail.
        let _ = writeln!(out, "packet,{time},{flags}");
    }
    // ffprobe prints `N/A` for a stream it knows no duration of, but it also finds one in files where the probe has none
    // (Matroska without a `DURATION` tag), so an unknown duration is not answered here.
    let _ = writeln!(out, "stream,{}", stream?.ffprobe_seconds()?);
    let _ = writeln!(out, "format,{}", format?.ffprobe_seconds()?);
    Some(out)
}

/// The most top-level boxes [`top_level_boxes`] walks.
const MAX_TOP_LEVEL_BOXES: u32 = 100_000;

/// How many top-level boxes of type `kind` the file has; `None` for a box header that does not fit the file.
fn top_level_boxes(source: &mut dyn ByteSource, kind: [u8; 4]) -> Option<u32> {
    let len = source.len();
    let (mut at, mut found) = (0u64, 0u32);
    for _ in 0..MAX_TOP_LEVEL_BOXES {
        if at >= len {
            return Some(found);
        }
        let mut head = [0u8; 8];
        source.read_exact_at(at, &mut head).ok()?;
        let size = u64::from(u32::from_be_bytes([head[0], head[1], head[2], head[3]]));
        found += u32::from(head[4..8] == kind);
        let size = match size {
            0 => len - at,
            1 => {
                let mut large = [0u8; 8];
                source.read_exact_at(at.checked_add(8)?, &mut large).ok()?;
                u64::from_be_bytes(large)
            }
            n => n,
        };
        if size < 8 {
            return None;
        }
        at = at.checked_add(size)?;
    }
    None
}

/// True when the Matroska file's `Segment` claims more bytes than the file has (a download that stopped early): ffprobe
/// reads such a file with an error and prints different packets, so the index does not answer for it.
fn matroska_truncated(source: &mut dyn ByteSource) -> bool {
    let len = source.len();
    let Ok(ebml) = read_header(source, 0, len) else {
        return true;
    };
    read_header(source, ebml.end(), len).is_err()
}

/// Answers a parsed keyframe probe command (one local input, routed by [`crate::route`]).
pub fn answer(command: &CommandLine) -> KeyframeAnswer {
    let fallback = |why: &str| KeyframeAnswer::Fallback(why.to_owned());
    let Some(input) = command.inputs.first() else {
        return fallback("no input");
    };
    let Some(location) = locate(&input.url, whitelist(&command.global)) else {
        return fallback("an input the probe does not read itself");
    };
    let file = match Input::open(&location) {
        Ok(file) => file,
        Err(err) => return KeyframeAnswer::Fallback(format!("cannot open the input: {}", err.kind())),
    };
    let mut source = match ReaderSource::new(file) {
        Ok(source) => source,
        Err(err) => return KeyframeAnswer::Fallback(format!("cannot read the input's size: {}", err.kind())),
    };
    let Ok(result) = sme_media::probe::probe(&mut source) else {
        return fallback("the file is not probed");
    };
    let mut videos = result.streams.iter().filter(|s| s.kind == StreamKind::Video);
    let (Some(video), None) = (videos.next(), videos.next()) else {
        return fallback("not exactly one video stream");
    };
    if video.disposition.attached_pic {
        return fallback("the video stream is a cover picture");
    }
    // The format duration the probe gives is not ffprobe's when a subtitle or data track outlasts the video (`mov_many`:
    // 29.5 against 8.0), and side data adds a trailing field to the `stream` line of the CSV writer.
    if result
        .streams
        .iter()
        .any(|s| !matches!(s.kind, StreamKind::Video | StreamKind::Audio))
    {
        return fallback("a stream that is neither video nor audio");
    }
    if !matches!(video.codec, CodecId::H264 | CodecId::Hevc | CodecId::Av1 | CodecId::Vp9) {
        return fallback("a video codec whose side data the probe does not know (MPEG-2 prints cpb properties)");
    }
    if !video.side_data.is_empty() || !video.side_data_absent {
        return fallback("the video stream has side data, or the probe did not check for it");
    }
    if result.format.container == Container::Mp4 {
        if mp4_probe(&mut source).is_ok_and(|p| p.fragmented) {
            return fallback("a fragmented MP4: its packets can carry the discard flag");
        }
        if top_level_boxes(&mut source, *b"moov") != Some(1) {
            return fallback("an MP4 without exactly one top-level moov box");
        }
    }
    let packets = match result.format.container {
        Container::Mp4 => Mp4PacketSource::open(&mut source, &[video.index]).and_then(|mut src| {
            let base = src.time_bases().first().copied();
            let mut all = Vec::with_capacity(src.len());
            while let Some(packet) = src.next_packet()? {
                all.push(packet);
            }
            Ok((all, base))
        }),
        Container::Matroska if matroska_truncated(&mut source) => {
            return fallback("a Matroska file that ends before its segment does");
        }
        Container::Matroska => mkv_probe(&mut source).and_then(|probed| {
            let (all, _) = MatroskaPacketSource::first_packets(&mut source, &probed, usize::MAX, u64::MAX)?;
            Ok((
                all.into_iter().filter(|p| p.stream == video.index).collect(),
                Some(video.time_base),
            ))
        }),
        _ => return fallback("a container whose packets the probe does not read"),
    };
    let Ok((packets, Some(time_base))) = packets else {
        return fallback("the packet source cannot read the file");
    };
    if packets.is_empty() {
        return fallback("no video packets");
    }
    match csv(&packets, time_base, video.duration, result.format.duration) {
        Some(text) => KeyframeAnswer::Csv(text),
        None => fallback("a packet without a time, or a duration the probe does not know"),
    }
}
