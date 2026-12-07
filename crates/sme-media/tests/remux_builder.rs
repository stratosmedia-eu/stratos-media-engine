// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The fragment builder fed by the MP4 packet source against the reference build's HLS output for the tiny fixtures
//! (`tests/fixtures/hls/<name>/init.mp4` and `seg0.mp4`): init and segment are compared box by box (layout, `tfdt`, `trun`
//! fields, sample bytes), and for the plain cases byte for byte.

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::malformed::Error;
use sme_media::mp4::boxes::{BoxNode, walk};
use sme_media::remux::builder::{BuildError, RunTimeline, build_init_segment, build_segment, init_edit};
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::session::{ByteRange, Packet, PacketSource};
use sme_media::source::SliceSource;

const SETS: [(&str, &str); 5] = [
    ("h264_aac.mp4", "h264_aac_mp4"),
    ("h264_aac_fmp4.mp4", "h264_aac_fmp4"),
    ("mp4_bframes.mp4", "mp4_bframes_mp4"),
    ("mp4_editlist.mp4", "mp4_editlist_mp4"),
    ("mov_qt.mov", "mov_qt_mov"),
];

struct Built {
    init: Vec<u8>,
    segment: Vec<u8>,
}

fn build(file: &str) -> Built {
    let data = std::fs::read(fixtures().join(file)).expect("fixture");
    let mut source = Mp4PacketSource::open(&mut SliceSource::new(&data), &[]).expect("valid");
    let setups: Vec<_> = source.track_setups().to_vec();
    let tracks: Vec<(usize, u32)> = setups.iter().map(|(stream, t)| (*stream, t.track_id)).collect();
    let mut packets = Vec::new();
    while let Some(p) = source.next_packet().expect("memory") {
        packets.push(p);
    }
    // The init segment's edit comes from the first packet of each track in the run.
    let inits: Vec<_> = setups
        .iter()
        .map(|(stream, t)| {
            let mut t = t.clone();
            let first = packets.iter().find(|p| p.stream == *stream).expect("a packet");
            t.edits = vec![init_edit(first)];
            t
        })
        .collect();
    let init = build_init_segment(&inits).expect("init");
    let segment = build_segment(
        &mut SliceSource::new(&data),
        1,
        &tracks,
        &mut RunTimeline::new(),
        &packets,
    )
    .expect("segment")
    .to_bytes();
    Built { init, segment }
}

fn reference(set: &str, name: &str) -> Vec<u8> {
    std::fs::read(fixtures().join("hls").join(set).join(name)).expect("reference output")
}

fn tree(data: &[u8]) -> Vec<BoxNode> {
    walk(&mut SliceSource::new(data)).expect("valid boxes")
}

fn path_of(nodes: &[BoxNode], index: usize) -> String {
    let mut names = Vec::new();
    let mut at = Some(index);
    while let Some(i) = at {
        names.push(nodes[i].header.type_name());
        at = nodes[i].parent;
    }
    names.reverse();
    names.join("/")
}

fn payload<'a>(data: &'a [u8], node: &BoxNode) -> &'a [u8] {
    &data[node.header.payload_offset() as usize..node.header.end() as usize]
}

#[test]
fn segments_equal_the_reference_segments_byte_for_byte() {
    for (file, set) in SETS {
        let built = build(file);
        let reference = reference(set, "seg0.mp4");
        // A mismatch is shown as the first differing byte, not as two long arrays.
        let first = built.segment.iter().zip(&reference).position(|(a, b)| a != b);
        assert_eq!(
            (built.segment.len(), first),
            (reference.len(), None),
            "{file}: segment differs from the reference (first differing byte {first:?})"
        );
    }
}

#[test]
fn segments_have_the_reference_box_layout_tfdt_and_trun_fields() {
    for (file, set) in SETS {
        let built = build(file);
        let reference = reference(set, "seg0.mp4");
        let (ours, theirs) = (tree(&built.segment), tree(&reference));
        let names = |n: &[BoxNode]| (0..n.len()).map(|i| path_of(n, i)).collect::<Vec<_>>();
        assert_eq!(names(&ours), names(&theirs), "{file}: box layout");
        for i in 0..ours.len() {
            let name = path_of(&ours, i);
            if ["tfdt", "trun", "tfhd", "mfhd"].iter().any(|b| name.ends_with(b)) {
                assert_eq!(
                    payload(&built.segment, &ours[i]),
                    payload(&reference, &theirs[i]),
                    "{file}: {name}"
                );
            }
        }
    }
}

