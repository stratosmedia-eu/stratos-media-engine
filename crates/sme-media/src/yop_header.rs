// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (C) 2010 Mohamed Naufal Basheer <naufal11@gmail.com>
// Copyright (C) 2009 Thomas P. Higdon <thomas.p.higdon@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported the Psygnosis YOP header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/yop.c @ 1041abdc962f

//! The Psygnosis YOP header: what `yop_probe` and `yop_read_header` (`libavformat/yop.c`) make of a YOP file, a video
//! stream of YOP frames with a fixed IMA APC audio stream. **Not wired** into `sme probe` yet.
//!
//! The probe needs `YO` at 0, the bytes at 2 and 3 below 10, non-zero bytes at 6 and 7, even bytes at 8 and 10 (the picture
//! size's low bits), and the 16-bit value at 18 (the audio block length) at least 920 and below the palette count at 12 times
//! 3 plus 4, plus the frame size at 7 times 2048; its score is 75.
//!
//! The header is little-endian: the frame rate at 6, the frame size in 2048-byte units at 7, the width and height at 8 and 10,
//! and an 8-byte extradata block at 12. Its first byte is the palette count (the palette is that times 3 plus 4 bytes), and
//! its bytes 6 and 7 are the audio block length. The audio block must be at least 920 bytes and, with the palette, smaller than
//! the frame. The video is `yop` with a sample aspect ratio of 1:2, a time base of one over the frame rate and a bit rate of
//! `8 * (frame size - audio block) * frame rate`. The audio is `adpcm_ima_apc`, mono, at 22050 Hz. The data starts at 2048.
//!
//! **Differences** from the reader:
//! - A width or height that is odd is refused: the reference's `yop` decoder fails with "YOP has invalid dimensions" (measured
//!   on an odd width; the height is refused the same way, not measured).
//! - A frame rate of zero keeps the time base the reader gives an invalid one: `ffprobe` shows 1/90000 and no bit rate
//!   (measured), and the port does the same.
//! - The audio stream's time base is the default 1/90000 (the reader sets none; measured).
//! - The packets are not read.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX * 3 / 4`.
pub const PROBE_SCORE: u8 = 75;
/// The tag at 0: `YO`.
pub const MAGIC: [u8; 2] = *b"YO";
/// The data offset: the frames start at 2048.
pub const DATA_OFFSET: u64 = 2048;
/// The audio sample rate the reader sets.
pub const AUDIO_RATE: u32 = 22_050;
/// The default time base of a stream with an invalid one: 1/90000.
pub const DEFAULT_TIME_BASE_DEN: u32 = 90_000;
/// The shortest audio block the reader accepts (1840 samples at a nibble each, 920 bytes).
pub const MIN_AUDIO_BLOCK: u32 = 920;
/// The extradata size the reader takes.
pub const EXTRADATA_LEN: usize = 8;
/// The header size: the 8 extradata bytes at 12 end at 20.
pub const HEADER_LEN: usize = 12 + EXTRADATA_LEN;

/// The video stream as the reader makes it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct YopVideo {
    /// Width in pixels (even).
    pub width: u32,
    /// Height in pixels (even).
    pub height: u32,
    /// Frame rate (the time base is one over it, or 1/90000 for a zero rate).
    pub frame_rate: u32,
    /// Time base numerator.
    pub time_base_num: u32,
    /// Time base denominator.
    pub time_base_den: u32,
    /// Bit rate: `8 * (frame size - audio block) * frame rate` (0 for a zero frame rate).
    pub bit_rate: u64,
    /// Frame size in bytes (the 2048-byte units times 2048).
    pub frame_size: u32,
    /// Audio block length in bytes.
    pub audio_block_length: u32,
    /// Palette size in bytes: the palette count times 3 plus 4.
    pub palette_size: u32,
}

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct YopHeader {
    /// The video stream (`yop`, sample aspect ratio 1:2).
    pub video: YopVideo,
    /// The audio stream: `adpcm_ima_apc`, mono, 22050 Hz.
    pub audio_sample_rate: u32,
    /// Where the frames start: [`DATA_OFFSET`].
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

/// The probe score: [`PROBE_SCORE`] when the input matches the reader's checks (see the module docs); else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<2>(data, 0) != MAGIC {
        return 0;
    }
    let b = |at: usize| read_bytes::<1>(data, at)[0];
    let audio_block = u32::from(le16(data, 18));
    let max_block = u32::from(b(12)) * 3 + 4 + u32::from(b(7)) * 2048;
    let ok = b(2) < 10
        && b(3) < 10
        && b(6) != 0
        && b(7) != 0
        && b(8) & 1 == 0
        && b(10) & 1 == 0
        && audio_block >= MIN_AUDIO_BLOCK
        && audio_block < max_block;
    if ok { PROBE_SCORE } else { 0 }
}

