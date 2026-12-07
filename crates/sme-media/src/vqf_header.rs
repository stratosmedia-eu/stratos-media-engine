// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2009 Vitor Sessak
// Copyright (c) 2009 Michael Niedermayer
// Copyright (c) Stratos Contributors. Modified: ported the VQF probe and header to Rust (B2), 2026-10-31.
// Derived from: ffmpeg/libavformat/vqf.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/metadata.c @ 1041abdc962f

//! The VQF (Yamaha SoundVQ / TwinVQ) header (B2): what `vqf_probe` and `vqf_read_header` (`libavformat/vqf.c`) make of the
//! start of a `.vqf` file. Wired into `sme probe` by [`crate::vqf_probe`].
//!
//! The file starts with `TWIN`, an eight-byte version string and a big-endian header size. The chunks follow, each a
//! four-byte tag and a big-endian length, up to the `DATA` tag. `COMM` holds the channel count minus one, the bit rate in
//! kbit/s and the sample rate code (three big-endian 32-bit values); the other chunks are tags (`NAME`, `AUTH`, ...), a
//! compressed-size field (`DSIZ`) or reserved chunks that are skipped.
//!
//! The reader is ported line by line, including the places where it is odd: the header size counts the chunks but a `DSIZ`
//! chunk reads four bytes whatever its length, the loop leaves when the header size runs out (without ever seeing `DATA`),
//! a read past the end of the file returns zero bytes and flags the end, and the check on the sample rate code, the bit
//! rate per channel and the frame size tables happens after the loop. The tags go through `ff_metadata_conv_ctx` with
//! `vqf_metadata_conv` (`NAME` becomes `title`, ...).
//!
//! **Where this differs from the reference** (the report lists the measured cases):
//! - A chunk that is skipped past the end of the file is an error here. The reference ignores the failed skip and, once
//!   the loop ends on the end of the file, opens the file with the `COMM` values it already read.
//! - A tag value or key that is not UTF-8 is left out and [`TagList::complete`] is false (the reference keeps the bytes).
//! - The reference's decoder refuses more than two channels when the stream is opened; the header accepts any count
//!   ([`VqfHeader::decoder_supported`]).
//! - A frame size that does not fit the C `int` the reference stores it in is an error (only reachable with tens of
//!   millions of channels).

use crate::malformed::{Malformed, Result};
use crate::tag_list::{MAX_TAG_VALUE, TagList};

/// The tag of the file: `MKTAG('T', 'W', 'I', 'N')`.
const TAG: [u8; 4] = *b"TWIN";
/// The tag of the data chunk that ends the header (`MKTAG('D','A','T','A')`).
const DATA_TAG: [u8; 4] = *b"DATA";
/// The version strings `vqf_probe` is sure about (`AVPROBE_SCORE_MAX`).
const KNOWN_VERSIONS: [[u8; 8]; 2] = [*b"97012000", *b"00052200"];
/// Probe score of a file with a known version string.
pub const PROBE_MAX: u8 = 100;
/// Probe score of a file with the tag and an unknown version (`AVPROBE_SCORE_EXTENSION`).
pub const PROBE_EXTENSION: u8 = 50;
/// Probe score when the header size field, read little-endian by the probe, is above 2^27 (`AVPROBE_SCORE_EXTENSION / 2`).
const PROBE_LOW: u8 = 25;
/// The limit of that probe check (`1 << 27`).
const PROBE_HEADER_SIZE_LIMIT: u32 = 1 << 27;
/// A chunk length above this is refused (`INT_MAX / 2`).
const MAX_CHUNK_LEN: u32 = i32::MAX as u32 / 2;
/// Chunks read before the header is refused. The reference has no limit (a chunk costs eight bytes of file); real files
/// have a handful, so this is far above any file and bounds the work on a file of empty chunks.
const MAX_CHUNKS: usize = 4096;
/// The bytes of the `COMM` chunk the reader needs, and the extradata it keeps.
const COMM_BYTES: usize = 12;
/// The fixed part skipped at the start: the tag and the version string.
const FIXED_BYTES: usize = 12;
/// The most channels the reference's decoder opens (`TWINVQ_CHANNELS_MAX`).
const DECODER_MAX_CHANNELS: u32 = 2;

