// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Random input for the MP4 to Annex B filters (TS-05): whatever the `avcC`/`hvcC` record and the packet bytes, `new`
//! and `filter` return a result, never panic, and an `Ok` packet starts with a start code or is empty.

use proptest::prelude::*;
use sme_media::mp4toannexb::{H264ToAnnexB, HevcToAnnexB};

/// A record with a valid-looking head (version 1, a length size byte of 0xff) and random parameter sets after it.
fn record(head: usize) -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 0..256).prop_map(move |tail| {
        let mut r = vec![1u8; head];
        if let Some(last) = r.last_mut() {
            *last = 0xff;
        }
        r.extend(tail);
        r
    })
}

fn starts_with_start_code(out: &[u8]) -> bool {
    out.is_empty() || out.starts_with(&[0, 0, 0, 1]) || out.starts_with(&[0, 0, 1])
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(1000))]

    #[test]
    fn h264_filter_random_bytes_never_panic(
        avcc in prop_oneof![proptest::collection::vec(any::<u8>(), 0..128), record(5)],
        packets in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..512), 1..6),
    ) {
        if let Ok(Some(mut f)) = H264ToAnnexB::new(&avcc) {
            let _ = f.extradata();
            for p in &packets {
                if let Ok(out) = f.filter(p) {
                    prop_assert!(starts_with_start_code(&out));
                }
            }
        }
    }

    #[test]
    fn hevc_filter_random_bytes_never_panic(
        hvcc in prop_oneof![proptest::collection::vec(any::<u8>(), 0..128), record(22)],
        packets in proptest::collection::vec(proptest::collection::vec(any::<u8>(), 0..512), 1..6),
    ) {
        if let Ok(Some(f)) = HevcToAnnexB::new(&hvcc) {
            let _ = f.extradata();
            for p in &packets {
                if let Ok(out) = f.filter(p) {
                    prop_assert!(starts_with_start_code(&out));
                }
            }
        }
    }
}
