// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Matroska packet source against the reference demuxer's packet lists (`corpus/golden/fixtures-mkv-packets/`), against
//! hand-built files for lacing, unknown-size clusters, block groups and codec delay, and against hostile input.

#[path = "common/json.rs"]
mod json;
#[path = "common/json_arr.rs"]
mod json_arr;
#[path = "common/json_get.rs"]
mod json_get;
#[path = "common/json_num.rs"]
mod json_num;
#[path = "common/paths.rs"]
mod paths;

use json::parse_json;
use paths::fixtures;
use sme_media::malformed::Error;
use sme_media::matroska::probe::probe_detailed;
use sme_media::remux::mkv_source::{MatroskaPacketSource, MatroskaPacketStream};
use sme_media::remux::session::{Packet, PacketSource};
use sme_media::source::{ReaderSource, SliceSource};
use std::io::Cursor;
use std::path::{Path, PathBuf};

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn read_all(source: &mut MatroskaPacketSource) -> Vec<Packet> {
    let mut out = Vec::new();
    while let Some(p) = source.next_packet().expect("memory source") {
        out.push(p);
    }
    out
}

fn packets_of(data: &[u8], streams: &[usize]) -> Vec<Packet> {
    read_all(&mut MatroskaPacketSource::open(&mut SliceSource::new(data), streams).expect("valid file"))
}

#[test]
fn packets_of_the_tiny_fixtures_equal_the_reference_demuxer() {
    for file in ["h264_aac.mkv", "mkv_multi.mkv", "vp9_opus.webm"] {
        let data = std::fs::read(fixtures().join(file)).expect("fixture");
        let golden = parse_json(
            &std::fs::read_to_string(repo().join(format!("corpus/golden/fixtures-mkv-packets/{file}.json")))
                .expect("golden"),
        )
        .expect("json");
        let want: Vec<(usize, i64, u32, u32, bool, u64)> = golden
            .get("packets")
            .arr()
            .iter()
            .map(|p| {
                (
                    p.get("stream_index").num().expect("stream") as usize,
                    p.get("pts").num().expect("pts") as i64,
                    p.get("duration").num().expect("duration") as u32,
                    p.get("size").str().expect("size").parse().expect("number"),
                    p.get("flags").str().is_some_and(|f| f.starts_with('K')),
                    p.get("pos").str().expect("pos").parse().expect("number"),
                )
            })
            .collect();
        let got: Vec<_> = packets_of(&data, &[])
            .iter()
            .map(|p| {
                (
                    p.stream,
                    p.pts.expect("pts"),
                    p.duration,
                    p.data.size,
                    p.keyframe,
                    // ffprobe's `pos` is the start of the block (track number, time offset, flags: 4 bytes).
                    p.data.offset - 4,
                )
            })
            .collect();
        // The reference lists packets in file order; the source sorts by time. Compare as sets per stream, in order.
        for stream in 0..4 {
            let pick = |rows: &[(usize, i64, u32, u32, bool, u64)]| {
                rows.iter().copied().filter(|r| r.0 == stream).collect::<Vec<_>>()
            };
            let (ours, theirs) = (pick(&got), pick(&want));
            assert_eq!(ours.len(), theirs.len(), "{file}: stream {stream} count");
            for (a, b) in ours.iter().zip(&theirs) {
                // Audio frames have no duration in the file (no DefaultDuration, no BlockDuration): the reference fills in
                // the frame length from the codec, the source says 0 and the muxer takes the next decode time.
                let duration_ok = a.2 == b.2 || (a.2 == 0 && (stream == 1 || stream == 2));
                assert!(
                    duration_ok && (a.0, a.1, a.3, a.4, a.5) == (b.0, b.1, b.3, b.4, b.5),
                    "{file}: stream {stream}: {a:?} vs {b:?}"
                );
            }
        }
        assert_eq!(got.len(), want.len(), "{file}");
    }
}

#[test]
fn dts_is_the_pts_and_the_order_is_by_time() {
    let data = std::fs::read(fixtures().join("mkv_multi.mkv")).expect("fixture");
    let packets = packets_of(&data, &[]);
    assert!(packets.iter().all(|p| p.pts == Some(p.dts)));
    assert!(packets.windows(2).all(|w| w[0].dts <= w[1].dts));
    // The AAC codec delay (128 ms) puts the first audio packets before zero.
    assert_eq!(packets[0].dts, -128);
}

