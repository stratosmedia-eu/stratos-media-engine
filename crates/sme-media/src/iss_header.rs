// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Jaikrishnan Menon <realityman@gmx.net>
// Copyright (c) Stratos Contributors. Modified: ported the Funcom ISS header reader to Rust, 2026-11-06.
// Derived from: ffmpeg/libavformat/iss.c @ 1041abdc962f

//! The Funcom ISS header: what `iss_probe` and `iss_read_header` (`libavformat/iss.c`) make of an ISS file, which
//! holds IMA ADPCM packets. **Not wired** into `sme probe` yet.
//!
//! The probe needs the text `IMA_ADPCM_Sound` at 0 (scores 100). The header is ten tokens, read one at a time: each
//! token runs to a space (which is consumed) or a NUL (which is consumed, and the byte after it is skipped too). The
//! tokens, in order: the signature, the packet size (a decimal number, positive), an id, an output size, the stereo flag
//! (a decimal number), an unknown, the rate divisor (a decimal number), an unknown, a version and a size. The audio starts
//! after the tenth token. The stream is `adpcm_ima_iss` with 4 bits per sample, two channels when the stereo flag is not
//! zero (one otherwise), a rate of `44100 / divisor` (44100 for a divisor of zero or less), the bit rate
//! `channels * rate * 4` and a block align of one packet. Packets are the packet size each; a partial one at the end is
//! not read.
//!
//! **Differences** from the reader:
//! - A decimal token is read the way `sscanf("%d")` reads it (leading white space, an optional sign, digits). A token
//!   with no digits, or a number outside the 32-bit range, is refused. The reader reads an out-of-range number as C does,
//!   which is not defined; the port refuses it.
//! - A packet size of zero or less is refused, as the reader refuses it.
//! - A token keeps its first 19 bytes, as the reader's 20-byte buffer does.

use crate::malformed::Malformed;

/// Probe score: `AVPROBE_SCORE_MAX`.
pub const PROBE_SCORE: u8 = 100;
/// The signature the probe checks: `IMA_ADPCM_Sound` (15 bytes).
pub const SIGNATURE: &[u8; 15] = b"IMA_ADPCM_Sound";
/// The longest token the reader keeps (`MAX_TOKEN_SIZE` 20, less the NUL).
pub const TOKEN_KEEP: usize = 19;
/// The sample rate the reader starts from before the divisor.
pub const BASE_RATE: u32 = 44_100;
/// Bits per sample the reader declares.
pub const BITS_PER_SAMPLE: u32 = 4;

/// The header and packet count as the reader makes them.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IssHeader {
    /// Channels: 2 for a non-zero stereo flag, otherwise 1.
    pub channels: u32,
    /// Sample rate in Hz: `44100 / divisor`, or 44100.
    pub sample_rate: u32,
    /// Bit rate: `channels * sample_rate * 4`.
    pub bit_rate: u64,
    /// Bytes per packet: the packet size.
    pub block_align: u32,
    /// Whole packets after the header.
    pub packets: u64,
    /// Where the packets start: after the tenth token.
    pub data_offset: u64,
}

/// Reads one token the way the reader's `get_token` does: bytes up to a space or a NUL, with a NUL also skipping the
/// byte after it. The stored text keeps at most [`TOKEN_KEEP`] bytes. Past the end, bytes read as NUL.
fn get_token(data: &[u8], cursor: &mut usize) -> Vec<u8> {
    let mut token = Vec::new();
    loop {
        let byte = data.get(*cursor).copied().unwrap_or(0);
        *cursor += 1;
        if byte == 0 {
            // The reader then reads one more byte (`if (!c) avio_r8(s)`).
            *cursor += 1;
            break;
        }
        if byte == b' ' {
            break;
        }
        if token.len() < TOKEN_KEEP {
            token.push(byte);
        }
    }
    token
}

/// `sscanf(token, "%d", &v)`: leading white space, an optional sign, then at least one digit. A value outside the 32-bit
/// range is refused (the reader's `int` in C would be undefined there).
fn scan_int(token: &[u8]) -> Option<i32> {
    let mut i = 0;
    while token.get(i).is_some_and(|b| b.is_ascii_whitespace()) {
        i += 1;
    }
    let mut negative = false;
    if let Some(sign) = token.get(i) {
        if *sign == b'+' || *sign == b'-' {
            negative = *sign == b'-';
            i += 1;
        }
    }
    let digits_start = i;
    let mut value: i64 = 0;
    while let Some(d) = token.get(i).filter(|b| b.is_ascii_digit()) {
        value = value * 10 + i64::from(d - b'0');
        if value > i64::from(i32::MAX) + 1 {
            return None;
        }
        i += 1;
    }
    if i == digits_start {
        return None;
    }
    let value = if negative { -value } else { value };
    i32::try_from(value).ok()
}

/// The probe score: [`PROBE_SCORE`] when the input starts with [`SIGNATURE`]; else 0.
pub fn probe_score(data: &[u8]) -> u8 {
    if data.get(..SIGNATURE.len()) == Some(&SIGNATURE[..]) {
        PROBE_SCORE
    } else {
        0
    }
}

