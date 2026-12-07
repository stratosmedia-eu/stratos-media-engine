// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2003 Fabrice Bellard
// Copyright (c) 2003 Michael Niedermayer
// Copyright (c) 2006 Kartikey Mahendra BHATT (bhattkm at gmail dot com)
// Copyright (c) 2007-2008 Bartlomiej Wolowiec <bartek.wolowiec@gmail.com>
// Copyright (c) 2007 Justin Ruggles <justin.ruggles@gmail.com>
// Copyright (c) Stratos Contributors. Modified: ported the AC-3 and E-AC-3 frame CRC check to Rust (H261), 2026-11-01.
// Derived from: ffmpeg/libavcodec/aac_ac3_parser.c @ 1041abdc962f
// Derived from: ffmpeg/libavcodec/ac3dec.c @ 1041abdc962f

//! The frame CRC of an AC-3 or E-AC-3 sync frame (H261), as the reference checks it: the CRC-16 with polynomial `0x8005`,
//! starting at zero, over the frame from its second byte (after the sync word) to its end, must be zero. Both CRC words
//! sit inside that range, so one residue check covers `crc1` (the first 5/8 of the frame) and `crc2` (the whole frame).
//! **Not wired** into the probe yet; the A7 analysis is the first user.

use crate::ac3_header;

/// `AV_CRC_16_ANSI`: the polynomial of the frame CRC (`libavutil/crc.c`), MSB first.
const POLY: u16 = 0x8005;
/// The sync word's length: the CRC starts after it.
const SYNC_BYTES: usize = 2;

/// The CRC-16 of `data` with start value zero (`av_crc` with `AV_CRC_16_ANSI`). Zero for a frame that is intact.
fn crc16(data: &[u8]) -> u16 {
    let mut crc: u16 = 0;
    for &byte in data {
        crc ^= u16::from(byte) << 8;
        for _ in 0..8 {
            crc = if crc & 0x8000 != 0 { (crc << 1) ^ POLY } else { crc << 1 };
        }
    }
    crc
}

/// Whether the AC-3 or E-AC-3 sync frame at the start of `frame` passes its CRC.
///
/// `frame` starts at the sync word; its length from the header is the frame size. A frame that the header parser refuses,
/// or that is shorter than its own frame size, is not verified: the result is `false`.
#[must_use]
pub fn frame_crc_ok(frame: &[u8]) -> bool {
    let Ok(header) = ac3_header::parse(frame) else {
        return false;
    };
    let Ok(size) = usize::try_from(header.frame_size) else {
        return false;
    };
    frame.get(SYNC_BYTES..size).is_some_and(|covered| crc16(covered) == 0)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// AC-3 and E-AC-3 files from the reference (`ffmpeg -c:a ac3` and `-c:a eac3`), several rates and layouts, with the
    /// frame count `ffprobe -count_packets` gives for each. The reference decodes each one with
    /// `-err_detect crccheck+explode` without an error.
    const FILES: &[(&[u8], usize)] = &[
        (include_bytes!("../tests/fixtures/ac3/ac3_st_192k.ac3"), 7),
        (include_bytes!("../tests/fixtures/ac3/ac3_51.ac3"), 7),
        (include_bytes!("../tests/fixtures/ac3/ac3_mono.ac3"), 7),
        (include_bytes!("../tests/fixtures/ac3/ac3_noise_st_32k.ac3"), 2),
        (include_bytes!("../tests/fixtures/ac3/eac3_st_192k.eac3"), 7),
        (include_bytes!("../tests/fixtures/ac3/eac3_51.eac3"), 7),
        (include_bytes!("../tests/fixtures/ac3/eac3_mono.eac3"), 7),
        (include_bytes!("../tests/fixtures/ac3/eac3_noise_st_44k.eac3"), 3),
    ];

    /// The frame sizes of the sync frames in `data`, walking from the first sync word while the headers parse.
    fn frame_sizes(data: &[u8]) -> Vec<usize> {
        let mut sizes = Vec::new();
        let mut at = 0;
        while let Some(frame) = data.get(at..) {
            let Ok(header) = ac3_header::parse(frame) else {
                break;
            };
            let Ok(size) = usize::try_from(header.frame_size) else {
                break;
            };
            if size == 0 || at + size > data.len() {
                break;
            }
            sizes.push(size);
            at += size;
        }
        sizes
    }

    #[test]
    fn every_frame_of_the_reference_files_passes() {
        for &(data, frames) in FILES {
            let sizes = frame_sizes(data);
            assert_eq!(sizes.len(), frames, "frames the header walk finds");
            let mut at = 0;
            for size in sizes {
                assert!(frame_crc_ok(&data[at..at + size]), "frame at {at} fails its CRC");
                at += size;
            }
        }
    }

    #[test]
    fn a_flipped_bit_in_either_crc_word_or_the_body_fails() {
        let size = frame_sizes(FILES[0].0)[0];
        let frame = &FILES[0].0[..size];
        // crc1 is the first word after the sync word, crc2 the last two bytes; the middle is the body.
        for byte in [2, 3, size / 2, size - 2, size - 1] {
            for bit in 0..8 {
                let mut bad = frame.to_vec();
                bad[byte] ^= 1 << bit;
                assert!(!frame_crc_ok(&bad), "byte {byte} bit {bit} still passes");
            }
        }
    }

    #[test]
    fn a_flipped_sync_word_fails_the_header() {
        let size = frame_sizes(FILES[0].0)[0];
        let mut bad = FILES[0].0[..size].to_vec();
        bad[0] ^= 0x01;
        assert!(!frame_crc_ok(&bad));
    }

    #[test]
    fn a_truncated_frame_is_not_verified() {
        let size = frame_sizes(FILES[4].0)[0];
        for cut in [0, 1, 2, 5, 6, size / 2, size - 1] {
            assert!(!frame_crc_ok(&FILES[4].0[..cut]), "cut at {cut}");
        }
    }

    #[test]
    fn crc16_of_a_frame_with_its_own_residue_is_zero() {
        // The residue property: appending the big-endian CRC of the data makes the CRC of the whole zero.
        let data = b"AC-3 test payload";
        let crc = crc16(data);
        let mut whole = data.to_vec();
        whole.extend_from_slice(&crc.to_be_bytes());
        assert_eq!(crc16(&whole), 0);
    }

    proptest::proptest! {
        #[test]
        fn arbitrary_input_never_panics(data in proptest::collection::vec(proptest::num::u8::ANY, 0..4096)) {
            let _ = frame_crc_ok(&data);
        }
    }
}
