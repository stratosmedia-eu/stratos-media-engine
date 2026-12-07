// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012  Philip Langdale <philipl@overt.org>
// Copyright (c) 2013 Clément Bœsch
// Copyright (c) 2008 Michael Niedermayer
// Copyright (c) 2012 Nicolas George <nicolas.george@normalesup.org>
// Copyright (c) 2000,2001 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported to Rust as the extraction of text subtitle tracks, 2026-10-30.
// Derived from: ffmpeg/libavformat/assenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/srtenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/aviobuf.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/movtextdec.c @ 1041abdc962f
// Modified: preserve the plain-text WebVTT result across tx3g layout fields, 2026-12-06.

//! Text subtitle tracks written to their own files: what `ffmpeg -i <file> -map 0:N -an -vn -c:s copy <out>`
//! writes for a SubRip track (`.srt`, the `srt` muxer: the packet bytes as they are) and for an ASS track (`.ass`, the
//! `ass` muxer: the header from the track's private data, the events in ReadOrder, times in centiseconds). Only
//! `copy`: nothing is decoded. Anything the port does not reproduce (a track of another codec, a time scale other than
//! a millisecond, a packet without a time, duplicate ReadOrder numbers, a NUL in the header) gives `None` and the
//! caller hands the command to FFmpeg. Packets come in file order, as the reference's demuxer returns them.

use super::bitmap::append_sup_packet;
use super::to_srt::is_plain;
use super::to_srt::push_srt_packet;
use crate::codec::CodecId;
use crate::limits::{MAX_PROBE_MEMORY_PER_FILE, MAX_SUBTITLE_CUES};
use crate::matroska::probe::{MatroskaProbe, probe_detailed};
use crate::mp4::boxes::walk;
use crate::probe::{Rational, StreamKind, probe};
use crate::remux::mkv_source::MatroskaPacketSource;
use crate::remux::mp4_source::Mp4PacketSource;
use crate::remux::session::{ByteRange, PacketSource};
use crate::source::{ByteSource, read_loadable};

/// What a Matroska subtitle track is written as.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TextTrack {
    /// `S_TEXT/UTF8`, written by the `srt` muxer to `.srt`.
    SubRip,
    /// `S_TEXT/ASS`, written by the `ass` muxer to `.ass`.
    Ass,
}

impl TextTrack {
    /// The extension of the file Jellyfin extracts the track to.
    pub fn extension(self) -> &'static str {
        match self {
            Self::SubRip => "srt",
            Self::Ass => "ass",
        }
    }
}

/// One packet of the track.
#[derive(Clone)]
pub(super) struct TextPacket {
    pub(super) pts: i64,
    pub(super) duration: i64,
    pub(super) data: Vec<u8>,
}

/// Which text track stream `stream` of the probed file is, `None` for anything else.
pub fn track_kind(probed: &MatroskaProbe, stream: usize) -> Option<TextTrack> {
    let track = probed.tracks.get(stream)?;
    if track.kind != StreamKind::Subtitle || track.content_encoded {
        return None;
    }
    match track.codec_id.as_str() {
        "S_TEXT/UTF8" => Some(TextTrack::SubRip),
        "S_TEXT/ASS" => Some(TextTrack::Ass),
        _ => None,
    }
}

/// The packets of each stream in `streams`, in file order with times in milliseconds (one list per entry, in the same order; a stream may appear twice), read in
/// one pass over the file: a film's clusters are scanned once whatever the number of tracks (over HTTP each pass is a
/// whole-file read; Stratos extracts 23 to 27 tracks per run, mail 2026-11-02).
pub(super) fn packets_of(
    source: &mut dyn ByteSource,
    probed: &MatroskaProbe,
    streams: &[usize],
) -> Option<Vec<Vec<TextPacket>>> {
    packets_of_diagnosed(source, probed, streams).ok()
}

pub(super) struct PacketFailure {
    pub(super) stream: Option<usize>,
    pub(super) reason: &'static str,
}

impl PacketFailure {
    fn input(reason: &'static str) -> Self {
        Self { stream: None, reason }
    }

    fn track(stream: usize, reason: &'static str) -> Self {
        Self {
            stream: Some(stream),
            reason,
        }
    }
}

