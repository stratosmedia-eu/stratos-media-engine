// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported MP3 Xing/LAME and VBRI header fields, 2026-10-26.
// Derived from: ffmpeg/libavformat/mp3dec.c @ 1041abdc962f

//! Reads Xing/Info, encoder extension fields, and VBRI metadata from MP3 frames.

use crate::malformed::Malformed;

const XING_FRAMES: u32 = 1;
const XING_SIZE: u32 = 2;
const XING_TOC: u32 = 4;
const XING_QUALITY: u32 = 8;
const TOC_BYTES: usize = 100;
const VBRI_OFFSET: usize = 36;
const VBRI_VERSION: u16 = 1;

/// Parsed Xing or Info metadata from one MPEG audio frame's side information area.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct XingTag {
    /// True for `Info` (CBR) and false for `Xing`.
    pub is_info: bool,
    /// Number of MPEG audio frames when the frame-count flag is set.
    pub frames: Option<u32>,
    /// Encoded file size when the size flag is set.
    pub bytes: Option<u32>,
    /// The 100-byte seek table when the TOC flag is set.
    pub toc: Option<[u8; TOC_BYTES]>,
    /// Encoder identifier as stored in the nine-byte extension field.
    pub encoder: String,
    /// LAME-family encoder delay in samples when recognized.
    pub encoder_delay: Option<u16>,
    /// LAME-family end padding in samples when recognized.
    pub end_padding: Option<u16>,
    /// ReplayGain peak scaled as FFmpeg exports it (100000 represents 1.0).
    pub replay_gain_peak: u32,
    /// Radio ReplayGain in 1/1000 dB units, if the value has a recognized type.
    pub radio_gain: Option<i32>,
    /// Audiophile ReplayGain in 1/1000 dB units, if the value has a recognized type.
    pub audiophile_gain: Option<i32>,
}

/// Parse a Xing/Info block starting at its four-byte signature.
pub fn parse_xing(data: &[u8]) -> Result<XingTag, Malformed> {
    let signature = data
        .get(..4)
        .ok_or(Malformed::new(data.len() as u64, "truncated Xing signature"))?;
    let is_info = match signature {
        b"Xing" => false,
        b"Info" => true,
        _ => return Err(Malformed::new(0, "invalid Xing/Info signature")),
    };
    let mut cursor = 4;
    let flags = read_u32(data, &mut cursor)?;
    let frames = if flags & XING_FRAMES != 0 {
        Some(read_u32(data, &mut cursor)?)
    } else {
        None
    };
    let bytes = if flags & XING_SIZE != 0 {
        Some(read_u32(data, &mut cursor)?)
    } else {
        None
    };
    let toc = if flags & XING_TOC != 0 {
        let raw = take(data, &mut cursor, TOC_BYTES)?;
        let mut result = [0; TOC_BYTES];
        result.copy_from_slice(raw);
        Some(result)
    } else {
        None
    };
    if flags & XING_QUALITY != 0 {
        let _ = read_u32(data, &mut cursor)?;
    }

    let version_bytes = take(data, &mut cursor, 9)?;
    let encoder = version_bytes
        .iter()
        .copied()
        .take_while(|byte| *byte != 0)
        .map(char::from)
        .collect::<String>();
    let _revision_and_method = take(data, &mut cursor, 1)?;
    let _lowpass = take(data, &mut cursor, 1)?;
    let peak_raw = read_u32(data, &mut cursor)?;
    let peak = ((u64::from(peak_raw) * 100_000 + (1 << 22)) >> 23).min(u64::from(u32::MAX)) as u32;
    let radio_gain = gain(read_u16(data, &mut cursor)?, 1);
    let audiophile_gain = gain(read_u16(data, &mut cursor)?, 2);
    let _encoding_flags = take(data, &mut cursor, 1)?;
    let _abr_or_min_bitrate = take(data, &mut cursor, 1)?;
    let delay = take(data, &mut cursor, 3)?;
    let delay_bytes: [u8; 3] = delay
        .try_into()
        .map_err(|_| Malformed::new(cursor as u64, "truncated LAME delay and padding"))?;
    let [delay_0, delay_1, delay_2] = delay_bytes;
    let delay_word = u32::from_be_bytes([0, delay_0, delay_1, delay_2]);
    let recognized_encoder = [b"LAME".as_slice(), b"Lavf".as_slice(), b"Lavc".as_slice()]
        .iter()
        .any(|prefix| version_bytes.starts_with(prefix));
    let (encoder_delay, end_padding) = if recognized_encoder {
        (Some((delay_word >> 12) as u16), Some((delay_word & 0x0fff) as u16))
    } else {
        (None, None)
    };

    Ok(XingTag {
        is_info,
        frames,
        bytes,
        toc,
        encoder,
        encoder_delay,
        end_padding,
        replay_gain_peak: peak,
        radio_gain,
        audiophile_gain,
    })
}

