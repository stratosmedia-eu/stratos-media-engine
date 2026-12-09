// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2007-2008 Ian Caulfield
// Copyright (c) Stratos Contributors. Modified: ported MLP entropy and header helpers, 2026-12-08.
// Derived from: ffmpeg/libavcodec/mlp.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mlp_parse.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/mlpdec.c @ 1041abdc962f

use super::{BitReader, DecodeError, Format, INVALID, Result};
use crate::crc::msb_crc16;

const HUFF0: [(u16, u32); 18] = [
    (1, 9),
    (1, 8),
    (1, 7),
    (1, 6),
    (1, 5),
    (1, 4),
    (1, 3),
    (4, 3),
    (5, 3),
    (6, 3),
    (7, 3),
    (3, 3),
    (5, 4),
    (9, 5),
    (17, 6),
    (33, 7),
    (65, 8),
    (129, 9),
];
const HUFF1: [(u16, u32); 16] = [
    (1, 9),
    (1, 8),
    (1, 7),
    (1, 6),
    (1, 5),
    (1, 4),
    (1, 3),
    (2, 2),
    (3, 2),
    (3, 3),
    (5, 4),
    (9, 5),
    (17, 6),
    (33, 7),
    (65, 8),
    (129, 9),
];
const HUFF2: [(u16, u32); 15] = [
    (1, 9),
    (1, 8),
    (1, 7),
    (1, 6),
    (1, 5),
    (1, 4),
    (1, 3),
    (1, 1),
    (3, 3),
    (5, 4),
    (9, 5),
    (17, 6),
    (33, 7),
    (65, 8),
    (129, 9),
];

pub(super) fn huffman(bits: &mut BitReader<'_>, codebook: u8) -> Result<i32> {
    let table: &[_] = match codebook {
        0 => return Ok(0),
        1 => &HUFF0,
        2 => &HUFF1,
        3 => &HUFF2,
        _ => return Err(INVALID),
    };
    let width = bits.bits_left().min(9) as u32;
    let look = bits.clone().get(width)?;
    let (symbol, &(_, length)) = table
        .iter()
        .enumerate()
        .find(|&(_, &(code, length))| length <= width && look >> (width - length) == u32::from(code))
        .ok_or(INVALID)?;
    bits.skip(length as usize)?;
    Ok(symbol as i32)
}

pub(super) fn parity(data: &[u8]) -> u8 {
    data.iter().fold(0, |xor, &value| xor ^ value)
}

pub(super) fn crc8(data: &[u8], polynomial: u8, seed: u8) -> u8 {
    (msb_crc16(data, u16::from(polynomial) << 8, u16::from(seed) << 8) >> 8) as u8
}

/// The MLP major-sync CRC before its trailing little-endian XOR word.
pub fn major_crc16(bytes: &[u8]) -> u16 {
    msb_crc16(bytes, 0x002d, 0).swap_bytes()
}

/// Maps a TrueHD channel assignment to its index in standard native channel order.
pub fn truehd_native_index(mask: u64, index: u8) -> Option<usize> {
    const ORDER: [u8; 20] = [0, 1, 2, 3, 9, 10, 12, 14, 6, 7, 4, 5, 8, 11, 33, 34, 31, 32, 13, 35];
    let channel = ORDER
        .into_iter()
        .filter(|&ch| mask & (1_u64 << ch) != 0)
        .nth(usize::from(index))?;
    Some((mask & ((1_u64 << channel) - 1)).count_ones() as usize)
}

pub(super) fn legacy_header(data: &[u8]) -> Result<Format> {
    const LAYOUTS: [u64; 21] = [
        4, 3, 0x103, 0x33, 0xb, 0x10b, 0x3b, 7, 0x107, 0x37, 0xf, 0x10f, 0x3f, 0x107, 0x37, 0xf, 0x10f, 0x3f, 0x3b,
        0x37, 0x3f,
    ];
    let trailer: [u8; 4] = data.get(24..28).ok_or(INVALID)?.try_into().map_err(|_| INVALID)?;
    let [a, b, c, d] = trailer;
    if major_crc16(data.get(..24).ok_or(INVALID)?) ^ u16::from_le_bytes([a, b]) != u16::from_le_bytes([c, d]) {
        return Err(DecodeError("MLP major-sync checksum mismatch"));
    }
    let mut bits = BitReader::new(data);
    bits.skip(32)?;
    let depth = |code| match code {
        0 => 16,
        1 => 20,
        2 => 24,
        _ => 0,
    };
    let primary = depth(bits.get(4)?);
    let secondary = depth(bits.get(4)?);
    let rate_code = bits.get(4)?;
    let secondary_rate = bits.get(4)?;
    if primary == 0 || secondary > primary || (secondary_rate != 15 && secondary_rate != rate_code) {
        return Err(INVALID);
    }
    let rate = if rate_code & 8 == 0 { 48000 } else { 44100 } << (rate_code & 7);
    bits.skip(11)?;
    let arrangement = bits.get(5)? as u8;
    let layout = *LAYOUTS.get(usize::from(arrangement)).ok_or(INVALID)?;
    bits.skip(64)?;
    let substreams = bits.get(4)? as usize;
    let layouts = match substreams {
        1 => [layout, 0, 0],
        2 => [3, layout, 0],
        _ => return Err(INVALID),
    };
    Ok(Format {
        rate,
        size: 28,
        layouts,
        substreams,
        info: 0,
        bits: primary,
        legacy: Some(arrangement),
    })
}

pub(super) const NOISE: [i8; 256] = [
    30, 51, 22, 54, 3, 7, -4, 38, 14, 55, 46, 81, 22, 58, -3, 2, 52, 31, -7, 51, 15, 44, 74, 30, 85, -17, 10, 33, 18,
    80, 28, 62, 10, 32, 23, 69, 72, 26, 35, 17, 73, 60, 8, 56, 2, 6, -2, -5, 51, 4, 11, 50, 66, 76, 21, 44, 33, 47, 1,
    26, 64, 48, 57, 40, 38, 16, -10, -28, 92, 22, -18, 29, -10, 5, -13, 49, 19, 24, 70, 34, 61, 48, 30, 14, -6, 25, 58,
    33, 42, 60, 67, 17, 54, 17, 22, 30, 67, 44, -9, 50, -11, 43, 40, 32, 59, 82, 13, 49, -14, 55, 60, 36, 48, 49, 31,
    47, 15, 12, 4, 65, 1, 23, 29, 39, 45, -2, 84, 69, 0, 72, 37, 57, 27, 41, -15, -16, 35, 31, 14, 61, 24, 0, 27, 24,
    16, 41, 55, 34, 53, 9, 56, 12, 25, 29, 53, 5, 20, -20, -8, 20, 13, 28, -3, 78, 38, 16, 11, 62, 46, 29, 21, 24, 46,
    65, 43, -23, 89, 18, 74, 21, 38, -12, 19, 12, -19, 8, 15, 33, 4, 57, 9, -8, 36, 35, 26, 28, 7, 83, 63, 79, 75, 11,
    3, 87, 37, 47, 34, 40, 39, 19, 20, 42, 27, 34, 39, 77, 13, 42, 59, 64, 45, -1, 32, 37, 45, -5, 53, -6, 7, 36, 50,
    23, 6, 32, 9, -21, 18, 71, 27, 52, -25, 31, 35, 42, -1, 68, 63, 52, 26, 43, 66, 37, 41, 25, 40, 70,
];