/// Parses the YOP header.
///
/// # Errors
///
/// [`Malformed`] when the file is shorter than the 20-byte header, the width or height is odd, the audio block is below
/// 920 bytes, or the audio block and the palette do not fit in the frame.
pub fn parse(data: &[u8]) -> Result<YopHeader, Malformed> {
    if data.len() < HEADER_LEN {
        return Err(Malformed::new(data.len() as u64, "YOP file shorter than its header"));
    }
    let frame_rate = u32::from(read_bytes::<1>(data, 6)[0]);
    let frame_size = u32::from(read_bytes::<1>(data, 7)[0]) * 2048;
    let width = u32::from(le16(data, 8));
    let height = u32::from(le16(data, 10));
    if width % 2 != 0 || height % 2 != 0 {
        return Err(Malformed::new(8, "YOP picture dimensions are odd"));
    }
    let palette_count = u32::from(read_bytes::<1>(data, 12)[0]);
    let palette_size = palette_count * 3 + 4;
    let audio_block_length = u32::from(le16(data, 18));
    if audio_block_length < MIN_AUDIO_BLOCK || audio_block_length + palette_size >= frame_size {
        return Err(Malformed::new(18, "YOP audio block or palette does not fit the frame"));
    }
    let (time_base_num, time_base_den, bit_rate) = if frame_rate == 0 {
        (1, DEFAULT_TIME_BASE_DEN, 0)
    } else {
        (
            1,
            frame_rate,
            8 * u64::from(frame_size - audio_block_length) * u64::from(frame_rate),
        )
    };
    Ok(YopHeader {
        video: YopVideo {
            width,
            height,
            frame_rate,
            time_base_num,
            time_base_den,
            bit_rate,
            frame_size,
            audio_block_length,
            palette_size,
        },
        audio_sample_rate: AUDIO_RATE,
        data_offset: DATA_OFFSET,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A YOP header of 2048 bytes with the given fields.
    fn file(frame_rate: u8, units: u8, width: u16, height: u16, palette_count: u8, audio_block: u16) -> Vec<u8> {
        let mut out = vec![0u8; 2048];
        out[0..2].copy_from_slice(&MAGIC);
        out[2] = 1;
        out[3] = 2;
        out[6] = frame_rate;
        out[7] = units;
        out[8..10].copy_from_slice(&width.to_le_bytes());
        out[10..12].copy_from_slice(&height.to_le_bytes());
        out[12] = palette_count;
        out[18..20].copy_from_slice(&audio_block.to_le_bytes());
        out
    }

    #[test]
    fn header_reads_the_video_and_audio_streams() {
        let header = parse(&file(25, 2, 320, 200, 16, 920)).expect("header");
        assert_eq!((header.video.width, header.video.height), (320, 200));
        assert_eq!((header.video.time_base_num, header.video.time_base_den), (1, 25));
        assert_eq!(header.video.bit_rate, 8 * (4096 - 920) * 25);
        assert_eq!((header.video.palette_size, header.video.frame_size), (52, 4096));
        assert_eq!(header.audio_sample_rate, 22_050);
        assert_eq!(header.data_offset, 2048);
    }

    #[test]
    fn a_zero_frame_rate_uses_the_default_time_base_and_no_bit_rate() {
        let header = parse(&file(0, 2, 320, 200, 16, 920)).expect("header");
        assert_eq!((header.video.time_base_num, header.video.time_base_den), (1, 90_000));
        assert_eq!(header.video.bit_rate, 0);
    }

    #[test]
    fn odd_dimensions_small_audio_blocks_and_big_palettes_are_refused() {
        assert!(parse(&file(25, 2, 321, 200, 16, 920)).is_err(), "odd width");
        assert!(parse(&file(25, 2, 320, 201, 16, 920)).is_err(), "odd height");
        assert!(parse(&file(25, 2, 320, 200, 16, 900)).is_err(), "audio block 900");
        assert!(
            parse(&file(25, 1, 320, 200, 255, 1840)).is_err(),
            "palette overflows the frame"
        );
    }

    #[test]
    fn a_cut_header_is_refused() {
        let bytes = file(25, 2, 320, 200, 16, 920);
        assert!(parse(&bytes[..16]).is_err());
    }

    #[test]
    fn probe_needs_the_tag_the_bytes_and_the_audio_block_range() {
        assert_eq!(probe_score(&file(25, 2, 320, 200, 16, 920)), PROBE_SCORE);
        assert_eq!(probe_score(&file(25, 2, 321, 200, 16, 920)), 0, "odd width");
        assert_eq!(probe_score(&file(25, 2, 320, 200, 16, 900)), 0, "audio block under 920");
        let mut no_tag = file(25, 2, 320, 200, 16, 920);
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
