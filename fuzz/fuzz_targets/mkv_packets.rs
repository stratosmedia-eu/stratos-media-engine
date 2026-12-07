// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target: the Matroska packet source on arbitrary bytes: every track's blocks, then every
//! packet read out. A panic, hang or runaway allocation is a finding.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::remux::mkv_source::{MatroskaFrameSource, MatroskaPacketSource};
use sme_media::remux::session::PacketSource;
use sme_media::source::SliceSource;

fuzz_target!(|data: &[u8]| {
    if let Ok(mut source) = MatroskaPacketSource::open(&mut SliceSource::new(data), &[]) {
        while let Ok(Some(_)) = source.next_packet() {}
    }
    if let Ok(mut source) = MatroskaFrameSource::open(&mut SliceSource::new(data), &[]) {
        while let Ok(Some(_)) = source.next_frame() {}
    }
});
