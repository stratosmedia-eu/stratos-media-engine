// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Unit tests for fragmented MP4 sample table parsing ([`sme_media::mp4::fragment_samples`]).

#[path = "common/paths.rs"]
mod paths;

use proptest::prelude::*;
use sme_media::malformed::Error;
use sme_media::mp4::boxes::walk;
use sme_media::mp4::fragment_samples::{
    MAX_FRAGMENTS, MAX_SAMPLES_PER_TRUN, read_all_fragment_samples, read_fragment_samples, read_trex_defaults,
};
use sme_media::source::SliceSource;
use std::path::PathBuf;

fn fixtures() -> PathBuf {
    paths::fixtures()
}

fn load_fixture(name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join(name)).unwrap_or_else(|e| panic!("failed to load {name}: {e}"))
}

#[test]
fn test_h264_aac_fmp4_sample_tables() {
    let data = load_fixture("h264_aac_fmp4.mp4");
    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("valid box tree");

    let trex = read_trex_defaults(&mut source, &nodes).expect("read trex");
    assert!(trex.contains_key(&1), "trex track 1");
    assert!(trex.contains_key(&2), "trex track 2");

    let all = read_all_fragment_samples(&mut source, &nodes).expect("read fragments");
    let v_samples = all.get(&1).expect("video samples");
    let a_samples = all.get(&2).expect("audio samples");

    assert_eq!(v_samples.len(), 2, "video frame count");
    assert_eq!(a_samples.len(), 3, "audio frame count");

    // Video samples
    assert_eq!(v_samples[0].offset, 1484);
    assert_eq!(v_samples[0].size, 1323);
    assert_eq!(v_samples[0].dts, 0);
    assert_eq!(v_samples[0].duration, 2335);
    assert_eq!(v_samples[0].composition_offset, 0);
    assert!(v_samples[0].sync, "first video sample is keyframe");

    assert_eq!(v_samples[1].offset, 2807);
    assert_eq!(v_samples[1].size, 12);
    assert_eq!(v_samples[1].dts, 2335);
    assert_eq!(v_samples[1].duration, 1024);
    assert!(!v_samples[1].sync);

    // Audio samples
    assert_eq!(a_samples[0].offset, 2819);
    assert_eq!(a_samples[0].size, 524);
    assert_eq!(a_samples[0].dts, 0);
    assert_eq!(a_samples[0].duration, 1024);
    assert!(a_samples[0].sync);

    assert_eq!(a_samples[1].offset, 3343);
    assert_eq!(a_samples[1].size, 384);
    assert_eq!(a_samples[1].dts, 1024);
    assert_eq!(a_samples[1].duration, 1024);

    assert_eq!(a_samples[2].offset, 3727);
    assert_eq!(a_samples[2].size, 228);
    assert_eq!(a_samples[2].dts, 2048);
    assert_eq!(a_samples[2].duration, 576);

    // Single-track helper
    let v_single = read_fragment_samples(&mut source, &nodes, 1).expect("read track 1");
    assert_eq!(v_single, *v_samples);
}

#[test]
fn test_frag_keyframe_empty_moov_sample_tables() {
    let data = load_fixture("frag_keyframe_empty_moov.mp4");
    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("valid box tree");

    let all = read_all_fragment_samples(&mut source, &nodes).expect("read fragments");
    let v = all.get(&1).expect("video samples");
    let a = all.get(&2).expect("audio samples");

    assert_eq!(v.len(), 10, "10 video frames");
    assert_eq!(a.len(), 9, "9 audio frames");

    // Video frame 0: keyframe with composition offset
    assert_eq!(v[0].offset, 1540);
    assert_eq!(v[0].size, 1398);
    assert_eq!(v[0].dts, 0);
    assert_eq!(v[0].duration, 1024);
    assert_eq!(v[0].composition_offset, 2048);
    assert!(v[0].sync);

    // Video frame 1: non-keyframe
    assert_eq!(v[1].offset, 2938);
    assert_eq!(v[1].size, 39);
    assert_eq!(v[1].dts, 1024);
    assert_eq!(v[1].duration, 1024);
    assert_eq!(v[1].composition_offset, 5120);
    assert!(!v[1].sync);

    // Video frame 5: keyframe in second fragment
    assert_eq!(v[5].offset, 4947);
    assert_eq!(v[5].dts, 5120);
    assert!(v[5].sync);

    // Audio frame 0
    assert_eq!(a[0].offset, 3070);
    assert_eq!(a[0].size, 524);
    assert_eq!(a[0].dts, 0);
    assert_eq!(a[0].duration, 1600);
    assert!(a[0].sync);

    // Audio frame 1
    assert_eq!(a[1].offset, 3594);
    assert_eq!(a[1].size, 384);
    assert_eq!(a[1].dts, 1600);
    assert_eq!(a[1].duration, 1024);
    assert!(a[1].sync);
}