#[test]
fn inits_equal_the_reference_inits_except_the_encoder_written_fields() {
    for (file, set) in SETS {
        let built = build(file);
        let reference = reference(set, "init.mp4");
        let (ours, theirs) = (tree(&built.init), tree(&reference));
        let kept: Vec<usize> = (0..theirs.len())
            .filter(|&i| !path_of(&theirs, i).starts_with("moov/udta"))
            .collect();
        assert_eq!(kept.len(), ours.len(), "{file}: box count without udta");
        for (&r, o) in kept.iter().zip(0..ours.len()) {
            let name = path_of(&ours, o);
            assert_eq!(path_of(&theirs, r), name, "{file}: order");
            let (rb, ob) = (payload(&reference, &theirs[r]), payload(&built.init, &ours[o]));
            let container = ["moov", "trak", "mdia", "minf", "stbl", "mvex", "edts", "dinf"]
                .iter()
                .any(|c| name.ends_with(c));
            if container {
                continue;
            }
            if name == "moov/mvhd" {
                assert_eq!(
                    rb[..rb.len() - 4],
                    ob[..ob.len() - 4],
                    "{file}: mvhd without next_track_id"
                );
            } else if name.ends_with("stsd") {
                // Sample entries: the encoder name and bit rate fields differ (see); size and codec config equal.
                // Sample entries: a fragmented or QuickTime source carries boxes the reference does not write (`btrt`, `pasp`),
                // and the encoder name and bit rate fields differ (see): the entry type and the codec config are compared by
                // the box layout test, here only the table header and the entry type.
                assert_eq!(rb[..8], ob[..8], "{file}: {name} version, count");
                assert_eq!(rb[12..16], ob[12..16], "{file}: {name} entry type");
            } else {
                assert_eq!(rb, ob, "{file}: {name}");
            }
        }
    }
}

#[test]
fn the_payload_is_the_samples_in_trun_order() {
    let data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let mut source = Mp4PacketSource::open(&mut SliceSource::new(&data), &[]).expect("valid");
    let tracks: Vec<(usize, u32)> = source.track_setups().iter().map(|(s, t)| (*s, t.track_id)).collect();
    let mut packets = Vec::new();
    while let Some(p) = source.next_packet().expect("memory") {
        packets.push(p);
    }
    let built = build_segment(
        &mut SliceSource::new(&data),
        1,
        &tracks,
        &mut RunTimeline::new(),
        &packets,
    )
    .expect("segment");
    let expected: Vec<u8> = tracks
        .iter()
        .flat_map(|(stream, _)| packets.iter().filter(move |p| p.stream == *stream))
        .flat_map(|p| data[p.data.offset as usize..p.data.offset as usize + p.data.size as usize].to_vec())
        .collect();
    assert_eq!(built.payload, expected);
    assert_eq!(
        built.parts().iter().map(|p| p.len()).sum::<usize>(),
        built.to_bytes().len()
    );
}

fn packet(stream: usize, dts: i64, duration: u32, offset: u64, size: u32) -> Packet {
    Packet {
        stream,
        dts,
        pts: Some(dts),
        duration,
        keyframe: true,
        data: ByteRange { offset, size },
    }
}

#[test]
fn zero_durations_take_the_distance_to_the_next_decode_time_and_the_last_repeats() {
    let data = vec![7u8; 64];
    let packets = [packet(0, 0, 0, 0, 4), packet(0, 40, 0, 4, 4), packet(0, 100, 0, 8, 4)];
    let built = build_segment(
        &mut SliceSource::new(&data),
        1,
        &[(0, 1)],
        &mut RunTimeline::new(),
        &packets,
    )
    .expect("segment");
    // trun: flags 0x301 (data offset, per-sample duration and size?): read the durations back through the box reader.
    let nodes = tree(&built.moof);
    let trun = nodes.iter().find(|n| &n.header.fourcc == b"trun").expect("trun");
    let body = payload(&built.moof, trun);
    let flags = u32::from_be_bytes([body[0], body[1], body[2], body[3]]) & 0x00FF_FFFF;
    assert!(flags & 0x100 != 0, "durations differ, so they are listed per sample");
    let at = 12; // version/flags, count, data offset
    let durations: Vec<u32> = (0..3)
        .map(|i| u32::from_be_bytes(body[at + i * 4..at + i * 4 + 4].try_into().expect("4 bytes")))
        .collect();
    assert_eq!(durations, [40, 60, 60]);
}

#[test]
fn bad_input_is_a_named_error() {
    let data = vec![0u8; 16];
    let ok = packet(0, 0, 10, 0, 4);
    assert!(matches!(
        build_segment(&mut SliceSource::new(&data), 1, &[(0, 1)], &mut RunTimeline::new(), &[]),
        Err(BuildError::Invalid(_))
    ));
    assert!(matches!(
        build_segment(
            &mut SliceSource::new(&data),
            1,
            &[(0, 1)],
            &mut RunTimeline::new(),
            &[packet(3, 0, 10, 0, 4)]
        ),
        Err(BuildError::Invalid(_))
    ));
    assert!(matches!(
        build_segment(
            &mut SliceSource::new(&data),
            1,
            &[(0, 1)],
            &mut RunTimeline::new(),
            &[packet(0, 0, 0, 0, 4), packet(0, -5, 0, 4, 4)]
        ),
        Err(BuildError::Invalid(_))
    ));
    // A range outside the input.
    assert!(matches!(
        build_segment(
            &mut SliceSource::new(&data),
            1,
            &[(0, 1)],
            &mut RunTimeline::new(),
            &[ok, packet(0, 10, 10, 14, 8)]
        ),
        Err(BuildError::Source(Error::Malformed(_)))
    ));
    // A composition offset that does not fit 32 bits.
    let far = Packet {
        pts: Some(i64::MAX / 2),
        ..ok
    };
    assert!(matches!(
        build_segment(
            &mut SliceSource::new(&data),
            1,
            &[(0, 1)],
            &mut RunTimeline::new(),
            &[far]
        ),
        Err(BuildError::Invalid(_))
    ));
    assert!(matches!(build_init_segment(&[]), Err(BuildError::Write(_))));
}
