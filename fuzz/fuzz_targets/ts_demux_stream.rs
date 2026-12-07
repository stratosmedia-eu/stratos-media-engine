// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `ts_demux::TsStreamDemuxer` (A3): the first two bytes pick the chunk sizes, the rest is fed in
//! those chunks; the packets must equal the in-memory walk's (`TsDemuxer::packets`), and nothing may panic.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::ts_demux::{TsDemuxer, TsStreamDemuxer};

fuzz_target!(|input: &[u8]| {
    let Some((&[a, b], data)) = input.split_first_chunk::<2>() else {
        return;
    };
    let expected = TsDemuxer::new(data).map(|mut d| d.packets()).map_err(|e| e.to_string());
    let mut seed = u32::from(u16::from_be_bytes([a, b])) | 1;
    let mut demuxer = TsStreamDemuxer::new();
    let mut got = Vec::new();
    let mut rest = data;
    let mut failed = None;
    while !rest.is_empty() && failed.is_none() {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        let n = (usize::try_from(seed).unwrap_or(1) % 5000 + 1).min(rest.len());
        let (chunk, tail) = rest.split_at(n);
        rest = tail;
        if demuxer.push(chunk).is_err() {
            return;
        }
        loop {
            match demuxer.next_packet() {
                Ok(Some(packet)) => got.push(packet),
                Ok(None) => break,
                Err(e) => {
                    failed = Some(e.to_string());
                    break;
                }
            }
        }
    }
    demuxer.finish();
    while failed.is_none() {
        match demuxer.next_packet() {
            Ok(Some(packet)) => got.push(packet),
            Ok(None) => break,
            Err(e) => failed = Some(e.to_string()),
        }
    }
    let streamed = match failed {
        Some(e) => Err(e),
        None => Ok(got),
    };
    assert_eq!(streamed, expected);
});