/// The chunk tag to tag name table of `vqf_metadata_conv` (names compared without regard to ASCII case).
const METADATA_CONV: [(&str, &str); 18] = [
    ("(c) ", "copyright"),
    ("ARNG", "arranger"),
    ("AUTH", "author"),
    ("BAND", "band"),
    ("CDCT", "conductor"),
    ("COMT", "comment"),
    ("FILE", "filename"),
    ("GENR", "genre"),
    ("LABL", "publisher"),
    ("MUSC", "composer"),
    ("NAME", "title"),
    ("NOTE", "note"),
    ("PROD", "producer"),
    ("PRSN", "personnel"),
    ("REMX", "remixer"),
    ("SING", "singer"),
    ("TRCK", "track"),
    ("WORD", "words"),
];

/// The VQF header of a file, as the reference's demuxer reads it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct VqfHeader {
    /// Channel count (the `COMM` field plus one).
    pub channels: u32,
    /// Bit rate in bit/s: the `COMM` kbit/s field times 1000 (for all channels together).
    pub bit_rate: u64,
    /// Sample rate in hertz.
    pub sample_rate: u32,
    /// Samples per frame (512, 1024 or 2048), from the sample rate and the bit rate per channel.
    pub block_size: u32,
    /// Bits per frame: `bit_rate * block_size / sample_rate`.
    pub frame_bit_len: u32,
    /// The stream time base, `block_size / sample_rate` reduced: numerator and denominator.
    pub time_base: (u32, u32),
    /// The first 12 bytes of the (last) `COMM` chunk, which the reference stores as the codec's extradata.
    pub extradata: [u8; COMM_BYTES],
    /// The file's tags after the conversion of the chunk names, in the order ffprobe prints them.
    pub tags: TagList,
    /// The offset where the reference starts reading packets: just after the `DATA` tag (its length field is not read),
    /// or wherever the loop stopped when it ended without one.
    pub data_offset: u64,
}

impl VqfHeader {
    /// Whether the reference's decoder opens this stream: it supports one or two channels (`twinvq_decode_init`).
    pub fn decoder_supported(&self) -> bool {
        self.channels <= DECODER_MAX_CHANNELS
    }
}

/// The probe score of a file, as `vqf_probe` gives it: [`PROBE_MAX`] for the two known version strings, else
/// [`PROBE_EXTENSION`], or 25 when the four bytes at offset 12, read little-endian, are above 2^27; 0 without the tag.
/// Bytes past the end of the data read as zero, as in the reference's zero-padded probe buffer.
pub fn probe_score(data: &[u8]) -> u8 {
    let byte = |at: usize| data.get(at).copied().unwrap_or(0);
    if data.get(..TAG.len()) != Some(&TAG[..]) {
        return 0;
    }
    if KNOWN_VERSIONS
        .iter()
        .any(|version| version.iter().enumerate().all(|(i, &b)| byte(4 + i) == b))
    {
        return PROBE_MAX;
    }
    let at_12 = u32::from_le_bytes([byte(12), byte(13), byte(14), byte(15)]);
    if at_12 > PROBE_HEADER_SIZE_LIMIT {
        PROBE_LOW
    } else {
        PROBE_EXTENSION
    }
}

/// A byte cursor with the reference's end-of-file behaviour: a read past the end returns zero and flags the end.
struct Cursor<'a> {
    data: &'a [u8],
    pos: usize,
    eof: bool,
}

impl<'a> Cursor<'a> {
    fn u8(&mut self) -> u8 {
        match self.data.get(self.pos) {
            Some(&byte) => {
                self.pos += 1;
                byte
            }
            None => {
                self.eof = true;
                0
            }
        }
    }

