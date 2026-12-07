// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Property-based testing for packet sources (`Mp4PacketSource`, `MatroskaPacketSource`) and the fragment builder
//! (`build_segment`) under random and mutated inputs (T57). Whatever the input bytes or packet timestamps, sources
//! and builders return a typed result (never panic, never hang, stay within memory and table limits).

#[path = "common/paths.rs"]
mod paths;

use proptest::prelude::*;
use sme_media::limits::{MAX_CONTAINER_DEPTH, MAX_PROBE_MEMORY_PER_FILE, MAX_TRACKS};
use sme_media::malformed::Error;
use sme_media::mp4::boxes::walk;
use sme_media::remux::builder::{BuildError, RunTimeline, build_segment};
use sme_media::remux::mkv_source::MatroskaPacketSource;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::session::{ByteRange, Packet, PacketSource};
use sme_media::source::SliceSource;
use std::time::Duration;

/// How long a call may run before the watchdog aborts as a hang.
const HANG_GUARD: Duration = Duration::from_secs(300);
/// Maximum packet iteration steps to prevent unbounded loops during property tests.
const MAX_PACKET_ITERATIONS: usize = 200;

fn config() -> ProptestConfig {
    ProptestConfig::with_cases(120)
}

fn fixture(name: &str) -> Vec<u8> {
    std::fs::read(paths::fixtures().join(name)).expect("fixture exists")
}

fn mutated(name: &'static str) -> impl Strategy<Value = Vec<u8>> {
    let data = fixture(name);
    let len = data.len();
    (
        proptest::collection::vec((0..len, any::<u8>()), 0..12),
        proptest::option::of(0..=len),
    )
        .prop_map(move |(edits, cut)| {
            let mut copy = data.clone();
            for (at, value) in edits {
                copy[at] = value;
            }
            if let Some(cut) = cut {
                copy.truncate(cut);
            }
            copy
        })
}

fn random_bytes() -> impl Strategy<Value = Vec<u8>> {
    proptest::collection::vec(any::<u8>(), 0..2048)
}

fn timed<T>(what: &'static str, f: impl FnOnce() -> T) -> T {
    let (done, wait) = std::sync::mpsc::channel::<()>();
    let guard = std::thread::spawn(move || {
        if wait.recv_timeout(HANG_GUARD) == Err(std::sync::mpsc::RecvTimeoutError::Timeout) {
            eprintln!("{what}: no result after {HANG_GUARD:?}: a hang");
            std::process::abort();
        }
    });
    let out = f();
    let _ = done.send(());
    let _ = guard.join();
    out
}

fn check_io<T>(res: Result<T, Error>) -> Option<T> {
    match res {
        Ok(val) => Some(val),
        Err(Error::Malformed(_) | Error::Unsupported(_)) => None,
        Err(Error::Io(err)) => panic!("SliceSource unexpected I/O error: {err}"),
    }
}

// --- 1. Mp4PacketSource: random bytes and stream selections -----------------

proptest! {
    #![proptest_config(config())]

    #[test]
    fn mp4_packet_source_random_bytes_returns_result(
        data in random_bytes(),
        stream_choice in 0..4u8,
    ) {
        let streams: &[usize] = match stream_choice {
            0 => &[],
            1 => &[0],
            2 => &[1],
            _ => &[0, 2],
        };

        if let Some(mut source) = check_io(timed("Mp4PacketSource::open random", || {
            Mp4PacketSource::open(&mut SliceSource::new(&data), streams)
        })) {
            assert!(source.track_setups().len() <= MAX_TRACKS);
            let mut count = 0usize;
            while let Some(pkt_opt) = check_io(timed("Mp4PacketSource::next_packet random", || {
                source.next_packet()
            })) {
                let Some(pkt) = pkt_opt else { break; };
                assert!(pkt.data.offset <= data.len() as u64);
                count += 1;
                if count >= MAX_PACKET_ITERATIONS {
                    break;
                }
            }
        }
    }

    #[test]
    fn mp4_packet_source_mutated_h264_aac_returns_result(
        data in mutated("h264_aac.mp4"),
    ) {
        exercise_mp4_source(&data);
    }

    #[test]
    fn mp4_packet_source_mutated_fmp4_returns_result(
        data in mutated("h264_aac_fmp4.mp4"),
    ) {
        exercise_mp4_source(&data);
    }

    #[test]
    fn mp4_packet_source_mutated_bframes_returns_result(
        data in mutated("mp4_bframes.mp4"),
    ) {
        exercise_mp4_source(&data);
    }

    #[test]
    fn mp4_packet_source_mutated_editlist_returns_result(
        data in mutated("mp4_editlist.mp4"),
    ) {
        exercise_mp4_source(&data);
    }
}