#[test]
fn only_the_mapped_streams_are_read_and_a_missing_one_is_unsupported() {
    let data = std::fs::read(fixtures().join("mkv_multi.mkv")).expect("fixture");
    let packets = packets_of(&data, &[0]);
    assert!(!packets.is_empty() && packets.iter().all(|p| p.stream == 0));
    assert!(matches!(
        MatroskaPacketSource::open(&mut SliceSource::new(&data), &[9]),
        Err(Error::Unsupported(_))
    ));
}

// --- hand-built files ---------------------------------------------------------------------------------------------

fn el(id: &[u8], payload: &[u8]) -> Vec<u8> {
    let mut out = id.to_vec();
    out.extend_from_slice(&[
        0x10 | (payload.len() >> 24) as u8,
        (payload.len() >> 16) as u8,
        (payload.len() >> 8) as u8,
        payload.len() as u8,
    ]);
    out.extend_from_slice(payload);
    out
}

fn uint(id: &[u8], value: u8) -> Vec<u8> {
    el(id, &[value])
}

fn track(number: u8, kind: u8, extra: &[Vec<u8>]) -> Vec<u8> {
    let mut body = [
        uint(&[0xD7], number),
        uint(&[0x83], kind),
        el(&[0x86], if kind == 2 { b"A_AAC" } else { b"S_TEXT/UTF8" }),
    ]
    .concat();
    body.extend(extra.concat());
    if kind == 2 {
        body.extend(el(&[0xE1], &[]));
    }
    el(&[0xAE], &body)
}

/// A file with the given tracks and cluster bytes, in a Segment of known or unknown size.
fn file(tracks: &[Vec<u8>], clusters: &[Vec<u8>], unknown_cluster_sizes: bool) -> Vec<u8> {
    let ebml = el(&[0x1A, 0x45, 0xDF, 0xA3], &el(&[0x42, 0x82], b"matroska"));
    let tracks = el(&[0x16, 0x54, 0xAE, 0x6B], &tracks.concat());
    let clusters: Vec<u8> = clusters
        .iter()
        .flat_map(|c| {
            if unknown_cluster_sizes {
                // Re-wrap the payload of `c` (an element with a 4-byte size field) with the unknown size 0xFF.
                let mut v = vec![0x1F, 0x43, 0xB6, 0x75, 0xFF];
                v.extend_from_slice(&c[8..]);
                v
            } else {
                c.clone()
            }
        })
        .collect();
    let segment = [tracks, clusters].concat();
    [ebml, el(&[0x18, 0x53, 0x80, 0x67], &segment)].concat()
}

fn cluster(time: u16, blocks: &[Vec<u8>]) -> Vec<u8> {
    el(
        &[0x1F, 0x43, 0xB6, 0x75],
        &[el(&[0xE7], &time.to_be_bytes()), blocks.concat()].concat(),
    )
}

/// A SimpleBlock for `track` at relative time `offset` with `flags` and `payload`.
fn simple_block(track: u8, offset: i16, flags: u8, payload: &[u8]) -> Vec<u8> {
    let mut body = vec![0x80 | track];
    body.extend_from_slice(&offset.to_be_bytes());
    body.push(flags);
    body.extend_from_slice(payload);
    el(&[0xA3], &body)
}

#[test]
fn xiph_fixed_and_ebml_lacing_split_into_frames_that_share_the_duration() {
    let default_duration = uint_wide(&[0x23, 0xE3, 0x83], 30_000_000); // 30 ms per frame
    let tracks = [track(1, 2, &[default_duration])];
    // Xiph: 3 frames of 2, 255 + 4 = 259 and 1 bytes (the last size is what remains).
    let mut xiph = vec![2, 2, 0xFF, 4];
    xiph.extend(vec![0xAA; 2 + 259 + 1]);
    // Fixed: 4 frames of 3 bytes.
    let mut fixed = vec![3];
    fixed.extend(vec![0xBB; 12]);
    // EBML: 3 frames of 5, 7 (delta +2 as a 1-byte signed vint 0xBF + 2 = 0xC1), and the rest 4.
    let mut ebml = vec![2, 0x85, 0xC1];
    ebml.extend(vec![0xCC; 5 + 7 + 4]);
    let data = file(
        &tracks,
        &[cluster(
            10,
            &[
                simple_block(1, 0, 0x80 | 0x02, &xiph),
                simple_block(1, 100, 0x80 | 0x04, &fixed),
                simple_block(1, 200, 0x80 | 0x06, &ebml),
            ],
        )],
        false,
    );
    let packets = packets_of(&data, &[]);
    let sizes: Vec<u32> = packets.iter().map(|p| p.data.size).collect();
    assert_eq!(sizes, [2, 259, 1, 3, 3, 3, 3, 5, 7, 4]);
    let times: Vec<Option<i64>> = packets.iter().map(|p| p.pts).collect();
    assert_eq!(
        times,
        [
            Some(10),
            Some(40),
            Some(70),
            Some(110),
            Some(140),
            Some(170),
            Some(200),
            Some(210),
            Some(240),
            Some(270)
        ]
    );
    // Durations: 3 laces share 90 ms (30 each); 4 laces share 120 ms (30 each).
    assert!(packets.iter().all(|p| p.duration == 30));
    // The frame bytes are where the byte ranges say.
    for p in &packets {
        let b = data[p.data.offset as usize];
        assert!(matches!(b, 0xAA | 0xBB | 0xCC));
    }
    // Offsets of a laced block advance by the frame sizes.
    assert_eq!(packets[1].data.offset, packets[0].data.offset + 2);
}