    fn tag(&mut self) -> [u8; 4] {
        [self.u8(), self.u8(), self.u8(), self.u8()]
    }

    fn be32(&mut self) -> u32 {
        u32::from_be_bytes(self.tag())
    }

    fn offset(&self) -> u64 {
        u64::try_from(self.pos).unwrap_or(u64::MAX)
    }

    /// The next `len` bytes, or `None` when the file ends first (the reference's `ffio_read_size` fails). A read of zero
    /// bytes after an earlier read hit the end fails too: `avio_read` reports the end of the file when it gave nothing.
    fn take(&mut self, len: usize) -> Option<&'a [u8]> {
        if len == 0 && self.eof {
            return None;
        }
        let end = self.pos.checked_add(len)?;
        let bytes = self.data.get(self.pos..end)?;
        self.pos = end;
        Some(bytes)
    }

    /// `avio_skip`: false (and no move) when the target is beyond the end of the file.
    fn skip(&mut self, len: usize) -> bool {
        match self.pos.checked_add(len) {
            Some(end) if end <= self.data.len() => {
                self.pos = end;
                true
            }
            _ => false,
        }
    }
}

/// `av_dict_set` of the converted key into the converted list: `ff_metadata_conv` adds with `AV_DICT_MULTIKEY |
/// AV_DICT_DEDUP`, so an entry is dropped only when the same key (any ASCII case) and value is there already.
fn push_converted(list: &mut TagList, key: String, value: String) {
    if !list
        .entries
        .iter()
        .any(|(k, v)| k.eq_ignore_ascii_case(&key) && *v == value)
    {
        list.entries.push((key, value));
    }
}

/// The text of the bytes up to the first NUL (a C string), or `None` when it is not UTF-8.
fn c_text(bytes: &[u8]) -> Option<String> {
    let end = bytes.iter().position(|&b| b == 0).unwrap_or(bytes.len());
    std::str::from_utf8(bytes.get(..end)?).ok().map(str::to_owned)
}

fn gcd(mut a: u32, mut b: u32) -> u32 {
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a
}

