// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2016 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the Bonk header reader to Rust, 2026-11-05.
// Derived from: ffmpeg/libavformat/bonk.c @ 1041abdc962f

//! The Bonk header: what `bonk_probe` and `bonk_read_header` (`libavformat/bonk.c`) make of a raw Bonk file.
//! **Not wired** into `sme probe` yet.
//!
//! A Bonk file has no magic at the start. Its header is a zero byte, the tag `BONK`, and 17 bytes of extradata: a version
//! byte (not checked), the total sample count (little-endian), the sample rate, the channel count (one byte) and a block
//! size. The probe looks for that zero byte and tag anywhere in the first part of the file, and the reader scans from the
//! start of the file to the first such tag.
//!
//! **Not ported:** a file that starts with an ID3v2 tag before `BONK` (the reader parses the tag's APIC and PRIV metadata).
//! Such a file is refused with [`Error::Unsupported`], so it goes to the fallback. A sample rate of zero or above
//! `i32::MAX` is refused the same way: the reader would build a stream with a time base the crate cannot describe.
//!
//! **Differences** from the reader: every read past the end of the input gives zero, as `avio_r8` does at end of file;
//! a short extradata is refused as the reader's `ffio_read_size` error is.

use crate::malformed::{Error, Malformed};

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The tag after the zero byte: `BONK`.
pub const BONK_TAG: [u8; 4] = *b"BONK";
/// The tag of an ID3v2 header after the zero byte, as it is read: ` ID3` (the reader then seeks back three bytes).
pub const ID3_TAG: [u8; 4] = *b" ID3";
/// Extradata bytes after the tag (`ff_get_extradata(s, ..., 17)`).
pub const EXTRADATA_BYTES: usize = 17;
/// Probe: the largest block size the probe accepts (`AV_RL16 > 2048` is refused).
pub const MAX_BLOCK_SIZE: u16 = 2048;
/// Probe: bytes the probe needs after a candidate zero byte (`buf_size - 22`).
pub const PROBE_WINDOW: usize = 22;

/// The stream the reader declares.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct BonkHeader {
    /// Sample rate in Hz (`extradata + 5`), above zero and at most `i32::MAX`.
    pub sample_rate: u32,
    /// Channels (`extradata[9]`), at least one.
    pub channels: u8,
    /// The stream duration in samples per channel: the total sample count divided by the channels, in `uint32_t`.
    pub duration: u32,
    /// Where the audio data starts: after the extradata.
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

/// The probe score: [`PROBE_SCORE`] when a zero byte is followed by `BONK` and the fields after it are plausible (the
/// first match decides); else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    let len = data.len();
    for i in 0..len.saturating_sub(PROBE_WINDOW) {
        let zero = data.get(i).copied().unwrap_or(0);
        if zero != 0 || read_bytes::<4>(data, i + 1) != BONK_TAG {
            continue;
        }
        return if plausible_fields(data, i + 1 + BONK_TAG.len()) {
            PROBE_SCORE
        } else {
            0
        };
    }
    0
}

/// The probe's field checks on the extradata that starts at `at`: the version byte is zero, the sample count, the rate, the
/// channel count and the byte at extradata 14 are not zero, the block size is 1 to 2048, and the last field is not zero.
fn plausible_fields(data: &[u8], at: usize) -> bool {
    let version = read_bytes::<1>(data, at)[0];
    let total = u32::from_le_bytes(read_bytes::<4>(data, at + 1));
    let rate = u32::from_le_bytes(read_bytes::<4>(data, at + 5));
    let channels = read_bytes::<1>(data, at + 9)[0];
    let block = u16::from_le_bytes(read_bytes::<2>(data, at + 12));
    let last = u16::from_le_bytes(read_bytes::<2>(data, at + 15));
    version == 0
        && total != 0
        && rate != 0
        && channels != 0
        && block != 0
        && block <= MAX_BLOCK_SIZE
        && read_bytes::<1>(data, at + 14)[0] != 0
        && last != 0
}