/// the cluster-by-cluster stream gives the packets of the whole-file reader in file order: laced blocks, a
/// subtitle track, a cluster without a timestamp (its block takes the previous packet's `dts`, also across the cluster
/// boundary), with known and unknown cluster sizes.
#[test]
fn packet_stream_equals_the_whole_file_reader_in_file_order() {
    let default_duration = uint_wide(&[0x23, 0xE3, 0x83], 30_000_000);
    let tracks = [track(1, 2, &[default_duration]), track(2, 17, &[])];
    let mut xiph = vec![2, 2, 0xFF, 4];
    xiph.extend(vec![0xAA; 2 + 259 + 1]);
    let mut fixed = vec![3];
    fixed.extend(vec![0xBB; 12]);
    let mut ebml = vec![2, 0x85, 0xC1];
    ebml.extend(vec![0xCC; 5 + 7 + 4]);
    let timeless = el(&[0x1F, 0x43, 0xB6, 0x75], &simple_block(1, 5, 0x80, &[0xDD; 3]));
    let clusters = [
        cluster(
            10,
            &[
                simple_block(1, 0, 0x80 | 0x02, &xiph),
                simple_block(2, 20, 0x80, b"hi"),
                simple_block(1, 100, 0x80 | 0x04, &fixed),
            ],
        ),
        timeless,
        cluster(
            400,
            &[simple_block(1, 0, 0x80 | 0x06, &ebml), simple_block(2, 50, 0x80, b"yo")],
        ),
    ];
    for unknown in [false, true] {
        let data = file(&tracks, &clusters, unknown);
        for streams in [&[][..], &[0][..]] {
            let mut whole = packets_of(&data, streams);
            whole.sort_by_key(|p| p.data.offset);
            let probed = probe_detailed(&mut SliceSource::new(&data)).expect("valid file");
            let source = Box::new(ReaderSource::new(Cursor::new(data.clone())).expect("in memory"));
            let mut stream = MatroskaPacketStream::open(source, &probed, streams).expect("valid file");
            let mut streamed = Vec::new();
            while let Some(p) = stream.next_packet().expect("valid file") {
                streamed.push(p);
            }
            assert!(whole.len() >= 10, "{} packets", whole.len());
            assert_eq!(streamed, whole, "unknown sizes {unknown}, streams {streams:?}");
        }
    }
}

fn uint_wide(id: &[u8], value: u64) -> Vec<u8> {
    el(id, &value.to_be_bytes())
}

#[test]
fn bad_lace_tables_are_malformed() {
    let tracks = [track(1, 2, &[])];
    // Xiph sizes larger than the block.
    let data = file(
        &tracks,
        &[cluster(0, &[simple_block(1, 0, 0x02, &[1, 200, 1, 2])])],
        false,
    );
    assert!(matches!(
        MatroskaPacketSource::open(&mut SliceSource::new(&data), &[]),
        Err(Error::Malformed(_))
    ));
    // Fixed-size lacing that does not divide.
    let data = file(
        &tracks,
        &[cluster(0, &[simple_block(1, 0, 0x04, &[2, 1, 2, 3, 4])])],
        false,
    );
    assert!(matches!(
        MatroskaPacketSource::open(&mut SliceSource::new(&data), &[]),
        Err(Error::Malformed(_))
    ));
    // Track number 0.
    let mut block = simple_block(1, 0, 0, &[1, 2, 3]);
    block[5] = 0x80;
    let data = file(&tracks, &[cluster(0, &[block])], false);
    assert!(matches!(
        MatroskaPacketSource::open(&mut SliceSource::new(&data), &[]),
        Err(Error::Malformed(_))
    ));
}