pub(super) fn packets_of_diagnosed(
    source: &mut dyn ByteSource,
    probed: &MatroskaProbe,
    streams: &[usize],
) -> Result<Vec<Vec<TextPacket>>, PacketFailure> {
    // The reference counts in the time scale; the writers below print milliseconds (SubRip) or centiseconds (ASS).
    if probed.timestamp_scale != 1_000_000 {
        return Err(PacketFailure::input(
            "Matroska timestamp scale other than one millisecond",
        ));
    }
    if streams.is_empty() {
        return Err(PacketFailure::input("no mapped subtitle streams"));
    }
    let mut unique: Vec<usize> = streams.to_vec();
    unique.sort_unstable();
    unique.dedup();
    let packets_unreadable = || PacketFailure::input("Matroska subtitle packets cannot be read");
    let mut reader = MatroskaPacketSource::open(source, &unique).map_err(|_| packets_unreadable())?;
    let mut found: Vec<Vec<(ByteRange, i64, i64)>> = vec![Vec::new(); unique.len()];
    while let Some(packet) = reader.next_packet().map_err(|_| packets_unreadable())? {
        let index = unique.binary_search(&packet.stream).map_err(|_| packets_unreadable())?;
        let slot = found.get_mut(index).ok_or_else(packets_unreadable)?;
        let fail = |reason| PacketFailure::track(packet.stream, reason);
        if slot.len() >= MAX_SUBTITLE_CUES {
            return Err(fail("subtitle cue count above the limit"));
        }
        let pts = packet.pts.ok_or_else(|| fail("subtitle cue without a timestamp"))?;
        slot.push((packet.data, pts, i64::from(packet.duration)));
    }
    // The tracks' bytes are all held at once: bounded like the probe's memory, whatever the file's size.
    let mut total = 0u64;
    let memory_limit = || PacketFailure::input("combined subtitle packets above the memory limit");
    for (&stream, track) in unique.iter().zip(&mut found) {
        track.sort_by_key(|(range, _, _)| range.offset);
        if track
            .windows(2)
            .any(|w| matches!(w, [a, b] if a.0.offset == b.0.offset))
        {
            return Err(PacketFailure::track(stream, "subtitle packets share a data offset"));
        }
        let bytes = track
            .iter()
            .try_fold(0u64, |sum, (range, _, _)| sum.checked_add(u64::from(range.size)))
            .ok_or_else(memory_limit)?;
        let copies = streams.iter().filter(|&&request| request == stream).count() as u64;
        total = bytes
            .checked_mul(copies)
            .and_then(|bytes| total.checked_add(bytes))
            .ok_or_else(memory_limit)?;
    }
    if total > MAX_PROBE_MEMORY_PER_FILE {
        return Err(memory_limit());
    }
    let mut read = Vec::with_capacity(found.len());
    for (&stream, track) in unique.iter().zip(found) {
        let mut out = Vec::with_capacity(track.len());
        let unreadable = || PacketFailure::track(stream, "subtitle cue bytes cannot be read");
        for (range, pts, duration) in track {
            let mut data = vec![0u8; usize::try_from(range.size).map_err(|_| unreadable())?];
            source
                .read_exact_at(range.offset, &mut data)
                .map_err(|_| unreadable())?;
            out.push(TextPacket { pts, duration, data });
        }
        read.push(out);
    }
    streams
        .iter()
        .map(|stream| {
            let index = unique.binary_search(stream).map_err(|_| packets_unreadable())?;
            read.get(index).cloned().ok_or_else(packets_unreadable)
        })
        .collect()
}

/// The file the `srt` muxer writes for a SubRip track with `-c:s copy`.
fn srt_copy(packets: &[TextPacket]) -> Option<Vec<u8>> {
    let mut out = Vec::new();
    for (i, packet) in packets.iter().enumerate() {
        push_srt_packet(&mut out, i + 1, packet.pts, packet.duration, &packet.data)?;
    }
    Some(out)
}

/// `ffio_write_lines`: every line ends in one `\n`, whatever it ended in before (`\r`, `\n`, `\r\n`).
fn write_lines(out: &mut Vec<u8>, text: &[u8]) {
    let mut at = 0;
    while at < text.len() {
        let rest = text.get(at..).unwrap_or_default();
        let len = rest
            .iter()
            .position(|&b| b == b'\r' || b == b'\n')
            .unwrap_or(rest.len());
        out.extend_from_slice(rest.get(..len).unwrap_or_default());
        out.push(b'\n');
        at += len + 1;
        if rest.get(len) == Some(&b'\r') && text.get(at) == Some(&b'\n') {
            at += 1;
        }
    }
}