/// Parses the Bonk header.
///
/// # Errors
///
/// [`Malformed`] when no zero byte followed by `BONK` is found, a zero byte is followed by something other than `BONK` or
/// an ID3 tag, the 17 bytes of extradata are cut, or the channel count is zero. [`Error::Unsupported`] for an ID3v2 tag
/// before `BONK` and for a sample rate of zero or above `i32::MAX`.
pub fn parse(data: &[u8]) -> Result<BonkHeader, Error> {
    // The reader reads byte by byte: a zero byte is followed by four bytes that must be `BONK` (the header) or ` ID3`.
    let mut pos: usize = 0;
    let tag_end = loop {
        let Some(&byte) = data.get(pos) else {
            return Err(Malformed::new(u64::try_from(pos).unwrap_or(u64::MAX), "Bonk tag not found").into());
        };
        pos = pos
            .checked_add(1)
            .ok_or_else(|| Malformed::new(u64::MAX, "Bonk offset overflows"))?;
        if byte != 0 {
            continue;
        }
        let tag = read_bytes::<4>(data, pos);
        pos = pos
            .checked_add(4)
            .ok_or_else(|| Malformed::new(u64::MAX, "Bonk offset overflows"))?;
        if tag == BONK_TAG {
            break pos;
        }
        if tag == ID3_TAG {
            return Err(Error::Unsupported("Bonk file with an ID3v2 tag before the header"));
        }
        let at = u64::try_from(pos.saturating_sub(5)).unwrap_or(u64::MAX);
        return Err(Malformed::new(at, "Bonk zero byte not followed by the tag").into());
    };
    let extradata = data
        .get(tag_end..tag_end.saturating_add(EXTRADATA_BYTES))
        .and_then(|bytes| <&[u8; EXTRADATA_BYTES]>::try_from(bytes).ok())
        .ok_or_else(|| Malformed::new(u64::try_from(tag_end).unwrap_or(u64::MAX), "Bonk extradata cut short"))?;
    let total_samples = u32::from_le_bytes([extradata[1], extradata[2], extradata[3], extradata[4]]);
    let sample_rate = u32::from_le_bytes([extradata[5], extradata[6], extradata[7], extradata[8]]);
    let channels = extradata[9];
    if channels == 0 {
        let at = u64::try_from(tag_end + 9).unwrap_or(u64::MAX);
        return Err(Malformed::new(at, "Bonk channel count zero").into());
    }
    if sample_rate == 0 || i32::try_from(sample_rate).is_err() {
        return Err(Error::Unsupported("Bonk sample rate zero or above i32::MAX"));
    }
    Ok(BonkHeader {
        sample_rate,
        channels,
        duration: total_samples / u32::from(channels),
        data_offset: u64::try_from(tag_end + EXTRADATA_BYTES).unwrap_or(u64::MAX),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The 17 extradata bytes: version 0, total samples, rate, channels, a zero field, block size 1024, one, one.
    fn extradata(total: u32, rate: u32, channels: u8) -> Vec<u8> {
        let mut out = vec![0u8];
        out.extend_from_slice(&total.to_le_bytes());
        out.extend_from_slice(&rate.to_le_bytes());
        out.push(channels);
        out.extend_from_slice(&[0, 0]);
        out.extend_from_slice(&1024u16.to_le_bytes());
        out.push(1);
        out.extend_from_slice(&1u16.to_le_bytes());
        out
    }

    /// A file: `prefix`, a zero byte, `BONK`, the extradata, then `audio`.
    fn file(prefix: &[u8], total: u32, rate: u32, channels: u8, audio: &[u8]) -> Vec<u8> {
        let mut out = prefix.to_vec();
        out.push(0);
        out.extend_from_slice(b"BONK");
        out.extend_from_slice(&extradata(total, rate, channels));
        out.extend_from_slice(audio);
        out
    }

    #[test]
    fn header_reads_rate_channels_duration_and_data_offset() {
        let bytes = file(&[], 1000, 22_050, 3, &[1, 2, 3]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.sample_rate, 22_050);
        assert_eq!(header.channels, 3);
        assert_eq!(header.duration, 333, "1000 samples over three channels");
        assert_eq!(header.data_offset, 1 + 4 + 17);
    }

    #[test]
    fn garbage_before_the_zero_byte_is_skipped() {
        let bytes = file(b"abc", 64, 8_000, 1, &[]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.data_offset, 3 + 1 + 4 + 17);
    }

    #[test]
    fn probe_finds_the_tag_and_checks_the_fields() {
        assert_eq!(probe_score(&file(b"xyz", 100, 22_050, 2, &[0; 8])), PROBE_SCORE);
        assert_eq!(probe_score(&file(&[], 0, 22_050, 2, &[0; 8])), 0, "zero sample count");
        assert_eq!(probe_score(&file(&[], 100, 0, 2, &[0; 8])), 0, "zero rate");
        assert_eq!(probe_score(&file(&[], 100, 22_050, 0, &[0; 8])), 0, "zero channels");
        assert_eq!(
            probe_score(&file(&[], 100, 22_050, 2, &[])),
            0,
            "too short for the probe window"
        );
        assert_eq!(probe_score(b"no tag here at all, no zero byte before BONK"), 0);
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(b"no zero byte here").is_err(), "no tag");
        let mut wrong_tag = file(&[], 10, 8_000, 1, &[]);
        wrong_tag[1] = b'X';
        assert!(parse(&wrong_tag).is_err(), "zero byte not followed by BONK");
        assert!(parse(&file(&[], 10, 8_000, 0, &[])).is_err(), "zero channels");
        let cut = file(&[], 10, 8_000, 1, &[]);
        assert!(parse(&cut[..cut.len() - 1]).is_err(), "extradata cut short");
        assert!(
            matches!(parse(&file(&[], 10, 0, 1, &[])), Err(Error::Unsupported(_))),
            "zero rate"
        );
        assert!(
            matches!(parse(&file(&[], 10, 0x8000_0000, 1, &[])), Err(Error::Unsupported(_))),
            "rate above i32::MAX"
        );
    }

    #[test]
    fn id3_before_the_header_is_left_to_the_fallback() {
        let mut bytes = vec![0u8];
        bytes.extend_from_slice(b" ID3");
        assert!(matches!(parse(&bytes), Err(Error::Unsupported(_))));
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
