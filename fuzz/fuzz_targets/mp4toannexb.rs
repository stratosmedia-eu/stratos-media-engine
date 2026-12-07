// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Fuzz target for `mp4toannexb`: a hostile `avcC`/`hvcC` record and hostile length-prefixed packets (TS-05) must
//! never panic in `H264ToAnnexB` or `HevcToAnnexB`.

#![no_main]

use libfuzzer_sys::fuzz_target;
use sme_media::mp4toannexb::{H264ToAnnexB, HevcToAnnexB};

fuzz_target!(|data: &[u8]| {
    let Some((&shape, rest)) = data.split_first() else { return };
    let split = usize::from(shape & 0x7f).min(rest.len());
    let (record, packets) = rest.split_at(split);
    let chunks = packets.chunks(usize::from(shape >> 7) * 200 + 57);
    if shape & 1 == 0 {
        if let Ok(Some(mut f)) = H264ToAnnexB::new(record) {
            for p in chunks {
                let _ = f.filter(p);
            }
        }
    } else if let Ok(Some(f)) = HevcToAnnexB::new(record) {
        for p in chunks {
            let _ = f.filter(p);
        }
    }
});