/// The index of the first occurrence of `needle` in `hay` at or after `from`.
fn find(hay: &[u8], needle: &[u8], from: usize) -> Option<usize> {
    let rest = hay.get(from..)?;
    rest.windows(needle.len()).position(|w| w == needle).map(|p| p + from)
}

/// `strtol(p, &p, 10)` on digits only: the value and the rest; `None` for a sign, a space or no digit (the reference
/// would accept those, this port does not model them).
fn number(p: &[u8]) -> Option<(i64, &[u8])> {
    let n = p.iter().take_while(|b| b.is_ascii_digit()).count();
    if n == 0 || n > 9 {
        return None;
    }
    let value = p.get(..n)?.iter().fold(0i64, |acc, &b| acc * 10 + i64::from(b - b'0'));
    Some((value, p.get(n..)?))
}

/// `av_rescale_q(ms, 1/1000, 1/100)`: centiseconds, halves away from zero.
fn centis(ms: i64) -> Option<i64> {
    (ms >= 0).then(|| (ms + 5) / 10)
}

/// `hh:mm:ss.cc` as the muxer prints it, hours capped at 9.
fn ass_clock(cs: i64) -> Option<String> {
    let (mut hh, mut mm, mut ss, mut cc) = (cs / 360_000, cs / 6000 % 60, cs / 100 % 60, cs % 100);
    if hh > 9 {
        (hh, mm, ss, cc) = (9, 59, 59, 99);
    }
    Some(format!("{hh}:{mm:02}:{ss:02}.{cc:02}"))
}

/// The file the `ass` muxer writes for an ASS track with `-c:s copy`: the header from `extradata`, the dialogues by
/// ReadOrder, and what followed the `Format:` line of `[Events]` in the header.
pub(super) fn ass_copy(extradata: &[u8], packets: &[TextPacket]) -> Option<Vec<u8>> {
    // The reference treats the private data as a C string; a NUL would cut it.
    if extradata.contains(&0) || extradata.is_empty() {
        return None;
    }
    let mut header_size = extradata.len();
    let mut trailer: &[u8] = &[];
    if let Some(events) = find(extradata, b"\n[Events]", 0)
        && let Some(format) = find(extradata, b"Format:", events)
        && let Some(newline) = find(extradata, b"\n", format)
    {
        header_size = newline + 1;
        trailer = extradata.get(header_size..)?;
    }
    let mut out = Vec::new();
    write_lines(&mut out, extradata.get(..header_size)?);
    let ssa_mode = find(extradata, b"\n[V4+ Styles]", 0).is_none();
    if find(extradata, b"\n[Events]", 0).is_none() {
        let layer = if ssa_mode { "Marked" } else { "Layer" };
        out.extend_from_slice(
            format!("[Events]\nFormat: {layer}, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n")
                .as_bytes(),
        );
    }
    let mut lines: Vec<(i64, Vec<u8>)> = Vec::with_capacity(packets.len());
    for packet in packets {
        let (read_order, mut rest) = number(&packet.data)?;
        rest = rest.strip_prefix(b",").unwrap_or(rest);
        if ssa_mode {
            rest = rest.strip_prefix(b"Marked=").unwrap_or(rest);
        }
        let (layer, mut rest) = number(rest)?;
        rest = rest.strip_prefix(b",").unwrap_or(rest);
        let start = centis(packet.pts)?;
        let end = start.checked_add(centis(packet.duration)?)?;
        let mut text_len = rest.len();
        while text_len > 0 && matches!(rest.get(text_len - 1), Some(b'\r' | b'\n')) {
            text_len -= 1;
        }
        // A NUL in the text would end the C string the reference formats from.
        let text = rest.get(..text_len)?;
        if text.contains(&0) {
            return None;
        }
        let mut line = Vec::new();
        if ssa_mode {
            line.extend_from_slice(b"Marked=");
        }
        line.extend_from_slice(format!("{layer},{},{},", ass_clock(start)?, ass_clock(end)?).as_bytes());
        line.extend_from_slice(text);
        lines.push((read_order, line));
    }
    // Two events with one ReadOrder: the reference's cache order for them is not modelled.
    let mut orders: Vec<i64> = lines.iter().map(|l| l.0).collect();
    orders.sort_unstable();
    if orders.windows(2).any(|w| matches!(w, [a, b] if a == b)) {
        return None;
    }
    // `purge_dialogues`: events leave the cache in ReadOrder while the next expected number is there; the rest wait
    // for the trailer. A late event (below the number expected) stays cached until then.
    let mut cache: Vec<(i64, Vec<u8>)> = Vec::new();
    let mut expected = 0i64;
    let write = |out: &mut Vec<u8>, line: &[u8]| {
        out.extend_from_slice(b"Dialogue: ");
        out.extend_from_slice(line);
        out.push(b'\n');
    };
    for entry in lines {
        let at = cache.partition_point(|c| c.0 <= entry.0);
        cache.insert(at, entry);
        while cache.first().is_some_and(|c| c.0 == expected) {
            let (_, line) = cache.remove(0);
            write(&mut out, &line);
            expected += 1;
        }
    }
    for (_, line) in cache {
        write(&mut out, &line);
    }
    write_lines(&mut out, trailer);
    Some(out)
}