/// VBRI metadata found 32 bytes after the four-byte MPEG frame header.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VbriTag {
    /// VBRI's declared MPEG file size.
    pub bytes: u32,
    /// Number of MPEG audio frames.
    pub frames: u32,
}

/// Parse VBRI at the position used by `mp3_parse_vbri_tag`; unsupported versions return `None`.
pub fn parse_vbri(frame: &[u8]) -> Result<Option<VbriTag>, Malformed> {
    if frame.get(VBRI_OFFSET..VBRI_OFFSET + 4) != Some(b"VBRI") {
        return Ok(None);
    }
    let mut cursor = VBRI_OFFSET + 4;
    if read_u16(frame, &mut cursor)? != VBRI_VERSION {
        return Ok(None);
    }
    let _delay_quality = take(frame, &mut cursor, 4)?;
    let bytes = read_u32(frame, &mut cursor)?;
    let frames = read_u32(frame, &mut cursor)?;
    Ok(Some(VbriTag { bytes, frames }))
}

/// CRC-16 with the reflected polynomial `0xA001` and a zero start value (`ff_crcA001_update`).
fn crc_a001(data: &[u8]) -> u16 {
    data.iter().fold(0u16, |crc, &byte| {
        (0..8).fold(crc ^ u16::from(byte), |c, _| {
            if c & 1 != 0 { (c >> 1) ^ 0xA001 } else { c >> 1 }
        })
    })
}

/// Whether the Info-tag CRC of the frame matches, as `mp3_parse_info_tag` checks it: the CRC-16 of every byte from the
/// frame header up to the stored value (`ffio_get_checksum`). `tag_offset` is where the `Xing`/`Info` signature is in
/// `frame`; `None` when the frame is too short to hold the tag.
pub fn info_tag_crc_matches(frame: &[u8], tag_offset: usize) -> Option<bool> {
    let flags = u32::from_be_bytes(frame.get(tag_offset + 4..tag_offset + 8)?.try_into().ok()?);
    let mut crc_at = tag_offset + 8;
    for (flag, size) in [
        (XING_FRAMES, 4),
        (XING_SIZE, 4),
        (XING_TOC, TOC_BYTES),
        (XING_QUALITY, 4),
    ] {
        if flags & flag != 0 {
            crc_at += size;
        }
    }
    // Version string 9, revision 1, lowpass 1, peak 4, two gains 4, flags 1, bit rate 1, delays 3, misc 1, MP3 gain 1,
    // preset 2, music length 4, music CRC 2.
    crc_at += 9 + 1 + 1 + 4 + 4 + 1 + 1 + 3 + 1 + 1 + 2 + 4 + 2;
    let stored = u16::from_be_bytes(frame.get(crc_at..crc_at + 2)?.try_into().ok()?);
    Some(crc_a001(frame.get(..crc_at)?) == stored)
}

fn gain(value: u16, kind: u16) -> Option<i32> {
    if value >> 13 != kind {
        return None;
    }
    // `MIDDLE_BITS(v, 0, 8) * 10000` in `mp3_parse_info_tag` (the raw value for `ff_replaygain_export_raw`).
    let magnitude = i32::from(value & 0x01ff) * 10_000;
    Some(if value & (1 << 9) != 0 { -magnitude } else { magnitude })
}

fn take<'a>(data: &'a [u8], cursor: &mut usize, size: usize) -> Result<&'a [u8], Malformed> {
    let end = cursor
        .checked_add(size)
        .ok_or(Malformed::new(*cursor as u64, "MP3 tag offset overflow"))?;
    let value = data
        .get(*cursor..end)
        .ok_or(Malformed::new(data.len() as u64, "truncated MP3 VBR tag"))?;
    *cursor = end;
    Ok(value)
}

