// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.
//! The DTS core decoder against the reference. Every `fixtures/dca/<name>.dts` (frames of the reference's `dca`
//! encoder and of synthetic core streams that use every coding tool) is decoded and the MD5 of the
//! interleaved float samples must equal the MD5 of the reference's decode without SIMD (`-cpuflags 0`) in `<name>.md5`.

use proptest::prelude::*;
use sme_media::dca::DcaDecoder;
use sme_media::md5;
use std::path::{Path, PathBuf};

fn dir() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/dca")
}

/// The frames of a raw core stream (the size is in the header).
fn frames(data: &[u8]) -> Vec<&[u8]> {
    let mut out = Vec::new();
    let mut at = 0;
    while let Some(header) = data.get(at..at + 8) {
        let size =
            ((usize::from(header[5] & 3) << 12) | (usize::from(header[6]) << 4) | usize::from(header[7] >> 4)) + 1;
        out.push(&data[at..(at + size).min(data.len())]);
        at += size;
    }
    out
}

fn decode_all(data: &[u8]) -> Vec<u8> {
    let mut decoder = DcaDecoder::new().expect("decoder");
    let mut pcm = Vec::new();
    for frame in frames(data) {
        let frame = decoder.decode(frame).expect("frame decodes");
        for i in 0..frame.samples_per_channel {
            for plane in &frame.planes {
                pcm.extend_from_slice(&plane[i].to_le_bytes());
            }
        }
    }
    pcm
}

#[test]
fn every_fixture_decodes_to_the_reference_samples_bit_for_bit() {
    let mut count = 0;
    for entry in std::fs::read_dir(dir()).expect("fixtures") {
        let path = entry.expect("entry").path();
        if path.extension().is_none_or(|e| e != "dts") {
            continue;
        }
        let pcm = decode_all(&std::fs::read(&path).expect("read"));
        let expected = std::fs::read_to_string(path.with_extension("md5")).expect("md5");
        assert_eq!(md5::hex(&pcm), expected.trim(), "{}", path.display());
        count += 1;
    }
    assert!(count >= 20, "the fixtures are there");
}

fn first_frame(name: &str) -> Vec<u8> {
    let data = std::fs::read(dir().join(name)).expect("read");
    frames(&data)[0].to_vec()
}

#[test]
fn a_frame_gives_the_layout_rate_and_length_of_its_header() {
    let frame = DcaDecoder::new().unwrap().decode(&first_frame("s51_48k.dts")).unwrap();
    assert_eq!(frame.planes.len(), 6);
    assert_eq!(frame.channel_layout, 0x60F);
    assert_eq!((frame.sample_rate, frame.samples_per_channel), (48000, 512));
    assert!(frame.planes.iter().all(|p| p.len() == 512));
}

#[test]
fn damaged_and_unsupported_packets_are_errors_not_panics() {
    let good = first_frame("s51_48k.dts");
    let mut decoder = DcaDecoder::new().unwrap();
    // truncated at every length from nothing to one byte short
    for len in 0..good.len() {
        assert!(
            decoder.decode(&good[..len]).is_err() || len >= good.len() - 1,
            "length {len}"
        );
    }
    // a damaged byte anywhere never panics
    for at in (0..good.len()).step_by(7) {
        let mut bad = good.clone();
        bad[at] ^= 0xff;
        let _ = decoder.decode(&bad);
    }
    // an extension sub-stream after the core frame
    let mut exss = good.clone();
    while exss.len() % 4 != 0 {
        exss.push(0);
    }
    exss.extend_from_slice(&[0x64, 0x58, 0x20, 0x25, 0, 0, 0, 0, 0, 0, 0, 0]);
    assert!(decoder.decode(&exss).is_err());
    // little-endian words
    let le: Vec<u8> = good.chunks(2).flat_map(|w| [w[1], w[0]]).collect();
    assert!(decoder.decode(&le).is_err());
    // 96 kHz core: sampling frequency code 14 (bits 54 to 57 of the header)
    let mut high = good.clone();
    high[8] = (high[8] & 0xC3) | (14 >> 2 << 2);
    let _ = decoder.decode(&high);
    // the decoder still decodes after the errors
    assert!(decoder.decode(&good).is_ok());
}

proptest! {
    #[test]
    fn random_bytes_after_a_core_sync_word_never_panic(tail in proptest::collection::vec(any::<u8>(), 0..600)) {
        let mut packet = vec![0x7F, 0xFE, 0x80, 0x01];
        packet.extend(tail);
        let mut decoder = DcaDecoder::new().unwrap();
        let _ = decoder.decode(&packet);
    }

    #[test]
    fn a_valid_frame_with_flipped_bytes_never_panics(flips in proptest::collection::vec((0usize..1200, any::<u8>()), 1..12)) {
        let mut packet = first_frame("s51_48k.dts");
        for (at, value) in flips {
            if let Some(byte) = packet.get_mut(at) {
                *byte ^= value;
            }
        }
        let mut decoder = DcaDecoder::new().unwrap();
        let _ = decoder.decode(&packet);
    }
}
