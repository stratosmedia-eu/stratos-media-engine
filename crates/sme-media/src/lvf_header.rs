// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2012 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the LVF header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/lvfdec.c @ 1041abdc962f

//! The LVF header: what `lvf_probe` and `lvf_read_header` (`libavformat/lvfdec.c`) make of an LVF file. **Not wired**
//! into `sme probe` yet.
//!
//! The probe needs `LVFF` at 0. Its score is 50 when the 32-bit value at 16 is 1 to 256, else 12. The header holds a stream
//! count at 16 (1 or 2; zero and more than two are refused), then 1012 bytes of padding, so the chunks start at 1032. Each
//! chunk is an id and a little-endian size, and the next chunk follows the body. `01fm` is an audio stream: a format tag
//! (16 bits, at the body's start), the channels (16 bits), the rate (16 bits), eight bytes, and the bit count (a byte). `00fm`
//! is a video stream. A zero id ends the header, and the audio data starts at 2056.
//!
//! **Differences** from the reader, all because the reference's `ffprobe` 8.1.3 fails on them or they are not served:
//! - Any video chunk is refused: the reference's `rawvideo` decoder fails with "Invalid pixel format" for both a known
//!   tag (`MJPG`) and an unknown one (measured).
//! - Audio format tags other than 1 (`pcm_s16le`, for any bit count: the reader's tag table, measured) and `0x55`
//!   (`mp3`, measured) are refused: the port carries only the tags it has measured.
//! - A channel count or rate of zero is refused (the reference fails on those; not separately measured).
//! - A chunk id other than `00fm`, `01fm` or zero is refused, as the reader refuses it ("patches welcome").
//! - A stream count of zero or more than two is refused, as the reader refuses it; the chunks are not counted against it.

use crate::malformed::Malformed;

/// Probe score when the value at 16 is zero or above 256: `AVPROBE_SCORE_MAX / 8`.
pub const PROBE_SCORE_LOW: u8 = 12;
/// Probe score otherwise: `AVPROBE_SCORE_EXTENSION`.
pub const PROBE_SCORE: u8 = 50;
/// The tag at 0: `LVFF`.
pub const MAGIC: [u8; 4] = *b"LVFF";
/// Where the stream count is.
pub const COUNT_AT: usize = 16;
/// Where the chunks start (after 1012 bytes of padding).
pub const CHUNKS_AT: usize = 1032;
/// Where the audio data starts (`avio_seek(pb, 2048 + 8)`).
pub const DATA_AT: u64 = 2048 + 8;
/// The audio chunk id: `01fm`.
pub const AUDIO_ID: [u8; 4] = *b"01fm";
/// The video chunk id: `00fm`.
pub const VIDEO_ID: [u8; 4] = *b"00fm";