#[test]
fn test_frag_separate_moof_sample_tables() {
    let data = load_fixture("frag_separate_moof.mp4");
    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("valid box tree");

    let all = read_all_fragment_samples(&mut source, &nodes).expect("read fragments");
    let v = all.get(&1).expect("video samples");
    let a = all.get(&2).expect("audio samples");

    assert_eq!(v.len(), 10);
    assert_eq!(a.len(), 9);

    assert_eq!(v[0].offset, 1424);
    assert_eq!(v[0].size, 1398);
    assert_eq!(v[0].dts, 0);
    assert!(v[0].sync);

    assert_eq!(a[0].offset, 3102);
    assert_eq!(a[0].size, 524);
    assert_eq!(a[0].dts, 0);
    assert_eq!(a[0].duration, 1600);
}

#[test]
fn test_frag_every_frame_sample_tables() {
    let data = load_fixture("frag_every_frame.mp4");
    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("valid box tree");

    let all = read_all_fragment_samples(&mut source, &nodes).expect("read fragments");
    let v = all.get(&1).expect("video samples");
    let a = all.get(&2).expect("audio samples");

    assert_eq!(v.len(), 10);
    assert_eq!(a.len(), 9);

    assert_eq!(v[0].offset, 1388);
    assert_eq!(v[0].size, 1398);
    assert_eq!(v[0].dts, 0);
    assert_eq!(v[0].duration, 1024);
    assert!(v[0].sync);

    assert_eq!(v[5].offset, 5579);
    assert_eq!(v[5].dts, 6144);
    assert_eq!(v[5].duration, 1024);
    assert!(v[5].sync);

    assert_eq!(a[0].offset, 2902);
    assert_eq!(a[0].size, 524);
    assert_eq!(a[0].duration, 1600);
}

#[test]
fn test_frag_duration_sample_tables() {
    let data = load_fixture("frag_duration.mp4");
    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("valid box tree");

    let all = read_all_fragment_samples(&mut source, &nodes).expect("read fragments");
    let v = all.get(&1).expect("video samples");
    let a = all.get(&2).expect("audio samples");

    assert_eq!(v.len(), 10);
    assert_eq!(a.len(), 9);

    assert_eq!(v[0].offset, 1540);
    assert_eq!(v[0].size, 1398);
    assert_eq!(a[0].offset, 3070);
    assert_eq!(a[0].size, 524);
}

#[test]
fn test_missing_track_returns_empty_vector() {
    let data = load_fixture("h264_aac_fmp4.mp4");
    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("valid box tree");

    let samples = read_fragment_samples(&mut source, &nodes, 999).expect("nonexistent track");
    assert!(samples.is_empty());
}

fn make_box(fourcc: &[u8; 4], payload: &[u8]) -> Vec<u8> {
    let size = (payload.len() + 8) as u32;
    let mut out = size.to_be_bytes().to_vec();
    out.extend_from_slice(fourcc);
    out.extend_from_slice(payload);
    out
}

#[test]
fn test_max_fragments_limit_exceeded_is_malformed() {
    // Generate valid ftyp and moov, followed by MAX_FRAGMENTS + 1 moof boxes.
    let ftyp = make_box(b"ftyp", b"isom\0\0\0\x01isomiso2");
    let moov = make_box(b"moov", &[]);
    let mut data = [ftyp, moov].concat();

    let moof = make_box(b"moof", &[]);
    for _ in 0..MAX_FRAGMENTS + 1 {
        data.extend_from_slice(&moof);
    }

    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("walk ok");
    let result = read_all_fragment_samples(&mut source, &nodes);
    assert!(
        matches!(result, Err(Error::Malformed(m)) if m.reason.contains("MAX_FRAGMENTS")),
        "expected MAX_FRAGMENTS malformed error, got {result:?}"
    );
}

#[test]
fn test_max_samples_per_trun_limit_exceeded_is_malformed() {
    let ftyp = make_box(b"ftyp", b"isom\0\0\0\x01isomiso2");
    let moov = make_box(b"moov", &[]);

    // Build tfhd for track 1
    let mut tfhd_payload = 0x0000_0000u32.to_be_bytes().to_vec(); // version=0, flags=0
    tfhd_payload.extend_from_slice(&1u32.to_be_bytes()); // track_id=1
    let tfhd = make_box(b"tfhd", &tfhd_payload);

    // Build trun with sample_count = MAX_SAMPLES_PER_TRUN + 1
    let count = (MAX_SAMPLES_PER_TRUN + 1) as u32;
    let mut trun_payload = 0x0000_0000u32.to_be_bytes().to_vec(); // version=0, flags=0
    trun_payload.extend_from_slice(&count.to_be_bytes());
    let trun = make_box(b"trun", &trun_payload);

    let traf = make_box(b"traf", &[tfhd, trun].concat());
    let moof = make_box(b"moof", &traf);
    let data = [ftyp, moov, moof].concat();

    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("walk ok");
    let result = read_all_fragment_samples(&mut source, &nodes);
    assert!(
        matches!(result, Err(Error::Malformed(m)) if m.reason.contains("MAX_SAMPLES_PER_TRUN")),
        "expected MAX_SAMPLES_PER_TRUN error, got {result:?}"
    );
}

