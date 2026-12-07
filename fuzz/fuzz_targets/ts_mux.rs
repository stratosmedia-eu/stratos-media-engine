// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `ts_mux::TsMuxer`: hostile packet payloads, timestamps and stream indexes from a remuxed file
//! (AUD and ADTS checks, audio PES collection, PES packing, PCR and PSI schedule) must never panic.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::ts_mux::{AdtsConfig, TsCodec, TsMuxer, TsStreamSetup};

const CODECS: [TsCodec; 5] = [TsCodec::H264, TsCodec::Hevc, TsCodec::Aac, TsCodec::Ac3, TsCodec::Eac3];

fuzz_target!(|data: &[u8]| {
    let Some((&shape, mut rest)) = data.split_first() else { return };
    let count = usize::from(shape % 4) + 1;
    let setups = (0..count)
        .map(|i| TsStreamSetup {
            codec: CODECS[(usize::from(shape >> 2) + i) % CODECS.len()],
            language: (i % 2 == 1).then(|| "eng,und".to_owned()),
            pcr_period: (i == 0).then_some(i64::from(shape) * 10_000 + 1),
            extradata: if shape & 0x80 != 0 { vec![0, 0, 0, 1, 0x67, 0x64] } else { Vec::new() },
        })
        .collect();
    let adts = AdtsConfig { object_type: 2, sample_rate_index: 3, channel_config: 2 };
    let mut muxer = TsMuxer::new(setups, vec![Some(adts); count], i64::from(shape) * 20_000);
    // Each packet: stream (1 byte), length (2), PTS and DTS (4 + 4, signed), key (1), payload.
    while let Some((head, tail)) = rest.split_at_checked(12) {
        let len = usize::from(u16::from_be_bytes([head[1], head[2]]));
        let pts = i64::from(i32::from_be_bytes([head[3], head[4], head[5], head[6]]));
        let dts = i64::from(i32::from_be_bytes([head[7], head[8], head[9], head[10]]));
        let take = len.min(tail.len());
        let (payload, later) = tail.split_at(take);
        let _ = muxer.write_packet(usize::from(head[0] % 5), payload, Some(pts), Some(dts), head[11] & 1 == 1);
        let _ = muxer.take_output();
        rest = later;
    }
    muxer.flush();
});