/// For SUP copy, ffmpeg subtracts the input start in Matroska's time base and rescales PTS and DTS to 90 kHz.
fn sup_copy(packets: &[TextPacket], origin_ms: i64) -> Option<Vec<u8>> {
    /// Number of 90 kHz SUP ticks in one Matroska millisecond (`sup_init`, supenc.c:75–79).
    const TICKS_PER_MILLISECOND: i64 = 90;
    if packets.is_empty() {
        return None;
    }
    let mut output = Vec::new();
    let mut previous = None;
    for packet in packets {
        let ticks = packet.pts.checked_sub(origin_ms)?.checked_mul(TICKS_PER_MILLISECOND)?;
        let ticks = u32::try_from(ticks).ok()?;
        if previous.is_some_and(|last| ticks < last) {
            return None;
        }
        append_sup_packet(&mut output, &packet.data, ticks, ticks)?;
        previous = Some(ticks);
    }
    Some(output)
}

/// The files `ffmpeg -i <file> -map 0:N … -c:s copy` writes for the Matroska streams, in command order.
/// Returns `None` when any chosen stream is outside the supported SRT, ASS or PGS subset.
pub fn extract_matroska(source: &mut dyn ByteSource, streams: &[usize]) -> Option<Vec<(&'static str, Vec<u8>)>> {
    let probed = probe_detailed(source).ok()?;
    let extensions: Vec<_> = streams
        .iter()
        .map(|&stream| {
            if let Some(kind) = track_kind(&probed, stream) {
                return Some(kind.extension());
            }
            let track = probed.tracks.get(stream)?;
            (track.kind == StreamKind::Subtitle
                && track.codec_id == "S_HDMV/PGS"
                && !track.content_encoded
                && track.codec_private.is_empty())
            .then_some("sup")
        })
        .collect::<Option<_>>()?;
    let all = packets_of(source, &probed, streams)?;
    let mut files = Vec::with_capacity(streams.len());
    let mut held = 0u64;
    for ((&stream, extension), packets) in streams.iter().zip(extensions).zip(all) {
        let track = probed.tracks.get(stream)?;
        let file = match extension {
            "srt" => srt_copy(&packets)?,
            "ass" => ass_copy(&track.codec_private, &packets)?,
            "sup" => {
                let origin = probed.probe.format.start_time?.in_units(1_000)?;
                sup_copy(&packets, i64::try_from(origin).ok()?)?
            }
            _ => return None,
        };
        held = held.checked_add(u64::try_from(file.len()).ok()?)?;
        if held > MAX_PROBE_MEMORY_PER_FILE {
            return None;
        }
        files.push((extension, file));
    }
    Some(files)
}

/// `av_rescale_q(value, tb, 1/1000)`, halves away from zero; `None` for a negative value.
fn rescale_ms(value: i64, tb: Rational) -> Option<i64> {
    if value < 0 || tb.den == 0 {
        return None;
    }
    let scaled = i128::from(value).checked_mul(1000)?.checked_mul(i128::from(tb.num))?;
    let den = i128::from(tb.den);
    i64::try_from((scaled + den / 2) / den).ok()
}