/// Parses the VQF header of a file: the chunks up to the `DATA` tag, then the checks and tables of `vqf_read_header`.
/// The `TWIN` tag is not checked (the reference's reader does not either; see [`probe_score`]).
///
/// # Errors
///
/// [`Error::Malformed`](crate::malformed::Error::Malformed) as the reference fails: a header size or chunk length out of
/// range, a header size that runs out before a chunk header, a `COMM` chunk under 12 bytes or with a channel count that is
/// not positive, a chunk cut off by the end of the file or skipped past it, no `COMM` chunk or a sample rate code outside
/// 8 to 44, a bit rate per channel outside 8 to 48 kbit/s, a combination of sample rate and bit rate the frame size table
/// does not list, or more than [`MAX_CHUNKS`] chunks.
pub fn parse(data: &[u8]) -> Result<VqfHeader> {
    let mut cursor = Cursor {
        data,
        pos: 0,
        eof: false,
    };
    if !cursor.skip(FIXED_BYTES) {
        return Err(Malformed::new(cursor.offset(), "VQF file shorter than its fixed header").into());
    }
    let declared = cursor.be32();
    let mut header_size =
        i64::from(i32::try_from(declared).map_err(|_| Malformed::new(cursor.offset(), "VQF header size is negative"))?);

    let mut tags = TagList::default();
    let mut comm = [0u8; COMM_BYTES];
    let mut channels = 0i64;
    let mut read_bitrate = 0i64;
    let mut rate_flag = -1i64;
    let mut chunks = 0usize;
    loop {
        chunks += 1;
        if chunks > MAX_CHUNKS {
            return Err(Malformed::new(cursor.offset(), "too many VQF chunks").into());
        }
        let chunk_start = cursor.offset();
        let tag = cursor.tag();
        if tag == DATA_TAG {
            break;
        }
        let len = cursor.be32();
        if len > MAX_CHUNK_LEN || header_size < 8 {
            return Err(Malformed::new(chunk_start, "malformed VQF header").into());
        }
        header_size -= 8;
        let too_short = || Malformed::new(chunk_start, "VQF chunk cut off by the end of the file");
        let past_end = || Malformed::new(chunk_start, "VQF chunk skipped past the end of the file");
        match &tag {
            b"COMM" => {
                let comm_len = usize::try_from(len).map_err(|_| Malformed::new(chunk_start, "VQF chunk too long"))?;
                if comm_len < COMM_BYTES {
                    return Err(Malformed::new(chunk_start, "VQF COMM chunk under 12 bytes").into());
                }
                let bytes = cursor.take(COMM_BYTES).ok_or_else(too_short)?;
                comm.copy_from_slice(bytes);
                let field = |at: usize| {
                    comm.get(at..at + 4)
                        .and_then(|b| <[u8; 4]>::try_from(b).ok())
                        .map_or(0, u32::from_be_bytes)
                };
                // `AV_RB32(comm_chunk) + 1` stored in an `int`: zero or negative for 0x7FFFFFFF and above.
                channels = i64::from(field(0)) + 1;
                read_bitrate = i64::from(i32::from_ne_bytes(field(4).to_ne_bytes()));
                rate_flag = i64::from(i32::from_ne_bytes(field(8).to_ne_bytes()));
                if !cursor.skip(comm_len - COMM_BYTES) {
                    return Err(past_end().into());
                }
                if channels <= 0 || channels > i64::from(i32::MAX) {
                    return Err(Malformed::new(chunk_start, "VQF with no channels").into());
                }
            }
            b"DSIZ" => {
                let size = cursor.be32();
                tags.set("size", size.to_string());
            }
            b"YEAR" | b"ENCD" | b"EXTR" | b"_YMH" | b"_NTT" | b"_ID3" => {
                let skip = u64::from(len).min(u64::try_from(header_size).unwrap_or(0));
                if !cursor.skip(usize::try_from(skip).unwrap_or(usize::MAX)) {
                    return Err(past_end().into());
                }
            }
            _ => {
                let take = u64::from(len).min(u64::try_from(header_size).unwrap_or(0));
                let take = usize::try_from(take).unwrap_or(usize::MAX);
                if take > MAX_TAG_VALUE {
                    return Err(Malformed::new(chunk_start, "VQF tag value too long").into());
                }
                let value = cursor.take(take).ok_or_else(too_short)?;
                match (c_text(&tag), c_text(value)) {
                    (Some(key), Some(value)) => tags.set(&key, value),
                    _ => tags.complete = false,
                }
            }
        }
        header_size -= i64::from(len);
        if header_size < 0 || cursor.eof {
            break;
        }
    }

    let sample_rate: u32 = match rate_flag {
        -1 => return Err(Malformed::new(cursor.offset(), "VQF without a COMM chunk").into()),
        44 => 44_100,
        22 => 22_050,
        11 => 11_025,
        flag if !(8..=44).contains(&flag) => {
            return Err(Malformed::new(cursor.offset(), "VQF sample rate code out of range").into());
        }
        flag => u32::try_from(flag * 1000).unwrap_or(0),
    };
    let per_channel = read_bitrate / channels;
    if !(8..=48).contains(&per_channel) {
        return Err(Malformed::new(cursor.offset(), "VQF bit rate per channel out of range").into());
    }
    let block_size: u32 = match (sample_rate / 1000, per_channel) {
        (11, 8) | (8, 8) | (11, 10) | (22, 32) => 512,
        (16, 16) | (22, 20) | (22, 24) => 1024,
        (44, 40) | (44, 48) => 2048,
        _ => return Err(Malformed::new(cursor.offset(), "VQF sample rate and bit rate not supported").into()),
    };
    let bit_rate = read_bitrate * 1000;
    let frame_bit_len = u32::try_from(bit_rate * i64::from(block_size) / i64::from(sample_rate))
        .ok()
        .filter(|&bits| i32::try_from(bits).is_ok())
        .ok_or(Malformed::new(cursor.offset(), "VQF frame size out of range"))?;
    let divisor = gcd(block_size, sample_rate);

    let mut converted = TagList {
        complete: tags.complete,
        ..TagList::default()
    };
    for (key, value) in tags.entries {
        let key = METADATA_CONV
            .iter()
            .find(|(native, _)| native.eq_ignore_ascii_case(&key))
            .map_or(key, |(_, generic)| (*generic).to_owned());
        push_converted(&mut converted, key, value);
    }
    Ok(VqfHeader {
        channels: u32::try_from(channels).unwrap_or(u32::MAX),
        bit_rate: u64::try_from(bit_rate).unwrap_or(0),
        sample_rate,
        block_size,
        frame_bit_len,
        time_base: (block_size / divisor, sample_rate / divisor),
        extradata: comm,
        tags: converted,
        data_offset: cursor.offset(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::malformed::Error;

    fn chunk(tag: &[u8; 4], data: &[u8]) -> Vec<u8> {
        let mut out = tag.to_vec();
        out.extend_from_slice(&u32::try_from(data.len()).unwrap().to_be_bytes());
        out.extend_from_slice(data);
        out
    }

    fn comm(channels: u32, kbps: u32, rate: u32) -> Vec<u8> {
        let mut data = (channels - 1).to_be_bytes().to_vec();
        data.extend_from_slice(&kbps.to_be_bytes());
        data.extend_from_slice(&rate.to_be_bytes());
        chunk(b"COMM", &data)
    }

    fn file(chunks: &[Vec<u8>]) -> Vec<u8> {
        let body: Vec<u8> = chunks.concat();
        let mut out = b"TWIN97012000".to_vec();
        out.extend_from_slice(&u32::try_from(body.len()).unwrap().to_be_bytes());
        out.extend_from_slice(&body);
        out.extend_from_slice(b"DATA\0\0\0\0");
        out
    }

    #[test]
    fn mono_22050_at_32_kbps_is_a_512_sample_frame() {
        let header = parse(&file(&[comm(1, 32, 22)])).unwrap();
        assert_eq!(
            (header.channels, header.sample_rate, header.bit_rate),
            (1, 22050, 32_000)
        );
        assert_eq!(
            (header.block_size, header.frame_bit_len, header.time_base),
            (512, 743, (256, 11025))
        );
        assert_eq!(header.data_offset, 40);
        assert!(header.decoder_supported());
    }

    #[test]
    fn every_listed_mode_has_its_block_size() {
        let modes = [
            (11, 8, 512),
            (8, 8, 512),
            (11, 10, 512),
            (22, 32, 512),
            (16, 16, 1024),
            (22, 20, 1024),
            (22, 24, 1024),
            (44, 40, 2048),
            (44, 48, 2048),
        ];
        for (rate, kbps, size) in modes {
            assert_eq!(
                parse(&file(&[comm(1, kbps, rate)])).unwrap().block_size,
                size,
                "{rate} {kbps}"
            );
        }
        assert!(parse(&file(&[comm(1, 9, 11)])).is_err());
        assert!(parse(&file(&[comm(1, 32, 12)])).is_err());
    }

    #[test]
    fn rate_codes_follow_the_reference() {
        for (code, rate) in [(44u32, 44_100u32), (22, 22_050), (11, 11_025), (8, 8000), (16, 16_000)] {
            let kbps = match code {
                44 => 48,
                22 => 32,
                11 => 8,
                8 => 8,
                _ => 16,
            };
            assert_eq!(parse(&file(&[comm(1, kbps, code)])).unwrap().sample_rate, rate);
        }
        for code in [0, 7, 45, 255, u32::MAX] {
            assert!(parse(&file(&[comm(1, 32, code)])).is_err(), "code {code}");
        }
    }

    #[test]
    fn the_channel_field_is_checked_as_a_c_int() {
        let bad = |field: u32| {
            let mut data = field.to_be_bytes().to_vec();
            data.extend_from_slice(&32u32.to_be_bytes());
            data.extend_from_slice(&22u32.to_be_bytes());
            parse(&file(&[chunk(b"COMM", &data)])).is_err()
        };
        assert!(bad(u32::MAX));
        assert!(bad(0x7FFF_FFFF));
        assert!(bad(0x8000_0000));
    }

    #[test]
    fn tags_are_converted_and_replaced_like_the_reference() {
        let header = parse(&file(&[
            comm(1, 32, 22),
            chunk(b"NAME", b"first"),
            chunk(b"AUTH", b"a"),
            chunk(b"COMT", b"c"),
            chunk(b"NAME", b"second"),
            chunk(b"XYZW", b"x"),
        ]))
        .unwrap();
        let entries: Vec<(&str, &str)> = header
            .tags
            .entries
            .iter()
            .map(|(k, v)| (k.as_str(), v.as_str()))
            .collect();
        assert_eq!(
            entries,
            vec![("comment", "c"), ("author", "a"), ("title", "second"), ("XYZW", "x")]
        );
    }

    #[test]
    fn dsiz_reads_four_bytes_whatever_its_length() {
        let header = parse(&file(&[comm(1, 32, 22), chunk(b"DSIZ", &123_456u32.to_be_bytes())])).unwrap();
        assert_eq!(header.tags.entries, vec![("size".to_owned(), "123456".to_owned())]);
        let desync = file(&[comm(1, 32, 22), chunk(b"DSIZ", b"\0\0\0\x05abcd"), chunk(b"NAME", b"x")]);
        assert!(parse(&desync).is_err());
    }

    #[test]
    fn a_value_stops_at_its_first_nul_and_a_key_too() {
        let header = parse(&file(&[
            comm(1, 32, 22),
            chunk(b"NAME", b"ab\0cd"),
            chunk(b"AB\0D", b"v"),
        ]))
        .unwrap();
        assert_eq!(
            header.tags.entries,
            vec![("title".to_owned(), "ab".to_owned()), ("AB".to_owned(), "v".to_owned())]
        );
    }

    #[test]
    fn a_value_that_is_not_utf8_marks_the_list_incomplete() {
        let header = parse(&file(&[comm(1, 32, 22), chunk(b"NAME", b"caf\xe9")])).unwrap();
        assert!(!header.tags.complete);
        assert!(header.tags.entries.is_empty());
    }

    #[test]
    fn the_header_size_decides_when_the_loop_ends() {
        // Too small for the NAME chunk header: "Malformed header".
        let mut data = file(&[comm(1, 32, 22), chunk(b"NAME", b"x")]);
        data[15] -= 5;
        assert!(parse(&data).is_err());
        // Too big: the DATA tag ends the loop all the same.
        let mut data = file(&[comm(1, 32, 22), chunk(b"NAME", b"x")]);
        data[15] += 100;
        assert!(parse(&data).is_ok());
        // Negative.
        let mut data = file(&[comm(1, 32, 22)]);
        data[12] = 0x80;
        assert!(parse(&data).is_err());
    }

    #[test]
    fn a_tag_longer_than_the_header_size_is_cut_short() {
        let mut data = b"TWIN97012000".to_vec();
        let name = [
            b"NAME".to_vec(),
            30u32.to_be_bytes().to_vec(),
            b"0123456789".repeat(3),
            b"tail".to_vec(),
        ]
        .concat();
        let body = [comm(1, 32, 22), name].concat();
        data.extend_from_slice(&u32::try_from(20 + 8 + 4).unwrap().to_be_bytes());
        data.extend_from_slice(&body);
        let header = parse(&data).unwrap();
        assert_eq!(header.tags.entries, vec![("title".to_owned(), "0123".to_owned())]);
    }

    #[test]
    fn the_second_comm_chunk_wins_and_its_bytes_are_the_extradata() {
        let header = parse(&file(&[comm(1, 32, 22), comm(2, 96, 44)])).unwrap();
        assert_eq!((header.channels, header.sample_rate), (2, 44_100));
        assert_eq!(header.extradata[3], 1);
        assert!(header.decoder_supported());
        assert!(!parse(&file(&[comm(3, 96, 22)])).unwrap().decoder_supported());
    }

    #[test]
    fn probe_scores_follow_the_reference() {
        assert_eq!(probe_score(&file(&[comm(1, 32, 22)])), PROBE_MAX);
        let mut other = file(&[comm(1, 32, 22)]);
        other[4..12].copy_from_slice(b"12345678");
        assert_eq!(probe_score(&other), PROBE_LOW);
        other[12..16].copy_from_slice(&512u32.to_be_bytes());
        assert_eq!(probe_score(&other), PROBE_EXTENSION);
        assert_eq!(probe_score(b"TWIN"), PROBE_EXTENSION);
        assert_eq!(probe_score(b"TWIX97012000"), 0);
        assert_eq!(probe_score(b""), 0);
        assert_eq!(probe_score(&file(&[comm(1, 32, 22)])[..11]), PROBE_EXTENSION);
    }

    #[test]
    fn errors_follow_the_reference() {
        let cases: [(&str, Vec<u8>); 6] = [
            ("no COMM", file(&[chunk(b"NAME", b"x")])),
            ("COMM under 12 bytes", file(&[chunk(b"COMM", &[0; 11])])),
            (
                "chunk length above INT_MAX / 2",
                file(&[comm(1, 32, 22), chunk(b"NAME", b"")[..4].to_vec(), vec![0x40, 0, 0, 0]]),
            ),
            ("empty", Vec::new()),
            ("header only", b"TWIN97012000\0\0\0\0".to_vec()),
            (
                "COMM skipped past the end",
                [b"TWIN97012000\0\0\x03\xe8COMM\0\0\x03\xe8".to_vec(), vec![0; 12]].concat(),
            ),
        ];
        for (name, data) in cases {
            assert!(matches!(parse(&data), Err(Error::Malformed(_))), "{name}");
        }
    }

    #[test]
    fn a_zero_length_read_after_the_end_fails_like_avio_read() {
        // COMM, then the file ends with header size left: the next "chunk" reads zeros and flags the end, and its empty tag
        // value read then fails.
        let mut data = file(&[comm(1, 32, 22), chunk(b"NAME", b"x")]);
        data.truncate(12 + 4 + 20);
        assert!(matches!(parse(&data), Err(Error::Malformed(_))));
    }

    #[test]
    fn a_file_of_empty_chunks_hits_the_chunk_limit() {
        let mut body = Vec::new();
        for _ in 0..=MAX_CHUNKS {
            body.extend_from_slice(&chunk(b"ZZZZ", b""));
        }
        let mut data = b"TWIN97012000".to_vec();
        data.extend_from_slice(&0x7FFF_FFFFu32.to_be_bytes());
        data.extend_from_slice(&comm(1, 32, 22));
        data.extend_from_slice(&body);
        assert!(matches!(parse(&data), Err(Error::Malformed(_))));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(data in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let _ = probe_score(&data);
            let _ = parse(&data);
            let mut tagged = b"TWIN97012000".to_vec();
            tagged.extend_from_slice(&data);
            let _ = parse(&tagged);
        }

        #[test]
        fn a_parsed_header_stays_inside_the_file(data in proptest::collection::vec(proptest::num::u8::ANY, 0..300)) {
            let mut tagged = b"TWIN97012000".to_vec();
            tagged.extend_from_slice(&comm(1, 32, 22));
            tagged.extend_from_slice(&data);
            if let Ok(header) = parse(&tagged) {
                assert!(header.data_offset <= u64::try_from(tagged.len()).unwrap());
                assert!(header.frame_bit_len > 0);
            }
        }
    }
}
