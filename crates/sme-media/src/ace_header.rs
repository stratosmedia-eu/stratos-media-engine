// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2020 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the tri-Ace Audio Container (ACE) header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/acedec.c @ 1041abdc962f

//! The tri-Ace Audio Container (ACE) header: what `ace_probe` and `ace_read_header` (`libavformat/acedec.c`) make
//! of an ACE file, which holds ATRAC3 audio. **Not wired** into `sme probe` yet.
//!
//! The probe needs the big-endian tag `AAC ` at 0, at least `0x44` bytes, an `ASC ` tag at the offset stored at `0x40`
//! (between `0x44` and the length minus 4); its score is `AVPROBE_SCORE_MAX / 2 + 1` (51). The reader then reads the
//! `ASC ` block at that offset: the codec at block + 240, the channel count at block + 244 (1 to 8), the size at
//! block + 248 (not zero) and the rate at block + 252 (positive). The codec picks the block align per channel: 0x60
//! (codec 4), 0x98 (codec 5) or 0xC0 (anything else). The duration is `(size / block align) * 1024` samples, and the
//! packets start 272 bytes into the block. The 14-byte extradata is built from the channels and the codec.
//!
//! **Differences** from the reader:
//! - An odd channel count with codec 4 (joint stereo) is refused: the reference's `ffprobe` 8.1.3 fails to open the
//!   decoder ("Invalid joint stereo channel configuration"; measured on codec 4 at 1 to 8 channels, and codecs 5 and 6
//!   open at every count).
//! - A rate above `i32::MAX` is refused: the reader keeps it in a C `int`, where it is negative.
//! - Every read past the end of the input gives zero, as `avio_rb32` does at end of file.
//! - The reader's packet reading (`block align` bytes per packet) is not ported.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX / 2 + 1`.
pub const PROBE_SCORE: u8 = 51;
/// The tag at 0: `AAC `.
pub const AAC: [u8; 4] = *b"AAC ";
/// The tag of the `ASC ` block: `ASC `.
pub const ASC: [u8; 4] = *b"ASC ";
/// Where the offset of the `ASC ` block is (after the `AAC ` tag and the fields before it).
pub const ASC_POS_AT: usize = 0x40;
/// The shortest input the probe accepts (`buf_size < 0x44` is refused).
pub const MIN_PROBE_LEN: usize = 0x44;
/// Where the codec is in the `ASC ` block (`skip 0xec` after the tag).
pub const CODEC_AT: usize = 4 + 0xEC;
/// Where the channel count is.
pub const CHANNELS_AT: usize = CODEC_AT + 4;
/// Where the size is.
pub const SIZE_AT: usize = CHANNELS_AT + 4;
/// Where the rate is.
pub const RATE_AT: usize = SIZE_AT + 4;
/// The packets start this many bytes into the `ASC ` block (after the 16 bytes the reader skips).
pub const DATA_AT: usize = RATE_AT + 4 + 16;
/// The size of the extradata the reader builds.
pub const EXTRADATA_LEN: usize = 14;
/// The duration unit: 1024 samples per block.
pub const SAMPLES_PER_BLOCK: u64 = 1024;
/// The most channels the reader accepts.
pub const MAX_CHANNELS: u32 = 8;

/// The header as the reader makes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AceHeader {
    /// Channels, 1 to 8 (even for codec 4).
    pub channels: u32,
    /// Sample rate in Hz, 1 to `i32::MAX`.
    pub sample_rate: u32,
    /// The codec field of the `ASC ` block (4, 5 or another value).
    pub codec: u32,
    /// Block align: `(0x60, 0x98 or 0xC0) * channels`.
    pub block_align: u32,
    /// The duration in samples: `(size / block align) * 1024`.
    pub duration: u64,
    /// The 14-byte extradata the reader builds.
    pub extradata: [u8; EXTRADATA_LEN],
    /// Where the packets start: the `ASC ` block plus [`DATA_AT`].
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

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the input has the `AAC ` tag, is at least [`MIN_PROBE_LEN`] bytes long, and has
/// an `ASC ` tag at the offset stored at [`ASC_POS_AT`] (which lies between 0x44 and the length minus 4); else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if read_bytes::<4>(data, 0) != AAC || data.len() < MIN_PROBE_LEN {
        return 0;
    }
    let asc = be32(data, ASC_POS_AT) as usize;
    let last_asc = data.len().saturating_sub(4);
    if asc < 0x44 || asc > last_asc {
        return 0;
    }
    if read_bytes::<4>(data, asc) == ASC {
        PROBE_SCORE
    } else {
        0
    }
}

/// The 14-byte extradata: little-endian words 1, `2048 * channels`, 0, the joint-stereo flag (codec 4), the same flag,
/// 1 and 0, as the reader writes them with `AV_WL16`.
fn extradata(codec: u32, channels: u32) -> [u8; EXTRADATA_LEN] {
    let joint = u16::from(codec == 4);
    let words: [u16; 7] = [1, (2048 * channels) as u16, 0, joint, joint, 1, 0];
    let mut out = [0u8; EXTRADATA_LEN];
    for (i, word) in words.iter().enumerate() {
        if let Some(dst) = out.get_mut(i * 2..i * 2 + 2) {
            dst.copy_from_slice(&word.to_le_bytes());
        }
    }
    out
}

