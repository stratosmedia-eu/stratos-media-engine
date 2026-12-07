// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! A3: the incremental MPEG-TS demuxer (`TsStreamDemuxer`) returns exactly the packets of the in-memory walk
//! (`TsDemuxer::packets`), whatever the chunk sizes, also on cut, resynced and malformed input; Opus PIDs lose
//! their control headers as with the reference's parser; streams a new PMT version adds are followed.

use sme_media::ts_demux::{MAX_STREAM_BUFFER, TS_PACKET_SIZE, TsDemuxer, TsPacket, TsStreamDemuxer};

const FIXTURES: &[(&str, &[u8])] = &[
    ("h264_aac.ts", include_bytes!("fixtures/h264_aac.ts")),
    ("mpeg2_aac.ts", include_bytes!("fixtures/mpeg2_aac.ts")),
    ("ts_ac3_only.ts", include_bytes!("fixtures/ts_ac3_only.ts")),
    (
        "ts_h264_aac_offset10.ts",
        include_bytes!("fixtures/ts_h264_aac_offset10.ts"),
    ),
    (
        "ts_h264_aac_resend.ts",
        include_bytes!("fixtures/ts_h264_aac_resend.ts"),
    ),
    ("ts_h264_ac3.ts", include_bytes!("fixtures/ts_h264_ac3.ts")),
    ("ts_hevc_aac.ts", include_bytes!("fixtures/ts_hevc_aac.ts")),
    ("ts_mpeg2_mp2.ts", include_bytes!("fixtures/ts_mpeg2_mp2.ts")),
    ("ts_two_programs.ts", include_bytes!("fixtures/ts_two_programs.ts")),
    ("ts_h264_opus.ts", include_bytes!("fixtures/ts_h264_opus.ts")),
    (
        "ts_pmt_version_change.ts",
        include_bytes!("fixtures/ts_pmt_version_change.ts"),
    ),
];

#[test]
fn packets_opus_pid_equals_reference_copy_bytes() {
    let data = include_bytes!("fixtures/ts_h264_opus.ts");
    let packets = in_memory(data).expect("demuxes");
    let opus: Vec<u8> = packets
        .iter()
        .filter(|p| p.pid == 0x101)
        .flat_map(|p| p.data.iter().copied())
        .collect();
    // jellyfin-ffmpeg 8.1.3-1: `ffmpeg -i ts_h264_opus.ts -map 0:a -c copy -f data - | md5sum` (fixtures README).
    assert_eq!(opus.len(), 2736);
    assert_eq!(sme_media::md5::hex(&opus), "f815fbecba2ab47a35058dd5be03a2b9");
    assert!(
        packets
            .iter()
            .filter(|p| p.pid == 0x101)
            .all(|p| p.stream_type == 0x06 && p.pts.is_some())
    );
}

#[test]
fn packets_pmt_version_change_follows_the_new_stream() {
    let data = include_bytes!("fixtures/ts_pmt_version_change.ts");
    let mut demuxer = TsDemuxer::new(data).expect("ts");
    assert_eq!(demuxer.streams(), vec![(0x100, 0x1b), (0x101, 0x0f)]);
    let packets = demuxer.packets();
    // jellyfin-ffmpeg 8.1.3-1 ffprobe -show_packets: PID 0x102 has 23 AAC frames, 2247 bytes, first pts 213910.
    let added: Vec<&TsPacket> = packets.iter().filter(|p| p.pid == 0x102).collect();
    assert_eq!(added.len(), 2);
    assert_eq!(added.iter().map(|p| p.data.len()).sum::<usize>(), 2247);
    assert_eq!(added.first().and_then(|p| p.pts), Some(213_910));
    assert_eq!(demuxer.streams(), vec![(0x100, 0x1b), (0x101, 0x0f), (0x102, 0x0f)]);
}

/// The in-memory result: `Ok(packets)` or the error text.
fn in_memory(data: &[u8]) -> Result<Vec<TsPacket>, String> {
    let mut demuxer = TsDemuxer::new(data).map_err(|e| e.to_string())?;
    Ok(demuxer.packets())
}

/// The streamed result, pushing `data` in the chunk sizes `sizes` yields (cycled), draining after every push.
fn streamed(data: &[u8], mut sizes: impl FnMut() -> usize) -> Result<Vec<TsPacket>, String> {
    let mut demuxer = TsStreamDemuxer::new();
    let mut out = Vec::new();
    let mut rest = data;
    while !rest.is_empty() {
        let n = sizes().clamp(1, rest.len());
        let (chunk, tail) = rest.split_at(n);
        demuxer.push(chunk).map_err(|e| e.to_string())?;
        rest = tail;
        while let Some(packet) = demuxer.next_packet().map_err(|e| e.to_string())? {
            out.push(packet);
        }
    }
    demuxer.finish();
    while let Some(packet) = demuxer.next_packet().map_err(|e| e.to_string())? {
        out.push(packet);
    }
    Ok(out)
}

