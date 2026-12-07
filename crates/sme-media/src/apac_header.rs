// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2022 Paul B Mahol
// Copyright (c) Stratos Contributors. Modified: ported the APAC header reader to Rust, 2026-11-05.
// Derived from: ffmpeg/libavformat/apac.c @ 1041abdc962f

//! The APAC header: what `apac_probe` and `apac_read_header` (`libavformat/apac.c`) make of a raw APAC file.
//! **Not wired** into `sme probe` yet.
//!
//! The file starts with `APAC`, four bytes, `PROF` and `NAD `, then a little-endian chunk size and that many bytes of
//! chunk body, then a `PFMT` chunk. The `PFMT` body gives the channel count (1 or 2), the sample rate (1 to `i32::MAX`)
//! and bits per coded sample. The `PAD ` chunk after it is required; the audio data follows it.
//!
//! **Differences** from the reader: every read past the end of the input gives zero, as `avio_r8` does at end of file, so
//! a truncated file is refused by the same check that refuses the reader's zeros. The reader ignores the return value of
//! its `avio_skip` calls; that is modelled by the zero reads, not by an error.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The chunk tag after the magic: `PROF` at bytes 8 to 12.
pub const PROF_TAG: u32 = u32::from_be_bytes(*b"PROF");
/// The chunk tag at bytes 12 to 16: `NAD ` (with the trailing space).
pub const NAD_TAG: u32 = u32::from_be_bytes(*b"NAD ");
/// The magic at bytes 0 to 4: `APAC`.
pub const MAGIC: u32 = u32::from_be_bytes(*b"APAC");
/// The format chunk tag `PFMT`.
pub const PFMT_TAG: u32 = u32::from_be_bytes(*b"PFMT");
/// The padding chunk tag `PAD ` that must follow the format chunk.
pub const PAD_TAG: u32 = u32::from_be_bytes(*b"PAD ");
/// Bytes skipped after the magic and before the first chunk size (`avio_skip(pb, 16)` in the reader).
pub const PREFIX_BYTES: u64 = 16;
/// The channel count the reader accepts: one or two.
pub const MAX_CHANNELS: u16 = 2;

/// The stream the reader declares from the format chunk.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ApacHeader {
    /// Channels, 1 or 2 (`nb_channels`).
    pub channels: u16,
    /// Sample rate in Hz, 1 to `i32::MAX` (the reader stores it in a C `int`).
    pub sample_rate: u32,
    /// Bits per coded sample, read as stored (no check).
    pub bits_per_coded_sample: u16,
    /// Where the audio data starts: after the `PAD ` chunk header.
    pub data_offset: u64,
}

/// Reads `N` bytes at `at`; bytes past the end of `data` are zero, as `avio_r8` returns at end of file.
fn read_bytes<const N: usize>(data: &[u8], at: u64) -> [u8; N] {
    let mut out = [0u8; N];
    if let Some(src) = usize::try_from(at).ok().and_then(|start| data.get(start..)) {
        for (dst, byte) in out.iter_mut().zip(src) {
            *dst = *byte;
        }
    }
    out
}

fn be32(data: &[u8], at: u64) -> u32 {
    u32::from_be_bytes(read_bytes::<4>(data, at))
}

fn le32(data: &[u8], at: u64) -> u32 {
    u32::from_le_bytes(read_bytes::<4>(data, at))
}

fn le16(data: &[u8], at: u64) -> u16 {
    u16::from_le_bytes(read_bytes::<2>(data, at))
}