fn exercise_mp4_source(data: &[u8]) {
    // Check seeking on fresh source before consuming packets.
    if let Some(mut source) = check_io(timed("Mp4PacketSource::open seek", || {
        Mp4PacketSource::open(&mut SliceSource::new(data), &[])
    })) {
        let setups = source.track_setups().to_vec();
        if let Some(&(stream, _)) = setups.first() {
            let _ = check_io(timed("Mp4PacketSource::seek 0", || source.seek(stream, 0)));
        }
    }

    if let Some(mut source) = check_io(timed("Mp4PacketSource::open mutated", || {
        Mp4PacketSource::open(&mut SliceSource::new(data), &[])
    })) {
        let setups = source.track_setups().to_vec();
        assert!(setups.len() <= MAX_TRACKS);

        let mut packets = Vec::new();
        let mut count = 0usize;
        while let Some(pkt_opt) = check_io(timed("Mp4PacketSource::next_packet mutated", || source.next_packet())) {
            let Some(pkt) = pkt_opt else {
                break;
            };
            assert!(pkt.data.offset <= data.len() as u64);
            packets.push(pkt);
            count += 1;
            if count >= MAX_PACKET_ITERATIONS {
                break;
            }
        }

        // Feed extracted packets to build_segment.
        if !packets.is_empty() && !setups.is_empty() {
            let tracks: Vec<(usize, u32)> = setups.iter().map(|(stream, t)| (*stream, t.track_id)).collect();
            let mut timeline = RunTimeline::new();
            if let Ok(built) = timed("build_segment from mp4 source", || {
                build_segment(&mut SliceSource::new(data), 1, &tracks, &mut timeline, &packets)
            }) {
                let bytes = built.to_bytes();
                if let Ok(nodes) = walk(&mut SliceSource::new(&bytes)) {
                    for node in &nodes {
                        assert!(node.depth <= MAX_CONTAINER_DEPTH + 1);
                        assert!(node.header.end() <= bytes.len() as u64);
                    }
                }
            }
        }
    }
}

// --- 2. MatroskaPacketSource: random bytes and mutated fixtures --------------

proptest! {
    #![proptest_config(config())]

    #[test]
    fn mkv_packet_source_random_bytes_returns_result(
        data in random_bytes(),
        stream_choice in 0..4u8,
    ) {
        let streams: &[usize] = match stream_choice {
            0 => &[],
            1 => &[0],
            2 => &[1],
            _ => &[0, 2],
        };

        if let Some(mut source) = check_io(timed("MatroskaPacketSource::open random", || {
            MatroskaPacketSource::open(&mut SliceSource::new(&data), streams)
        })) {
            let mut count = 0usize;
            while let Some(pkt_opt) = check_io(timed("MatroskaPacketSource::next_packet random", || {
                source.next_packet()
            })) {
                let Some(pkt) = pkt_opt else { break; };
                assert!(pkt.data.offset <= data.len() as u64);
                count += 1;
                if count >= MAX_PACKET_ITERATIONS {
                    break;
                }
            }
        }
    }

    #[test]
    fn mkv_packet_source_mutated_h264_aac_returns_result(
        data in mutated("h264_aac.mkv"),
    ) {
        exercise_mkv_source(&data);
    }

    #[test]
    fn mkv_packet_source_mutated_vp9_opus_returns_result(
        data in mutated("vp9_opus.webm"),
    ) {
        exercise_mkv_source(&data);
    }

    #[test]
    fn mkv_packet_source_mutated_multi_returns_result(
        data in mutated("mkv_multi.mkv"),
    ) {
        exercise_mkv_source(&data);
    }
}