/// What the `mov_text` decoder and the SubRip encoder make of a sample that is only text: `u16` length, the text. A
/// sample with a style box or any markup is left to the reference; an empty sample is a gap marker and writes nothing.
fn mov_text_plain(sample: &[u8]) -> Result<Option<Vec<u8>>, &'static str> {
    let (length, rest) = sample.split_at_checked(2).ok_or("truncated mov_text sample length")?;
    let len = usize::from(u16::from_be_bytes(
        length.try_into().map_err(|_| "invalid mov_text sample length")?,
    ));
    if len == 0 && rest.is_empty() {
        return Ok(None);
    }
    let (text, boxes) = rest.split_at_checked(len).ok_or("truncated mov_text sample text")?;
    if !boxes.is_empty() {
        return Err(match boxes.get(4..8) {
            Some(b"styl") => "mov_text sample style records",
            Some(b"hlit" | b"hclr") => "mov_text sample highlighting",
            Some(b"twrp" | b"tbox") => "mov_text sample wrapping or text box",
            _ => "mov_text sample extension box",
        });
    }
    if !is_plain(text) {
        return Err("mov_text cue markup or non-plain whitespace");
    }
    Ok(Some(text.to_vec()))
}

/// The text style of the `tx3g` sample entry, which the decoder applies to every sample and the SubRip encoder prints as
/// `<font>`, `<b>`, `<i>`, `<u>` or `{\\an}` when it differs from ASS's defaults: display flags 0, centred, a white
/// background value, an empty box, and one style record for the whole text with font 1, face 0, size 16 and white.
const TX3G_STYLE: [u8; 30] = [
    0, 0, 0, 0, 1, 0xFF, 0, 0, 0, 0xFF, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0x10, 0xFF, 0xFF, 0xFF, 0xFF,
];
/// The font table box that follows it: one font, id 1, `Arial` (ASS's default face).
const TX3G_FTAB: [u8; 18] = [
    0, 0, 0, 0x12, b'f', b't', b'a', b'b', 0, 1, 0, 1, 5, b'A', b'r', b'i', b'a', b'l',
];

/// The `trak` boxes' `stsd` of the `stream`-th track, as the offset of its first sample entry.
fn first_sample_entry(source: &mut dyn ByteSource, stream: usize) -> Option<u64> {
    let nodes = walk(source).ok()?;
    let mut traks = nodes.iter().enumerate().filter(|(_, n)| &n.header.fourcc == b"trak");
    let (trak, _) = traks.nth(stream)?;
    for node in &nodes {
        if &node.header.fourcc != b"stsd" {
            continue;
        }
        let mut up = node.parent;
        while let Some(i) = up {
            if i == trak {
                // `stsd`: version and flags, the entry count, then the entries.
                return node.header.payload_offset().checked_add(8);
            }
            up = nodes.get(i)?.parent;
        }
    }
    None
}

/// Validates the first sample entry in the order of its fields, using fixed names for failures.
fn check_tx3g_style(source: &mut dyn ByteSource, stream: usize, webvtt: bool) -> Result<(), &'static str> {
    let entry = first_sample_entry(source, stream).ok_or("missing mov_text sample entry")?;
    // The entry: size, `tx3g`, six reserved bytes, the data reference index, then the style and font table.
    let mut bytes = [0u8; 16 + TX3G_STYLE.len() + TX3G_FTAB.len()];
    source
        .read_exact_at(entry, &mut bytes)
        .map_err(|_| "truncated mov_text sample entry")?;
    if bytes.get(4..8) != Some(b"tx3g") {
        return Err("mov_text sample entry type other than tx3g");
    }
    let style = bytes
        .get(16..16 + TX3G_STYLE.len())
        .ok_or("truncated tx3g default style")?;
    for (field, reason) in [
        (0..4, "non-default tx3g display flags"),
        (4..6, "non-default tx3g justification"),
        (6..10, "non-default tx3g background colour"),
        (10..18, "non-default tx3g text box"),
        (18..22, "non-default tx3g style range"),
        (22..24, "non-default tx3g font ID"),
        (24..25, "non-default tx3g font face flags"),
        (25..26, "non-default tx3g font size"),
        (26..30, "non-default tx3g text colour"),
    ] {
        // movtextdec.c:132–145, 190–197 skips BoxRecord and puts the default font size in the ASS style.
        // webvttenc.c:140–149 does not emit size or geometry. Other targets keep their default-style gate.
        if webvtt && matches!((field.start, field.end), (10, 18) | (25, 26)) {
            continue;
        }
        if style.get(field.clone()) != TX3G_STYLE.get(field) {
            return Err(reason);
        }
    }
    if bytes.get(16 + TX3G_STYLE.len()..) != Some(&TX3G_FTAB[..]) {
        return Err("non-default tx3g font table");
    }
    Ok(())
}