/// One audio stream as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct LvfAudio {
    /// The codec name: `pcm_s16le` (tag 1) or `mp3` (tag 0x55).
    pub codec_name: &'static str,
    /// Channels (1 to 65535).
    pub channels: u32,
    /// Sample rate in Hz (1 to 65535).
    pub sample_rate: u32,
    /// Bits per coded sample.
    pub bits: u32,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LvfHeader {
    /// The audio streams, in chunk order.
    pub audio: Vec<LvfAudio>,
    /// Where the audio data starts: [`DATA_AT`].
    pub data_offset: u64,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_r8` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: usize) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = data.get(at..) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn le16(data: &[u8], at: usize) -> u16 {
    u16::from_le_bytes(read_bytes::<2>(data, at))
}

fn le32(data: &[u8], at: usize) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

/// The probe score: 0 without the `LVFF` tag; otherwise [`PROBE_SCORE`] when the value at 16 is 1 to 256, else
/// [`PROBE_SCORE_LOW`].
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) != MAGIC {
        return 0;
    }
    let value = le32(data, COUNT_AT);
    if value == 0 || value > 256 {
        PROBE_SCORE_LOW
    } else {
        PROBE_SCORE
    }
}

/// The codec the reader's wav tag table gives the tags the port carries: tag 1 is `pcm_s16le`, 0x55 is `mp3`.
fn audio_codec(tag: u16) -> Option<&'static str> {
    match tag {
        1 => Some("pcm_s16le"),
        0x55 => Some("mp3"),
        _ => None,
    }
}

/// Parses the LVF header.
///
/// # Errors
///
/// [`Malformed`] when the stream count is zero or above two, a chunk is not an audio chunk or the zero end chunk, an audio
/// chunk has a tag the port does not carry, or its channels or rate are zero, or the file ends before the header does.
pub fn parse(data: &[u8]) -> Result<LvfHeader, Malformed> {
    let count = le32(data, COUNT_AT);
    if count == 0 {
        return Err(Malformed::new(COUNT_AT as u64, "LVF stream count is zero"));
    }
    if count > 2 {
        return Err(Malformed::new(COUNT_AT as u64, "LVF more than two streams"));
    }
    let mut pos = CHUNKS_AT;
    let mut audio = Vec::new();
    loop {
        if pos + 8 > data.len() {
            return Err(Malformed::new(pos as u64, "LVF file ends before the zero chunk"));
        }
        let id = read_bytes::<4>(data, pos);
        let size = le32(data, pos + 4) as usize;
        let body = pos + 8;
        if id == [0, 0, 0, 0] {
            break;
        }
        if id == VIDEO_ID {
            return Err(Malformed::new(
                pos as u64,
                "LVF video stream: the reference cannot open it",
            ));
        }
        if id != AUDIO_ID {
            return Err(Malformed::new(pos as u64, "LVF chunk id not one the reader takes"));
        }
        let tag = le16(data, body);
        let codec_name =
            audio_codec(tag).ok_or(Malformed::new(body as u64, "LVF audio tag not carried by the port"))?;
        let channels = u32::from(le16(data, body + 2));
        let sample_rate = u32::from(le16(data, body + 4));
        let bits = u32::from(read_bytes::<1>(data, body + 14)[0]);
        if channels == 0 || sample_rate == 0 {
            return Err(Malformed::new(body as u64, "LVF audio channels or rate zero"));
        }
        audio.push(LvfAudio {
            codec_name,
            channels,
            sample_rate,
            bits,
        });
        pos = body
            .checked_add(size)
            .ok_or(Malformed::new(pos as u64, "LVF chunk size overflows"))?;
    }
    Ok(LvfHeader {
        audio,
        data_offset: DATA_AT,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chunk with an id and a body.
    fn chunk(id: &[u8; 4], body: &[u8]) -> Vec<u8> {
        let mut out = id.to_vec();
        out.extend_from_slice(&(body.len() as u32).to_le_bytes());
        out.extend_from_slice(body);
        out
    }

    /// An audio body: tag, channels, rate, eight bytes, bits.
    fn audio_body(tag: u16, channels: u16, rate: u16, bits: u8) -> Vec<u8> {
        let mut b = vec![0u8; 16];
        b[0..2].copy_from_slice(&tag.to_le_bytes());
        b[2..4].copy_from_slice(&channels.to_le_bytes());
        b[4..6].copy_from_slice(&rate.to_le_bytes());
        b[14] = bits;
        b
    }

    /// An LVF file with the given count, the chunks, the zero end chunk and the padding to the data.
    fn file(count: u32, chunks: &[Vec<u8>]) -> Vec<u8> {
        let mut out = vec![0u8; CHUNKS_AT];
        out[0..4].copy_from_slice(&MAGIC);
        out[COUNT_AT..COUNT_AT + 4].copy_from_slice(&count.to_le_bytes());
        for c in chunks {
            out.extend_from_slice(c);
        }
        out.extend_from_slice(&[0u8; 8]);
        out.resize(2056 + 64, 0x77);
        out
    }

    #[test]
    fn pcm_and_mp3_audio_chunks_give_their_codecs_and_fields() {
        let pcm = parse(&file(1, &[chunk(&AUDIO_ID, &audio_body(1, 2, 44_100, 16))])).expect("pcm");
        assert_eq!(
            pcm.audio,
            vec![LvfAudio {
                codec_name: "pcm_s16le",
                channels: 2,
                sample_rate: 44_100,
                bits: 16
            }]
        );
        assert_eq!(pcm.data_offset, 2056);
        let mp3 = parse(&file(1, &[chunk(&AUDIO_ID, &audio_body(0x55, 1, 22_050, 16))])).expect("mp3");
        assert_eq!(mp3.audio[0].codec_name, "mp3");
    }

    #[test]
    fn video_and_unknown_chunks_and_tags_are_refused() {
        assert!(parse(&file(1, &[chunk(&VIDEO_ID, &[0u8; 32])])).is_err(), "video");
        assert!(
            parse(&file(1, &[chunk(b"XXfm", &audio_body(1, 2, 22_050, 16))])).is_err(),
            "unknown chunk id"
        );
        assert!(
            parse(&file(1, &[chunk(&AUDIO_ID, &audio_body(2, 2, 22_050, 16))])).is_err(),
            "tag 2 not carried"
        );
    }

    #[test]
    fn stream_count_and_zero_fields_are_refused() {
        assert!(
            parse(&file(0, &[chunk(&AUDIO_ID, &audio_body(1, 2, 22_050, 16))])).is_err(),
            "zero streams"
        );
        assert!(
            parse(&file(3, &[chunk(&AUDIO_ID, &audio_body(1, 2, 22_050, 16))])).is_err(),
            "three streams"
        );
        assert!(
            parse(&file(1, &[chunk(&AUDIO_ID, &audio_body(1, 0, 22_050, 16))])).is_err(),
            "channels zero"
        );
        assert!(
            parse(&file(1, &[chunk(&AUDIO_ID, &audio_body(1, 2, 0, 16))])).is_err(),
            "rate zero"
        );
    }

    #[test]
    fn a_file_that_ends_before_the_zero_chunk_is_refused() {
        let mut bytes = file(1, &[chunk(&AUDIO_ID, &audio_body(1, 2, 22_050, 16))]);
        bytes.truncate(CHUNKS_AT + 8 + 4);
        assert!(parse(&bytes).is_err());
    }

    #[test]
    fn probe_scores_by_the_count_field() {
        assert_eq!(probe_score(&file(1, &[])), PROBE_SCORE);
        assert_eq!(probe_score(&file(0, &[])), PROBE_SCORE_LOW);
        assert_eq!(probe_score(&file(300, &[])), PROBE_SCORE_LOW);
        let mut no_tag = file(1, &[]);
        no_tag[0] = b'X';
        assert_eq!(probe_score(&no_tag), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