#[test]
fn test_traf_without_tfhd_is_malformed() {
    let ftyp = make_box(b"ftyp", b"isom\0\0\0\x01isomiso2");
    let moov = make_box(b"moov", &[]);
    let traf = make_box(b"traf", &[]); // empty traf
    let moof = make_box(b"moof", &traf);
    let data = [ftyp, moov, moof].concat();

    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("walk ok");
    let result = read_all_fragment_samples(&mut source, &nodes);
    assert!(
        matches!(result, Err(Error::Malformed(m)) if m.reason.contains("traf box without tfhd")),
        "expected traf without tfhd error, got {result:?}"
    );
}

#[test]
fn test_invalid_track_id_zero_is_malformed() {
    let ftyp = make_box(b"ftyp", b"isom\0\0\0\x01isomiso2");
    let moov = make_box(b"moov", &[]);

    let mut tfhd_payload = 0x0000_0000u32.to_be_bytes().to_vec();
    tfhd_payload.extend_from_slice(&0u32.to_be_bytes()); // invalid track_id=0
    let tfhd = make_box(b"tfhd", &tfhd_payload);

    let traf = make_box(b"traf", &tfhd);
    let moof = make_box(b"moof", &traf);
    let data = [ftyp, moov, moof].concat();

    let mut source = SliceSource::new(&data);
    let nodes = walk(&mut source).expect("walk ok");
    let result = read_all_fragment_samples(&mut source, &nodes);
    assert!(
        matches!(result, Err(Error::Malformed(m)) if m.reason.contains("invalid track id 0")),
        "expected track id 0 error, got {result:?}"
    );
}

proptest! {
    #[test]
    fn proptest_arbitrary_bytes_no_panic(bytes in proptest::collection::vec(any::<u8>(), 0..2048)) {
        let mut source = SliceSource::new(&bytes);
        if let Ok(nodes) = walk(&mut source) {
            let _ = read_all_fragment_samples(&mut source, &nodes);
            let _ = read_trex_defaults(&mut source, &nodes);
            let _ = read_fragment_samples(&mut source, &nodes, 1);
        }
    }

    #[test]
    fn proptest_synthetic_fragment_no_panic(
        track_id in 0u32..5,
        default_dur in any::<u32>(),
        default_size in any::<u32>(),
        default_flags in any::<u32>(),
        trun_flags in 0u32..0x1000,
        sample_count in 0u32..100,
        data_offset in any::<i32>(),
        first_flags in any::<u32>(),
        sample_payload in proptest::collection::vec(any::<u8>(), 0..256),
    ) {
        let ftyp = make_box(b"ftyp", b"isom\0\0\0\x01isomiso2");
        let moov = make_box(b"moov", &[]);

        let mut tfhd_payload = 0x0000_0038u32.to_be_bytes().to_vec(); // duration, size, flags present
        tfhd_payload.extend_from_slice(&track_id.to_be_bytes());
        tfhd_payload.extend_from_slice(&default_dur.to_be_bytes());
        tfhd_payload.extend_from_slice(&default_size.to_be_bytes());
        tfhd_payload.extend_from_slice(&default_flags.to_be_bytes());
        let tfhd = make_box(b"tfhd", &tfhd_payload);

        let mut trun_payload = (trun_flags & 0x00FF_FFFF).to_be_bytes().to_vec();
        trun_payload.extend_from_slice(&sample_count.to_be_bytes());
        if trun_flags & 0x01 != 0 {
            trun_payload.extend_from_slice(&(data_offset as u32).to_be_bytes());
        }
        if trun_flags & 0x04 != 0 {
            trun_payload.extend_from_slice(&first_flags.to_be_bytes());
        }
        trun_payload.extend_from_slice(&sample_payload);
        let trun = make_box(b"trun", &trun_payload);

        let traf = make_box(b"traf", &[tfhd, trun].concat());
        let moof = make_box(b"moof", &traf);
        let data = [ftyp, moov, moof].concat();

        let mut source = SliceSource::new(&data);
        if let Ok(nodes) = walk(&mut source) {
            let res = read_all_fragment_samples(&mut source, &nodes);
            if let Ok(map) = res {
                for (_, samples) in map {
                    for s in samples {
                        assert!(s.offset.checked_add(u64::from(s.size)).is_some());
                    }
                }
            }
        }
    }
}
