// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `ts_demux::TsDemuxer`: packet size detection, resync, PAT/PMT scan and PES reassembly (A2).

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::remux::{session::PacketSource, ts_source::TsPacketSource};
use sme_media::source::{ByteSource, ReaderSource, SliceSource};
use sme_media::ts_demux::TsDemuxer;
use std::io::Cursor;

fuzz_target!(|data: &[u8]| {
    if let Ok(mut demuxer) = TsDemuxer::new(data) {
        let _ = demuxer.stable_program();
        if let Ok(probe) = sme_media::probe::probe(&mut SliceSource::new(data))
            && let Ok(reader) = ReaderSource::new(Cursor::new(data.to_vec()))
            && let Ok((mut packets, mut samples)) = TsPacketSource::open(
                Box::new(reader),
                &probe,
                &[0, 1],
                None,
                0,
                data.last().is_some_and(|last| last & 1 != 0),
            )
        {
            for _ in 0..16 {
                let Ok(Some(packet)) = packets.next_packet() else {
                    break;
                };
                let mut sample = vec![0; packet.data.size as usize];
                let _ = samples.read_exact_at(packet.data.offset, &mut sample);
            }
        }
        let _ = demuxer.packets();
    }
});