fn exercise_mkv_source(data: &[u8]) {
    if let Some(mut source) = check_io(timed("MatroskaPacketSource::open mutated", || {
        MatroskaPacketSource::open(&mut SliceSource::new(data), &[])
    })) {
        let mut packets = Vec::new();
        let mut count = 0usize;
        while let Some(pkt_opt) = check_io(timed("MatroskaPacketSource::next_packet mutated", || {
            source.next_packet()
        })) {
            let Some(pkt) = pkt_opt else {
                break;
            };
            assert!(pkt.data.offset <= data.len() as u64);
            packets.push(pkt);
            count += 1;
            if count >= MAX_PACKET_ITERATIONS {
                break;
            }
        }

        // Feed extracted packets to build_segment if available.
        if !packets.is_empty() {
            let stream = packets[0].stream;
            let tracks = vec![(stream, 1u32)];
            let own_packets: Vec<Packet> = packets.into_iter().filter(|p| p.stream == stream).collect();
            let mut timeline = RunTimeline::new();
            if let Ok(built) = timed("build_segment from mkv source", || {
                build_segment(&mut SliceSource::new(data), 1, &tracks, &mut timeline, &own_packets)
            }) {
                let bytes = built.to_bytes();
                if let Ok(nodes) = walk(&mut SliceSource::new(&bytes)) {
                    for node in &nodes {
                        assert!(node.depth <= MAX_CONTAINER_DEPTH + 1);
                        assert!(node.header.end() <= bytes.len() as u64);
                    }
                }
            }
        }
    }
}

// --- 3. build_segment: arbitrary generated packet streams --------------------

fn arbitrary_packets() -> impl Strategy<Value = Vec<Packet>> {
    proptest::collection::vec(
        (
            0..=2usize,
            -10_000..=500_000i64,
            proptest::option::of(-10_000..=500_000i64),
            0..=10_000u32,
            any::<bool>(),
            0..=1024u64,
            0..=256u32,
        )
            .prop_map(|(stream, dts, pts, duration, keyframe, offset, size)| Packet {
                stream,
                dts,
                pts,
                duration,
                keyframe,
                data: ByteRange { offset, size },
            }),
        0..=30,
    )
    .prop_map(|mut pkts| {
        // build_segment requires non-decreasing DTS per stream.
        pkts.sort_by_key(|a| (a.stream, a.dts));
        pkts
    })
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn build_segment_arbitrary_packets_returns_result(
        payload in proptest::collection::vec(any::<u8>(), 0..2048),
        packets in arbitrary_packets(),
        sequence in 1..=10u32,
        continuous in any::<bool>(),
    ) {
        let tracks: Vec<(usize, u32)> = vec![(0, 1), (1, 2), (2, 3)];
        let mut timeline = if continuous {
            RunTimeline::continuous(&[(0, 1000), (1, 48000), (2, 1000)])
        } else {
            RunTimeline::new()
        };

        let result = timed("build_segment arbitrary", || {
            build_segment(
                &mut SliceSource::new(&payload),
                sequence,
                &tracks,
                &mut timeline,
                &packets,
            )
        });

        match result {
            Ok(built) => {
                let bytes = built.to_bytes();
                assert!((bytes.len() as u64) <= MAX_PROBE_MEMORY_PER_FILE);
                if let Ok(nodes) = walk(&mut SliceSource::new(&bytes)) {
                    for node in &nodes {
                        assert!(node.depth <= MAX_CONTAINER_DEPTH + 1);
                        assert!(node.header.end() <= bytes.len() as u64);
                    }
                }
            }
            Err(BuildError::Invalid(_) | BuildError::Write(_) | BuildError::Source(_)) => {
                // Typed errors returned cleanly without panicking.
            }
        }
    }
}