pub(super) fn mov_text_cues_diagnosed(
    source: &mut dyn ByteSource,
    stream: usize,
    webvtt: bool,
) -> Result<Vec<TextPacket>, &'static str> {
    let probed = probe(source).map_err(|_| "MP4 track metadata cannot be read")?;
    let info = probed.streams.get(stream).ok_or("mapped MP4 stream does not exist")?;
    if info.kind != StreamKind::Subtitle || info.codec != CodecId::MovText {
        return Err("mapped MP4 track is not mov_text");
    }
    let tb = info.time_base;
    check_tx3g_style(source, stream, webvtt)?;
    let mut reader = Mp4PacketSource::open(source, &[stream]).map_err(|_| "mov_text packet table cannot be read")?;
    let mut found = Vec::new();
    while let Some(packet) = reader.next_packet().map_err(|_| "mov_text packet cannot be read")? {
        if found.len() >= MAX_SUBTITLE_CUES {
            return Err("mov_text cue count above the limit");
        }
        found.push(packet);
    }
    let mut cues = Vec::new();
    for packet in found {
        let data = read_loadable(source, packet.data.offset, u64::from(packet.data.size))
            .map_err(|_| "mov_text sample bytes cannot be read within the packet limit")?;
        let Some(text) = mov_text_plain(&data)? else {
            continue;
        };
        let pts = packet.pts.ok_or("mov_text cue without a timestamp")?;
        cues.push(TextPacket {
            pts: rescale_ms(pts, tb).ok_or("mov_text cue timestamp outside the supported range")?,
            duration: rescale_ms(i64::from(packet.duration), tb)
                .ok_or("mov_text cue duration outside the supported range")?,
            data: text,
        });
    }
    if cues.is_empty() {
        return Err("mov_text track has no text cues");
    }
    Ok(cues)
}

/// The SubRip files `ffmpeg -i <file> -map 0:N -an -vn -c:s srt` writes for `mov_text` tracks of an MP4 file, whose
/// samples are plain text. `None` when any stream is something else.
pub fn extract_mp4_srt(source: &mut dyn ByteSource, streams: &[usize]) -> Option<Vec<Vec<u8>>> {
    let mut files = Vec::with_capacity(streams.len());
    for &stream in streams {
        let mut out = Vec::new();
        for (i, packet) in mov_text_cues_diagnosed(source, stream, false).ok()?.iter().enumerate() {
            push_srt_packet(&mut out, i + 1, packet.pts, packet.duration, &packet.data)?;
        }
        files.push(out);
    }
    Some(files)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lines_end_in_one_line_feed_whatever_they_ended_in() {
        let mut out = Vec::new();
        write_lines(&mut out, b"a\r\nb\rc\n\nd");
        assert_eq!(out, b"a\nb\nc\n\nd\n");
    }

    #[test]
    fn ass_times_round_to_centiseconds_and_cap_the_hours() {
        assert_eq!(centis(1005), Some(101));
        assert_eq!(ass_clock(4_000_000).as_deref(), Some("9:59:59.99"));
        assert_eq!(ass_clock(372_345).as_deref(), Some("1:02:03.45"));
    }

    #[test]
    fn dialogues_leave_in_read_order_and_late_ones_wait() {
        let header = b"[Script Info]\n\n[V4+ Styles]\n\n[Events]\nFormat: Layer, Start, End, Style, Name, MarginL, MarginR, MarginV, Effect, Text\n";
        let packet = |order: u8, pts: i64| TextPacket {
            pts,
            duration: 100,
            data: format!("{order},0,Default,,0,0,0,,t{order}").into_bytes(),
        };
        let out = ass_copy(header, &[packet(1, 0), packet(0, 10), packet(2, 20)]).unwrap();
        let text = String::from_utf8(out).unwrap();
        let order: Vec<&str> = text.lines().filter(|l| l.starts_with("Dialogue")).collect();
        assert_eq!(
            order,
            [
                "Dialogue: 0,0:00:00.01,0:00:00.11,Default,,0,0,0,,t0",
                "Dialogue: 0,0:00:00.00,0:00:00.10,Default,,0,0,0,,t1",
                "Dialogue: 0,0:00:00.02,0:00:00.12,Default,,0,0,0,,t2",
            ]
        );
        assert!(ass_copy(b"a\0b", &[]).is_none());
    }
}