/// The probe score: [`PROBE_SCORE`] when the file starts with `APAC`, `PROF` at 8 and `NAD ` at 12; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if be32(data, 0) == MAGIC && be32(data, 8) == PROF_TAG && be32(data, 12) == NAD_TAG {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the APAC header.
///
/// # Errors
///
/// [`Malformed`] when the chunk after the prefix is not followed by `PFMT`, the channel count is zero or above two, the
/// sample rate is zero or above `i32::MAX` (a negative C `int`), an offset overflows, or the `PAD ` tag is missing after the
/// format chunk.
pub fn parse(data: &[u8]) -> Result<ApacHeader, Malformed> {
    // The first chunk size sits at 16 and its body is skipped: `avio_skip(pb, chunk_size)` from offset 20.
    let first_chunk_size = le32(data, PREFIX_BYTES);
    let pfmt_at = (PREFIX_BYTES + 4)
        .checked_add(u64::from(first_chunk_size))
        .ok_or_else(|| Malformed::new(PREFIX_BYTES, "APAC chunk size overflows"))?;
    if be32(data, pfmt_at) != PFMT_TAG {
        return Err(Malformed::new(pfmt_at, "APAC PFMT chunk missing"));
    }
    // `pos` is the position after the PFMT size field, the start of the format body.
    let format_size = le32(data, pfmt_at + 4);
    let body = pfmt_at + 8;
    let channels = le16(data, body + 2);
    if channels == 0 || channels > MAX_CHANNELS {
        return Err(Malformed::new(body + 2, "APAC channel count out of range"));
    }
    let sample_rate = le32(data, body + 4);
    // The reader stores the rate in a C `int`: a value above `i32::MAX` is negative and refused by `<= 0`.
    if sample_rate == 0 || i32::try_from(sample_rate).is_err() {
        return Err(Malformed::new(body + 4, "APAC sample rate out of range"));
    }
    // Two bytes are skipped after the rate, so the bit count is read from body + 10.
    let bits_per_coded_sample = le16(data, body + 10);
    // The body is skipped to its end, padded to an even size: `chunk_size + pos - tell + (chunk_size & 1)`.
    let pad_at = body
        .checked_add(u64::from(format_size))
        .and_then(|end| end.checked_add(u64::from(format_size & 1)))
        .ok_or_else(|| Malformed::new(body, "APAC format chunk size overflows"))?;
    if be32(data, pad_at) != PAD_TAG {
        return Err(Malformed::new(pad_at, "APAC PAD chunk missing"));
    }
    let data_offset = pad_at
        .checked_add(8)
        .ok_or_else(|| Malformed::new(pad_at, "APAC PAD chunk size overflows"))?;
    Ok(ApacHeader {
        channels,
        sample_rate,
        bits_per_coded_sample,
        data_offset,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A file with a first chunk of `first_chunk` bytes, a format chunk of `format_body` bytes and a PAD chunk, then `audio`.
    fn file(first_chunk: u32, format_body: &[u8], audio: &[u8]) -> Vec<u8> {
        let mut out = b"APAC".to_vec();
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(b"PROF");
        out.extend_from_slice(b"NAD ");
        out.extend_from_slice(&first_chunk.to_le_bytes());
        out.extend(std::iter::repeat_n(0xaa, usize::try_from(first_chunk).unwrap_or(0)));
        out.extend_from_slice(b"PFMT");
        out.extend_from_slice(&u32::try_from(format_body.len()).unwrap_or(0).to_le_bytes());
        out.extend_from_slice(format_body);
        if format_body.len() % 2 == 1 {
            out.push(0);
        }
        out.extend_from_slice(b"PAD ");
        out.extend_from_slice(&[0, 0, 0, 0]);
        out.extend_from_slice(audio);
        out
    }

    /// A 16-byte format body: format tag, channels, rate, then bytes 8 to 16 (the bits sit at body 10).
    fn format(channels: u16, rate: u32, bits: u16) -> Vec<u8> {
        let mut body = vec![1, 0];
        body.extend_from_slice(&channels.to_le_bytes());
        body.extend_from_slice(&rate.to_le_bytes());
        body.extend_from_slice(&[0, 0]);
        body.extend_from_slice(&bits.to_le_bytes());
        body.extend_from_slice(&[0, 0, 0, 0]);
        body
    }

    #[test]
    fn probe_needs_the_three_tags() {
        let bytes = file(2, &format(2, 44_100, 16), &[]);
        assert_eq!(probe_score(&bytes), PROBE_SCORE);
        let mut no_prof = bytes.clone();
        no_prof[8] = b'X';
        assert_eq!(probe_score(&no_prof), 0);
        assert_eq!(probe_score(&bytes[..10]), 0);
    }

    #[test]
    fn stereo_header_reads_channels_rate_bits_and_data_offset() {
        let bytes = file(2, &format(2, 44_100, 16), &[9; 4]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.channels, 2);
        assert_eq!(header.sample_rate, 44_100);
        assert_eq!(header.bits_per_coded_sample, 16);
        // 16 prefix + 4 size + 2 first chunk + 8 PFMT header + 16 body + 8 PAD header.
        assert_eq!(header.data_offset, 16 + 4 + 2 + 8 + 16 + 8);
    }

    #[test]
    fn odd_format_size_is_padded_before_pad() {
        let bytes = file(0, &format(1, 8_000, 8)[..15], &[]);
        let header = parse(&bytes).expect("header");
        assert_eq!(header.channels, 1);
        // PFMT at 20, the body at 28, 15 bytes padded to 16, PAD at 44, audio at 52.
        assert_eq!(header.data_offset, 52);
    }

    #[test]
    fn refusals_follow_the_reader() {
        assert!(parse(&file(2, &format(0, 44_100, 16), &[])).is_err(), "no channels");
        assert!(parse(&file(2, &format(3, 44_100, 16), &[])).is_err(), "three channels");
        assert!(parse(&file(2, &format(2, 0, 16), &[])).is_err(), "rate zero");
        assert!(
            parse(&file(2, &format(2, 0x8000_0000, 16), &[])).is_err(),
            "rate above i32::MAX"
        );
        assert!(
            parse(&file(2, &format(2, 0x7fff_ffff, 16), &[])).is_ok(),
            "rate i32::MAX"
        );
        let mut no_pfmt = file(2, &format(2, 44_100, 16), &[]);
        no_pfmt[20 + 2] = b'X';
        assert!(parse(&no_pfmt).is_err(), "PFMT missing");
        let mut no_pad = file(2, &format(2, 44_100, 16), &[]);
        let pad = no_pad.len() - 8;
        no_pad[pad] = b'X';
        assert!(parse(&no_pad).is_err(), "PAD missing");
        assert!(parse(&file(2, &format(2, 44_100, 16), &[])[..30]).is_err(), "cut file");
    }

    #[test]
    fn a_large_first_chunk_past_the_end_is_refused() {
        // A first chunk of 4 GiB - 16 bytes with nothing after it: the PFMT tag is past the end.
        let mut bytes = b"APAC".to_vec();
        bytes.extend_from_slice(&[0, 0, 0, 0]);
        bytes.extend_from_slice(b"PROF");
        bytes.extend_from_slice(b"NAD ");
        bytes.extend_from_slice(&0xffff_fff0u32.to_le_bytes());
        assert!(parse(&bytes).is_err());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
