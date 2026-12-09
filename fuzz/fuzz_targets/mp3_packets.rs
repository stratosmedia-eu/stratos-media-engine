// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Standalone MP3 tags, frame sync, index construction and generic seek.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::remux::mp3_source::Mp3PacketSource;
use sme_media::remux::session::PacketSource;
use sme_media::source::SliceSource;

fuzz_target!(|input: &[u8]| {
    if let Ok(mut source) = Mp3PacketSource::open(&mut SliceSource::new(input)) {
        let seek_us = input
            .get(..4)
            .and_then(|bytes| <[u8; 4]>::try_from(bytes).ok())
            .map_or(0, |bytes| i64::from(u32::from_be_bytes(bytes) & 0x7f_ffff));
        let _ = source.seek(seek_us);
        while let Ok(Some(packet)) = source.next_packet() {
            assert!(packet.data.offset + u64::from(packet.data.size) <= input.len() as u64);
            assert!(matches!(packet.duration, 576 | 1152));
        }
    }
});