#[test]
fn unknown_size_clusters_end_at_the_next_cluster() {
    let tracks = [track(1, 2, &[uint_wide(&[0x23, 0xE3, 0x83], 20_000_000)])];
    let clusters = [
        cluster(0, &[simple_block(1, 0, 0x80, &[1]), simple_block(1, 20, 0x80, &[2])]),
        cluster(1000, &[simple_block(1, 0, 0x80, &[3])]),
    ];
    let data = file(&tracks, &clusters, true);
    let packets = packets_of(&data, &[]);
    assert_eq!(
        packets.iter().map(|p| p.pts).collect::<Vec<_>>(),
        [Some(0), Some(20), Some(1000)]
    );
    assert!(packets.iter().all(|p| p.keyframe && p.duration == 20));
}

#[test]
fn block_groups_take_duration_and_key_from_their_children() {
    let tracks = [track(1, 17, &[])];
    // A Block (no key flag in a Block) with BlockDuration 500 and no ReferenceBlock: a key frame; one with a ReferenceBlock: not.
    let block = |reference: bool, offset: i16| {
        let mut inner = el(&[0xA1], &[&[0x81][..], &offset.to_be_bytes(), &[0], b"hi"].concat());
        inner.extend(uint_wide(&[0x9B], 500));
        if reference {
            inner.extend(el(&[0xFB], &[0xFF]));
        }
        el(&[0xA0], &inner)
    };
    let data = file(&tracks, &[cluster(100, &[block(false, 0), block(true, 600)])], false);
    let packets = packets_of(&data, &[]);
    assert_eq!(
        packets
            .iter()
            .map(|p| (p.pts, p.duration, p.keyframe))
            .collect::<Vec<_>>(),
        [(Some(100), 500, true), (Some(700), 500, false)]
    );
}

#[test]
fn overlapping_subtitles_are_not_key_frames() {
    let tracks = [track(1, 17, &[])];
    let block = |offset: i16| {
        let mut inner = el(&[0xA1], &[&[0x81][..], &offset.to_be_bytes(), &[0], b"x"].concat());
        inner.extend(uint_wide(&[0x9B], 1000));
        el(&[0xA0], &inner)
    };
    let data = file(&tracks, &[cluster(0, &[block(0), block(500), block(1500)])], false);
    let keys: Vec<bool> = packets_of(&data, &[]).iter().map(|p| p.keyframe).collect();
    assert_eq!(keys, [true, false, true]);
}

#[test]
fn codec_delay_is_taken_off_the_timestamps() {
    let delay = uint_wide(&[0x56, 0xAA], 6_500_000); // 6.5 ms: rounds to 7 ticks
    let tracks = [track(1, 2, &[delay])];
    let data = file(
        &tracks,
        &[cluster(
            0,
            &[simple_block(1, 0, 0x80, &[1]), simple_block(1, 20, 0x80, &[2])],
        )],
        false,
    );
    assert_eq!(
        packets_of(&data, &[]).iter().map(|p| p.pts).collect::<Vec<_>>(),
        [Some(-7), Some(13)]
    );
}

#[test]
fn blocks_of_unknown_tracks_are_skipped() {
    let tracks = [track(1, 2, &[])];
    let data = file(
        &tracks,
        &[cluster(
            0,
            &[simple_block(7, 0, 0x80, &[1]), simple_block(1, 0, 0x80, &[2])],
        )],
        false,
    );
    assert_eq!(packets_of(&data, &[]).len(), 1);
}

#[test]
fn hostile_input_is_an_error_or_a_source_and_never_panics() {
    for file in ["h264_aac.mkv", "mkv_multi.mkv", "vp9_opus.webm"] {
        let data = std::fs::read(fixtures().join(file)).expect("fixture");
        for length in 0..data.len() {
            match MatroskaPacketSource::open(&mut SliceSource::new(&data[..length]), &[]) {
                Ok(_) | Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
                Err(Error::Io(e)) => panic!("{file} cut {length}: {e}"),
            }
        }
        for at in (0..data.len()).step_by(3) {
            for value in [0x00, 0xFF, 0x7F] {
                let mut copy = data.clone();
                copy[at] = value;
                match MatroskaPacketSource::open(&mut SliceSource::new(&copy), &[]) {
                    Ok(mut s) => drop(read_all(&mut s)),
                    Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
                    Err(Error::Io(e)) => panic!("{file} at {at}: {e}"),
                }
            }
        }
    }
}