fn read_u16(data: &[u8], cursor: &mut usize) -> Result<u16, Malformed> {
    let bytes = take(data, cursor, 2)?;
    let raw: [u8; 2] = bytes
        .try_into()
        .map_err(|_| Malformed::new(*cursor as u64, "truncated MP3 VBR integer"))?;
    Ok(u16::from_be_bytes(raw))
}

fn read_u32(data: &[u8], cursor: &mut usize) -> Result<u32, Malformed> {
    let bytes = take(data, cursor, 4)?;
    let raw: [u8; 4] = bytes
        .try_into()
        .map_err(|_| Malformed::new(*cursor as u64, "truncated MP3 VBR integer"))?;
    Ok(u32::from_be_bytes(raw))
}

#[cfg(test)]
mod tests {
    use super::{VbriTag, parse_vbri, parse_xing};

    const FIXTURE: &[u8] = include_bytes!("../tests/fixtures/mp3/mp3_vbr_lame_stereo.mp3");

    #[test]
    fn generated_lame_xing_values_match_the_reference_fixture() {
        let offset = FIXTURE
            .windows(4)
            .position(|bytes| bytes == b"Xing")
            .expect("Xing signature");
        let parsed = parse_xing(&FIXTURE[offset..]).expect("well-formed Xing/LAME data");
        assert!(!parsed.is_info);
        assert_eq!(parsed.frames, Some(40));
        assert_eq!(parsed.bytes, Some(5152));
        assert_eq!(parsed.toc.as_ref().map(|toc| toc.len()), Some(100));
        assert_eq!(parsed.encoder, "Lavc62.28");
        assert_eq!(parsed.encoder_delay, Some(576));
        assert_eq!(parsed.end_padding, Some(1404));
        assert_eq!(parsed.replay_gain_peak, 0);
        assert_eq!(parsed.radio_gain, None);
        assert_eq!(parsed.audiophile_gain, None);
        // FFmpeg's first skip is delay + 528 + 1; final discard is end padding - 528 - 1.
        assert_eq!(parsed.encoder_delay.unwrap_or_default() + 528 + 1, 1105);
        assert_eq!(parsed.end_padding.unwrap_or_default() - 528 - 1, 875);
    }

    #[test]
    fn info_tag_replay_gain_fields_use_ffmpeg_bit_rules() {
        let mut bytes = vec![0; 144];
        bytes[..4].copy_from_slice(b"Info");
        bytes[23..25].copy_from_slice(&0x2203_u16.to_be_bytes());
        bytes[25..27].copy_from_slice(&0x4005_u16.to_be_bytes());
        let parsed = parse_xing(&bytes).expect("complete Info block");
        assert!(parsed.is_info);
        // 0x2203: radio gain, negative, 3 → -3 * 10000 as `mp3_parse_info_tag` scales it.
        assert_eq!(parsed.radio_gain, Some(-30_000));
        assert_eq!(parsed.audiophile_gain, Some(50_000));
        assert_eq!(parsed.encoder_delay, None);
    }

    #[test]
    fn parses_vbri_fields_and_ignores_other_versions() {
        let mut frame = vec![0; 56];
        frame[36..40].copy_from_slice(b"VBRI");
        frame[40..42].copy_from_slice(&1_u16.to_be_bytes());
        frame[46..50].copy_from_slice(&9876_u32.to_be_bytes());
        frame[50..54].copy_from_slice(&123_u32.to_be_bytes());
        assert_eq!(
            parse_vbri(&frame).expect("valid VBRI"),
            Some(VbriTag {
                bytes: 9876,
                frames: 123
            })
        );
        frame[41] = 2;
        assert_eq!(parse_vbri(&frame).expect("unsupported VBRI version"), None);
    }

    #[test]
    fn truncated_tags_are_rejected() {
        let offset = FIXTURE
            .windows(4)
            .position(|bytes| bytes == b"Xing")
            .expect("Xing signature");
        let tag = &FIXTURE[offset..];
        for length in 0..144 {
            assert!(parse_xing(&tag[..length]).is_err());
        }
        assert!(parse_vbri(&[0; 36]).is_ok());
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_xing_and_vbri_bytes_never_panic(bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..512)) {
            let _ = parse_xing(&bytes);
            let _ = parse_vbri(&bytes);
        }
    }
}
