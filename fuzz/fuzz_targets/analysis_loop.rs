// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for the stream analysis loop (TS-01) with a hostile packet source: stream setups, packet stream indexes,
//! sizes, timestamps and durations all come from the input, then the timing estimates run on the result.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::analysis::timings::{self, StreamTimes};
use sme_media::analysis::{self, Packet, PacketSource, StreamSetup};
use sme_media::malformed::Result;
use sme_media::probe::StreamKind;

struct Hostile<'a> {
    setups: Vec<StreamSetup>,
    data: &'a [u8],
    flags: u8,
}

fn i64_at(bytes: &[u8]) -> i64 {
    let mut word = [0u8; 8];
    for (slot, byte) in word.iter_mut().zip(bytes) {
        *slot = *byte;
    }
    i64::from_le_bytes(word)
}

impl PacketSource for Hostile<'_> {
    fn format_name(&self) -> &'static str {
        ["ac3", "mpegts", "flv", "mpeg"][usize::from(self.flags & 3)]
    }
    fn no_timestamps(&self) -> bool {
        self.flags & 4 != 0
    }
    fn no_header(&self) -> bool {
        self.flags & 8 != 0
    }
    fn streams(&self) -> &[StreamSetup] {
        &self.setups
    }
    fn next_packet(&mut self) -> Result<Option<Packet>> {
        let Some((chunk, rest)) = self.data.split_at_checked(20) else {
            return Ok(None);
        };
        self.data = rest;
        let dts = i64_at(chunk.get(4..12).unwrap_or_default());
        Ok(Some(Packet {
            stream: usize::from(chunk[0]),
            size: u64::from(u16::from_le_bytes([chunk[1], chunk[2]])),
            dts: (chunk[3] & 1 != 0).then_some(dts),
            pts: (chunk[3] & 2 != 0).then_some(dts.wrapping_add(i64::from(chunk[3]))),
            duration: i64_at(chunk.get(12..20).unwrap_or_default()),
            params_known: chunk[3] & 4 != 0,
        }))
    }
}

fuzz_target!(|data: &[u8]| {
    let Some((&count, rest)) = data.split_first() else { return };
    let Some((&flags, mut rest)) = rest.split_first() else { return };
    let mut setups = Vec::new();
    for _ in 0..(count % 4) {
        let Some((head, tail)) = rest.split_at_checked(6) else { return };
        rest = tail;
        setups.push(StreamSetup {
            kind: [StreamKind::Audio, StreamKind::Video, StreamKind::Subtitle, StreamKind::Data][usize::from(head[0] & 3)],
            time_base: (i64::from(head[1]) - 8, i64::from(u16::from_le_bytes([head[2], head[3]]))),
            full_raw: head[0] & 4 != 0,
            attached_pic: head[0] & 8 != 0,
            frame_rates_known: head[0] & 16 != 0,
            fps_frames: u64::from(head[4] % 64),
            avg_frame_rate: (head[0] & 32 != 0).then_some((i64::from(head[5]), 1)),
        });
    }
    let mut source = Hostile { setups: setups.clone(), data: rest, flags };
    if let Ok(result) = analysis::run(&mut source) {
        let mut streams: Vec<StreamTimes> = setups
            .iter()
            .zip(&result.streams)
            .map(|(setup, state)| StreamTimes {
                time_base: setup.time_base,
                start: state.first_dts,
                duration: None,
                bit_rate: state.codec_info_duration,
                text: setup.kind == StreamKind::Subtitle,
                video_with_packets: setup.kind == StreamKind::Video && state.frames > 1,
            })
            .collect();
        let _ = timings::estimate(&mut streams, i64::try_from(result.read_size).ok(), 0);
    }
});