/// Parses the ACE header.
///
/// # Errors
///
/// [`Malformed`] when the `ASC ` offset is below 0x44 or the `ASC ` tag is missing, the channel count is zero or above
/// [`MAX_CHANNELS`], an odd channel count is used with codec 4, the size is zero, or the rate is zero or above `i32::MAX`.
pub fn parse(data: &[u8]) -> Result<AceHeader, Malformed> {
    let asc = be32(data, ASC_POS_AT) as usize;
    if asc < 0x44 {
        return Err(Malformed::new(ASC_POS_AT as u64, "ACE ASC offset below 0x44"));
    }
    if read_bytes::<4>(data, asc) != ASC {
        return Err(Malformed::new(asc as u64, "ACE ASC tag missing"));
    }
    let codec = be32(data, asc + CODEC_AT);
    let channels = be32(data, asc + CHANNELS_AT);
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Malformed::new(
            (asc + CHANNELS_AT) as u64,
            "ACE channel count out of range 1 to 8",
        ));
    }
    if codec == 4 && channels % 2 == 1 {
        return Err(Malformed::new(
            (asc + CODEC_AT) as u64,
            "ACE codec 4 needs an even channel count",
        ));
    }
    let size = be32(data, asc + SIZE_AT);
    if size == 0 {
        return Err(Malformed::new((asc + SIZE_AT) as u64, "ACE size is zero"));
    }
    let rate = be32(data, asc + RATE_AT);
    if rate == 0 || rate > i32::MAX as u32 {
        return Err(Malformed::new((asc + RATE_AT) as u64, "ACE sample rate not usable"));
    }
    let per_channel = match codec {
        4 => 0x60,
        5 => 0x98,
        _ => 0xC0,
    };
    let block_align = per_channel * channels;
    Ok(AceHeader {
        channels,
        sample_rate: rate,
        codec,
        block_align,
        duration: u64::from(size / block_align) * SAMPLES_PER_BLOCK,
        extradata: extradata(codec, channels),
        data_offset: (asc + DATA_AT) as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ACE file with the `ASC ` block at 0x44, the given codec, channels, size and rate, and `len` bytes.
    fn file(codec: u32, channels: u32, size: u32, rate: u32, len: usize) -> Vec<u8> {
        let asc = 0x44usize;
        let mut out = vec![0x7Eu8; len.max(asc + DATA_AT + 16)];
        out[0..4].copy_from_slice(&AAC);
        out[ASC_POS_AT..ASC_POS_AT + 4].copy_from_slice(&(asc as u32).to_be_bytes());
        out[asc..asc + 4].copy_from_slice(&ASC);
        out[asc + CODEC_AT..asc + CODEC_AT + 4].copy_from_slice(&codec.to_be_bytes());
        out[asc + CHANNELS_AT..asc + CHANNELS_AT + 4].copy_from_slice(&channels.to_be_bytes());
        out[asc + SIZE_AT..asc + SIZE_AT + 4].copy_from_slice(&size.to_be_bytes());
        out[asc + RATE_AT..asc + RATE_AT + 4].copy_from_slice(&rate.to_be_bytes());
        out
    }

    #[test]
    fn stereo_codec_four_reads_every_field() {
        let header = parse(&file(4, 2, 0x60 * 2 * 100, 44_100, 0x800)).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.block_align, 0x60 * 2);
        assert_eq!(header.duration, 100 * 1024);
        assert_eq!(header.data_offset, 0x44 + DATA_AT as u64);
        assert_eq!(&header.extradata[0..2], &1u16.to_le_bytes());
        assert_eq!(&header.extradata[2..4], &(2048u16 * 2).to_le_bytes());
        assert_eq!(
            &header.extradata[6..8],
            &1u16.to_le_bytes(),
            "joint-stereo flag for codec 4"
        );
    }

    #[test]
    fn codecs_five_and_six_use_their_own_block_align_and_no_joint_flag() {
        let five = parse(&file(5, 1, 0x98 * 150, 22_050, 0x800)).expect("codec 5");
        assert_eq!((five.block_align, five.duration), (0x98, 150 * 1024));
        assert_eq!(&five.extradata[6..8], &0u16.to_le_bytes());
        let six = parse(&file(6, 3, 0xC0 * 3 * 40, 48_000, 0x800)).expect("codec 6");
        assert_eq!(six.block_align, 0xC0 * 3);
    }

    #[test]
    fn codec_four_with_an_odd_channel_count_is_refused() {
        assert!(parse(&file(4, 1, 0x60 * 60, 44_100, 0x800)).is_err(), "one channel");
        assert!(
            parse(&file(4, 3, 0x60 * 3 * 60, 44_100, 0x800)).is_err(),
            "three channels"
        );
        assert!(
            parse(&file(5, 3, 0x98 * 3 * 60, 44_100, 0x800)).is_ok(),
            "codec 5 opens at three"
        );
    }

    #[test]
    fn channel_size_and_rate_refusals_follow_the_reader() {
        assert!(parse(&file(4, 0, 0x60 * 60, 44_100, 0x800)).is_err(), "channels zero");
        assert!(
            parse(&file(4, 9, 0x60 * 9 * 60, 44_100, 0x800)).is_err(),
            "channels nine"
        );
        assert!(parse(&file(4, 2, 0, 44_100, 0x800)).is_err(), "size zero");
        assert!(parse(&file(4, 2, 0x60 * 2 * 60, 0, 0x800)).is_err(), "rate zero");
        assert!(
            parse(&file(4, 2, 0x60 * 2 * 60, 0x8000_0000, 0x800)).is_err(),
            "rate above i32::MAX"
        );
    }

    #[test]
    fn missing_asc_tag_is_refused_and_so_is_a_probe_without_it() {
        let mut bytes = file(4, 2, 0x60 * 2 * 60, 44_100, 0x800);
        bytes[0x44] = b'X';
        assert!(parse(&bytes).is_err(), "ASC tag missing");
        assert_eq!(probe_score(&bytes), 0);
        assert_eq!(probe_score(&file(4, 2, 0x60 * 2 * 60, 44_100, 0x800)), PROBE_SCORE);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
