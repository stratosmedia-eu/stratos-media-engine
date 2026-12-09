// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz consecutive MLP or TrueHD access units, including major sync resets and decoder history.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_audio::mlp::Decoder;

fuzz_target!(|data: &[u8]| {
    let mut bytes = data;
    let mut decoder = Decoder::default();
    for _ in 0..64 {
        let Some([hi, lo, ..]) = bytes.get(..4) else { break };
        let length = usize::from(u16::from_be_bytes([*hi, *lo]) & 0x0fff) * 2;
        let unit = bytes.get(..length).unwrap_or(bytes);
        if let Ok(Some(frame)) = decoder.decode(unit, |sync| sme_media::mlp_header::parse(sync).ok().map(Into::into)) {
            let channels = frame.layout.count_ones() as usize;
            assert!((1..=8).contains(&channels));
            assert!(frame.samples.len() <= channels * 160);
            assert_eq!(frame.samples.len() % channels, 0);
        }
        if length < 4 || length >= bytes.len() {
            break;
        }
        bytes = &bytes[length..];
    }
});