/// Parses the ISS header and counts the whole packets after it.
///
/// # Errors
///
/// [`Malformed`] when the packet size or the stereo flag or the rate divisor is not a decimal number, or the packet size
/// is zero or below.
pub fn parse(data: &[u8]) -> Result<IssHeader, Malformed> {
    let mut cursor = 0usize;
    let _signature = get_token(data, &mut cursor);
    let packet_token = get_token(data, &mut cursor);
    let packet_size = scan_int(&packet_token).ok_or(Malformed::new(0, "ISS packet size is not a number"))?;
    let _id = get_token(data, &mut cursor);
    let _out_size = get_token(data, &mut cursor);
    let stereo_token = get_token(data, &mut cursor);
    let stereo = scan_int(&stereo_token).ok_or(Malformed::new(0, "ISS stereo flag is not a number"))?;
    let _unknown1 = get_token(data, &mut cursor);
    let divisor_token = get_token(data, &mut cursor);
    let divisor = scan_int(&divisor_token).ok_or(Malformed::new(0, "ISS rate divisor is not a number"))?;
    let _unknown2 = get_token(data, &mut cursor);
    let _version = get_token(data, &mut cursor);
    let _size = get_token(data, &mut cursor);
    if packet_size <= 0 {
        return Err(Malformed::new(0, "ISS packet size is zero or negative"));
    }
    let channels = if stereo != 0 { 2 } else { 1 };
    let sample_rate = if divisor > 0 {
        BASE_RATE / divisor as u32
    } else {
        BASE_RATE
    };
    let packet_bytes = packet_size as u64;
    let rest = (data.len() as u64).saturating_sub(cursor as u64);
    Ok(IssHeader {
        channels,
        sample_rate,
        bit_rate: u64::from(channels) * u64::from(sample_rate) * u64::from(BITS_PER_SAMPLE),
        block_align: packet_size as u32,
        packets: rest / packet_bytes,
        data_offset: cursor as u64,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// An ISS header with the given tokens, the NUL and the byte after it, then `packets` packets of `size` bytes.
    fn file(tokens: &[String], size: usize, packets: usize) -> Vec<u8> {
        let mut out = tokens.join(" ").into_bytes();
        out.extend_from_slice(b"\x00\n");
        out.extend(std::iter::repeat_n(0x6Eu8, size * packets));
        out
    }

    fn stream(packet: &str, stereo: &str, divisor: &str) -> Vec<String> {
        [
            "IMA_ADPCM_Sound",
            packet,
            "1",
            "1000",
            stereo,
            "0",
            divisor,
            "0",
            "1",
            "4000",
        ]
        .map(String::from)
        .to_vec()
    }

    #[test]
    fn stereo_with_divisor_two_gives_22050_and_five_packets() {
        let header = parse(&file(&stream("64", "1", "2"), 64, 5)).expect("header");
        assert_eq!(
            (header.channels, header.sample_rate, header.block_align),
            (2, 22_050, 64)
        );
        assert_eq!(header.bit_rate, 2 * 22_050 * 4);
        assert_eq!(header.packets, 5);
        assert_eq!(header.data_offset, file(&stream("64", "1", "2"), 64, 0).len() as u64);
    }

    #[test]
    fn divisor_zero_gives_the_base_rate_and_a_partial_packet_is_not_counted() {
        let header = parse(&file(&stream("32", "0", "0"), 32, 2)).expect("header");
        assert_eq!((header.channels, header.sample_rate), (1, 44_100));
        let partial = parse(&[file(&stream("32", "0", "4"), 32, 2), vec![0u8; 20]].concat()).expect("header");
        assert_eq!((partial.sample_rate, partial.packets), (11_025, 2));
    }

    #[test]
    fn a_number_that_is_not_one_is_refused() {
        assert!(
            parse(&file(&stream("abc", "1", "2"), 64, 0)).is_err(),
            "packet size text"
        );
        assert!(
            parse(&file(&stream("64", "", "2"), 64, 0)).is_err(),
            "stereo flag empty"
        );
        assert!(parse(&file(&stream("64", "1", "x"), 64, 0)).is_err(), "divisor text");
    }

    #[test]
    fn a_zero_or_negative_packet_size_is_refused() {
        assert!(parse(&file(&stream("0", "1", "2"), 0, 0)).is_err());
        assert!(parse(&file(&stream("-4", "1", "2"), 0, 0)).is_err());
    }

    #[test]
    fn scan_int_follows_sscanf_for_decimal_tokens() {
        assert_eq!(scan_int(b"  -12"), Some(-12));
        assert_eq!(scan_int(b"+7x"), Some(7));
        assert_eq!(scan_int(b""), None);
        assert_eq!(scan_int(b"99999999999"), None);
    }

    #[test]
    fn probe_needs_the_signature() {
        assert_eq!(probe_score(&file(&stream("64", "1", "2"), 64, 1)), PROBE_SCORE);
        assert_eq!(probe_score(b"IMA_ADPCM_Soun"), 0, "fourteen bytes");
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse(&bytes);
            let _ = probe_score(&bytes);
        }
    }
}
