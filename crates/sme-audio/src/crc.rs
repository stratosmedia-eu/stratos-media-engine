// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2006 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: shared scalar CRC-8/ATM and CRC-16/ANSI.
// Derived from: jellyfin-ffmpeg/libavutil/crc.c @ 7250de8375a4

//! MSB-first checksums with the zero seed used in FLAC and AC-3.

fn crc(data: &[u8], polynomial: u16) -> u16 {
    let mut crc = 0u16;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 {
                (crc << 1) ^ polynomial
            } else {
                crc << 1
            };
        }
    }
    crc
}

pub(crate) fn crc8_atm(data: &[u8]) -> u8 {
    (crc(data, 0x0700) >> 8) as u8
}

pub(crate) fn crc16_ansi(data: &[u8]) -> u16 {
    crc(data, 0x8005)
}