/// A small deterministic generator for chunk sizes (xorshift32).
fn random_sizes(mut seed: u32, max: usize) -> impl FnMut() -> usize {
    move || {
        seed ^= seed << 13;
        seed ^= seed >> 17;
        seed ^= seed << 5;
        usize::try_from(seed).unwrap_or(1) % max + 1
    }
}

fn assert_same(name: &str, data: &[u8]) {
    let expected = in_memory(data);
    for size in [1usize, 188, 4096] {
        assert_eq!(streamed(data, || size), expected, "{name}: chunks of {size}");
    }
    for seed in [1u32, 7, 0x5eed] {
        assert_eq!(
            streamed(data, random_sizes(seed, 9000)),
            expected,
            "{name}: random chunks, seed {seed}"
        );
    }
}

#[test]
fn next_packet_fixtures_equal_in_memory_for_every_chunking() {
    for (name, data) in FIXTURES {
        assert!(in_memory(data).is_ok_and(|p| !p.is_empty()), "{name} demuxes");
        assert_same(name, data);
    }
}

#[test]
fn next_packet_cut_and_garbage_files_equal_in_memory() {
    let (_, data) = FIXTURES[8];
    // Cut mid-packet at the start (resync), cut at the end, and 300 bytes of garbage inside.
    assert_same("cut start", &data[100..]);
    assert_same("cut end", &data[..data.len() - 77]);
    let mut garbage = data[..188 * 20].to_vec();
    garbage.extend(std::iter::repeat_n(0x11u8, 300));
    garbage.extend_from_slice(&data[188 * 20..]);
    assert_same("garbage", &garbage);
    // A gap longer than the resync window ends both walks at the same place.
    let mut gap = data[..188 * 20].to_vec();
    gap.extend(std::iter::repeat_n(0u8, 70_000));
    gap.extend_from_slice(&data[188 * 20..]);
    assert_same("long gap", &gap);
}

#[test]
fn next_packet_m2ts_resyncs_after_a_cut_start() {
    let (_, data) = FIXTURES[3];
    let mut m2ts = Vec::new();
    for packet in data.chunks_exact(TS_PACKET_SIZE) {
        m2ts.extend_from_slice(&[0; 4]);
        m2ts.extend_from_slice(packet);
    }
    let cut = m2ts.get(17..).expect("a partial first packet");
    assert!(in_memory(cut).is_ok_and(|packets| !packets.is_empty()));
    assert_same("M2TS cut start", cut);
}

#[test]
fn next_packet_not_ts_reports_the_same_error() {
    let data = vec![0u8; 10_000];
    let expected = in_memory(&data);
    assert!(expected.is_err());
    assert_eq!(streamed(&data, || 1000), expected);
    assert_eq!(streamed(&[], || 1), in_memory(&[]));
}

#[test]
fn push_over_the_buffer_limit_is_refused() {
    let mut demuxer = TsStreamDemuxer::new();
    assert!(demuxer.push(&vec![0u8; MAX_STREAM_BUFFER + 1]).is_err());
    assert!(demuxer.push(&[0x47]).is_ok());
    demuxer.finish();
    assert!(demuxer.push(&[0x47]).is_err());
}

#[test]
fn packet_size_is_known_after_the_probe() {
    let (_, data) = FIXTURES[0];
    let mut demuxer = TsStreamDemuxer::new();
    assert_eq!(demuxer.packet_size(), None);
    demuxer.push(&data[..2000]).expect("small push");
    assert_eq!(demuxer.next_packet().expect("waiting"), None);
    assert_eq!(demuxer.packet_size(), None);
    demuxer.finish();
    let _ = demuxer.next_packet().expect("ts");
    assert_eq!(demuxer.packet_size(), Some(188));
}

proptest::proptest! {
    #[test]
    fn chunking_never_changes_the_output(seed in 1u32.., max in 1usize..20_000, fixture in 0usize..FIXTURES.len()) {
        let (_, data) = FIXTURES[fixture];
        proptest::prop_assert_eq!(streamed(data, random_sizes(seed, max)), in_memory(data));
    }

    #[test]
    fn chunking_random_bytes_never_panics_and_matches(
        bytes in proptest::collection::vec(proptest::num::u8::ANY, 0..6000),
        seed in 1u32..,
    ) {
        proptest::prop_assert_eq!(streamed(&bytes, random_sizes(seed, 700)), in_memory(&bytes));
    }
}
