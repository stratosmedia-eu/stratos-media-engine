// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The fMP4 writers against the init and media segments the reference build writes for the tiny fixtures
//! (`tests/fixtures/hls/*/init.mp4` and `seg0.mp4`, made with the command of the README there): the writers are fed the
//! values read from the reference files and must give the same boxes, byte for byte except where noted.

use sme_media::fmp4::fragment::{Sample, TrackFragment, write_mdat_header, write_moof};
use sme_media::fmp4::init::{Edit, Handler, InitConfig, TrackInit, write_init};
use sme_media::fmp4::write_styp;
use sme_media::mp4::boxes::{BoxNode, walk};
use sme_media::source::SliceSource;
use std::path::PathBuf;

const SETS: [&str; 3] = ["h264_aac_mp4", "h264_aac_mkv", "h264_aac_fmp4"];

fn read(set: &str, name: &str) -> Vec<u8> {
    let path = PathBuf::from(env!("CARGO_MANIFEST_DIR"))
        .join("tests/fixtures/hls")
        .join(set)
        .join(name);
    std::fs::read(path).expect("fixture exists")
}

fn tree(data: &[u8]) -> Vec<BoxNode> {
    walk(&mut SliceSource::new(data)).expect("valid boxes")
}

fn path(nodes: &[BoxNode], index: usize) -> String {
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

fn be32(data: &[u8], at: usize) -> u32 {
    u32::from_be_bytes(data[at..at + 4].try_into().expect("four bytes"))
}

fn be64(data: &[u8], at: usize) -> u64 {
    u64::from_be_bytes(data[at..at + 8].try_into().expect("eight bytes"))
}

/// The values a writer needs, read from a reference `init.mp4`.
fn read_init(data: &[u8]) -> InitConfig {
    let nodes = tree(data);
    let find = |parent: usize, name: &[u8; 4]| {
        nodes
            .iter()
            .position(|n| n.parent == Some(parent) && &n.header.fourcc == name)
    };
    let ftyp = &nodes[0];
    let ftyp_payload = payload(data, ftyp);
    let moov = nodes.iter().position(|n| &n.header.fourcc == b"moov").expect("moov");
    let mvhd = payload(data, &nodes[find(moov, b"mvhd").expect("mvhd")]);
    let mut tracks = Vec::new();
    for (trak, _) in nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent == Some(moov) && &n.header.fourcc == b"trak")
    {
        let tkhd = payload(data, &nodes[find(trak, b"tkhd").expect("tkhd")]);
        let mdia = find(trak, b"mdia").expect("mdia");
        let mdhd = payload(data, &nodes[find(mdia, b"mdhd").expect("mdhd")]);
        let hdlr = payload(data, &nodes[find(mdia, b"hdlr").expect("hdlr")]);
        let stbl = {
            let minf = find(mdia, b"minf").expect("minf");
            find(minf, b"stbl").expect("stbl")
        };
        let stsd = payload(data, &nodes[find(stbl, b"stsd").expect("stsd")]);
        let packed = u16::from_be_bytes([mdhd[20], mdhd[21]]);
        let edits = find(trak, b"edts")
            .and_then(|edts| find(edts, b"elst"))
            .map(|elst| {
                let p = payload(data, &nodes[elst]);
                assert_eq!(p[0], 0, "version 0 in the reference");
                (0..be32(p, 4) as usize)
                    .map(|i| Edit {
                        segment_duration: u64::from(be32(p, 8 + i * 12)),
                        media_time: i64::from(be32(p, 12 + i * 12) as i32),
                        media_rate: be32(p, 16 + i * 12),
                    })
                    .collect()
            })
            .unwrap_or_default();
        tracks.push(TrackInit {
            track_id: be32(tkhd, 12),
            handler: match &hdlr[8..12] {
                b"vide" => Handler::Video,
                b"soun" => Handler::Audio,
                other => panic!("handler {other:?}"),
            },
            timescale: be32(mdhd, 12),
            duration: u64::from(be32(mdhd, 16)),
            language: [
                (packed >> 10) as u8 & 0x1F,
                (packed >> 5) as u8 & 0x1F,
                packed as u8 & 0x1F,
            ]
            .map(|v| v + 0x60),
            width: (be32(tkhd, tkhd.len() - 8) >> 16) as u16,
            height: (be32(tkhd, tkhd.len() - 4) >> 16) as u16,
            width_fraction: be32(tkhd, tkhd.len() - 8) as u16,
            sample_entry: stsd[8..].to_vec(),
            edits,
        });
    }
    InitConfig {
        major_brand: ftyp_payload[..4].try_into().expect("brand"),
        minor_version: be32(ftyp_payload, 4),
        compatible_brands: ftyp_payload[8..]
            .chunks(4)
            .map(|c| c.try_into().expect("brand"))
            .collect(),
        movie_timescale: be32(mvhd, 12),
        movie_duration: u64::from(be32(mvhd, 16)),
        tracks,
    }
}

#[test]
fn write_init_equals_the_reference_init_segment_box_by_box() {
    for set in SETS {
        let reference = read(set, "init.mp4");
        let ours = write_init(&read_init(&reference)).expect("valid config");
        let (ref_nodes, our_nodes) = (tree(&reference), tree(&ours));
        // The reference adds `udta` (the encoder tag); every other box must be present with the same bytes.
        let kept: Vec<usize> = (0..ref_nodes.len())
            .filter(|&i| !path(&ref_nodes, i).starts_with("moov/udta"))
            .collect();
        assert_eq!(kept.len(), our_nodes.len(), "{set}: box count without udta");
        for (&r, o) in kept.iter().zip(0..our_nodes.len()) {
            assert_eq!(path(&ref_nodes, r), path(&our_nodes, o), "{set}: box order");
            let name = path(&ref_nodes, r);
            let (rb, ob) = (payload(&reference, &ref_nodes[r]), payload(&ours, &our_nodes[o]));
            let container = [
                "moov",
                "moov/trak",
                "moov/trak/mdia",
                "moov/trak/mdia/minf",
                "moov/trak/mdia/minf/stbl",
                "moov/mvex",
            ]
            .contains(&name.as_str())
                || name.ends_with("edts")
                || name.ends_with("dinf");
            if container {
                continue; // sizes follow from the children, which are compared
            }
            {
                // Including `mvhd`: next_track_ID is 2 as in the reference (movenc.c `mov_write_mvhd_tag`, empty_moov).
                assert_eq!(rb, ob, "{set}: {name}");
            }
        }
    }
}

/// The samples of a track fragment from a reference `moof`.
fn read_fragments(data: &[u8]) -> (u32, Vec<TrackFragment>) {
    let nodes = tree(data);
    let moof = nodes.iter().position(|n| &n.header.fourcc == b"moof").expect("moof");
    let mfhd = nodes.iter().position(|n| &n.header.fourcc == b"mfhd").expect("mfhd");
    let sequence = be32(payload(data, &nodes[mfhd]), 4);
    let mut tracks = Vec::new();
    for (traf, _) in nodes
        .iter()
        .enumerate()
        .filter(|(_, n)| n.parent == Some(moof) && &n.header.fourcc == b"traf")
    {
        let child = |name: &[u8; 4]| {
            &nodes[nodes
                .iter()
                .position(|n| n.parent == Some(traf) && &n.header.fourcc == name)
                .expect("child")]
        };
        let tfhd = payload(data, child(b"tfhd"));
        let flags = be32(tfhd, 0) & 0x00FF_FFFF;
        assert_eq!(flags, 0x02_0038, "tfhd flags of the reference");
        let (default_duration, default_size, default_flags) = (be32(tfhd, 8), be32(tfhd, 12), be32(tfhd, 16));
        let tfdt = payload(data, child(b"tfdt"));
        assert_eq!(tfdt[0], 1);
        let trun = payload(data, child(b"trun"));
        let (version, trun_flags) = (trun[0], be32(trun, 0) & 0x00FF_FFFF);
        let count = be32(trun, 4) as usize;
        let mut at = 12; // after the data offset
        let first_flags = (trun_flags & 0x4 != 0).then(|| {
            at += 4;
            be32(trun, at - 4)
        });
        let mut samples = Vec::new();
        for i in 0..count {
            let mut take = |present: bool, default: u32| {
                if present {
                    at += 4;
                    be32(trun, at - 4)
                } else {
                    default
                }
            };
            let duration = take(trun_flags & 0x100 != 0, default_duration);
            let size = take(trun_flags & 0x200 != 0, default_size);
            let sample_flags = take(
                trun_flags & 0x400 != 0,
                if i == 0 {
                    first_flags.unwrap_or(default_flags)
                } else {
                    default_flags
                },
            );
            let composition_offset = take(trun_flags & 0x800 != 0, 0) as i32;
            assert!(version == 1 || composition_offset >= 0);
            samples.push(Sample {
                duration,
                size,
                flags: sample_flags,
                composition_offset,
            });
        }
        tracks.push(TrackFragment {
            track_id: be32(tfhd, 4),
            base_decode_time: be64(tfdt, 4) as i64,
            samples,
        });
    }
    (sequence, tracks)
}

#[test]
fn write_moof_and_mdat_header_equal_the_reference_segment_byte_for_byte() {
    for set in SETS {
        let reference = read(set, "seg0.mp4");
        let nodes = tree(&reference);
        let (sequence, tracks) = read_fragments(&reference);
        let moof = write_moof(sequence, &tracks).expect("valid fragment");
        let ref_moof = nodes
            .iter()
            .find(|n| &n.header.fourcc == b"moof")
            .expect("moof")
            .header
            .clone();
        assert_eq!(
            moof,
            &reference[ref_moof.offset as usize..ref_moof.end() as usize],
            "{set}: moof"
        );
        let payload_len: u32 = tracks.iter().flat_map(|t| &t.samples).map(|s| s.size).sum();
        let ref_mdat = nodes
            .iter()
            .find(|n| &n.header.fourcc == b"mdat")
            .expect("mdat")
            .header
            .clone();
        assert_eq!(
            write_mdat_header(payload_len).expect("fits"),
            reference[ref_mdat.offset as usize..ref_mdat.offset as usize + 8],
            "{set}: mdat header"
        );
        let styp = nodes
            .iter()
            .find(|n| &n.header.fourcc == b"styp")
            .expect("styp")
            .header
            .clone();
        assert_eq!(
            write_styp(*b"msdh", 0, &[*b"msdh", *b"msix"]).expect("fits"),
            &reference[..styp.end() as usize],
            "{set}: styp"
        );
    }
}

#[test]
fn written_boxes_round_trip_through_the_box_reader() {
    let config = read_init(&read("h264_aac_mp4", "init.mp4"));
    let init = write_init(&config).expect("valid");
    let nodes = tree(&init);
    let paths: Vec<String> = (0..nodes.len()).map(|i| path(&nodes, i)).collect();
    assert_eq!(&paths[..3], ["ftyp", "moov", "moov/mvhd"]);
    assert_eq!(paths.iter().filter(|p| *p == "moov/trak").count(), 2);
    assert_eq!(paths.iter().filter(|p| *p == "moov/mvex/trex").count(), 2);
    assert_eq!(nodes[1].header.end(), init.len() as u64, "moov ends the file");

    let tracks = vec![TrackFragment {
        track_id: 1,
        base_decode_time: 90_000,
        samples: vec![
            Sample {
                duration: 3000,
                size: 10,
                flags: 0x0200_0000,
                composition_offset: 6000,
            },
            Sample {
                duration: 3000,
                size: 7,
                flags: 0x0101_0000,
                composition_offset: -3000,
            },
        ],
    }];
    let mut segment = write_moof(7, &tracks).expect("valid");
    segment.extend_from_slice(&write_mdat_header(17).expect("fits"));
    segment.extend_from_slice(&[0xAB; 17]);
    let nodes = tree(&segment);
    assert_eq!(
        nodes.iter().map(|n| n.header.type_name()).collect::<Vec<_>>(),
        ["moof", "mfhd", "traf", "tfhd", "tfdt", "trun", "mdat"]
    );
    let (sequence, read_back) = read_fragments(&segment);
    assert_eq!((sequence, read_back), (7, tracks));
    // The data offset of the first sample is the first byte after the mdat header.
    let trun = payload(&segment, &nodes[5]);
    assert_eq!(be32(trun, 8) as u64, nodes[6].header.payload_offset());
}

#[test]
fn write_moof_negative_base_decode_time_is_twos_complement() {
    let tracks = vec![TrackFragment {
        track_id: 2,
        base_decode_time: -1024,
        samples: vec![Sample {
            duration: 1024,
            size: 5,
            flags: 0x0200_0000,
            composition_offset: 0,
        }],
    }];
    let moof = write_moof(1, &tracks).expect("valid");
    let nodes = tree(&moof);
    let tfdt = nodes.iter().find(|n| &n.header.fourcc == b"tfdt").expect("tfdt");
    assert_eq!(be64(payload(&moof, tfdt), 4), 0xFFFF_FFFF_FFFF_FC00);
}

#[test]
fn write_hostile_values_are_errors_and_never_panic() {
    let good = read_init(&read("h264_aac_mp4", "init.mp4"));
    let reason = |config: &InitConfig| write_init(config).expect_err("must fail").reason;

    let mut c = good.clone();
    c.movie_timescale = 0;
    assert!(reason(&c).contains("time scale"));
    let mut c = good.clone();
    c.tracks.clear();
    assert!(reason(&c).contains("track count"));
    let mut c = good.clone();
    c.tracks[1].track_id = c.tracks[0].track_id;
    assert!(reason(&c).contains("same ID"));
    let mut c = good.clone();
    c.tracks[0].language = *b"En\xFF";
    assert!(reason(&c).contains("language"));
    let mut c = good.clone();
    c.tracks[0].sample_entry.truncate(8);
    assert!(reason(&c).contains("sample entry"));
    let mut c = good.clone();
    c.tracks[0].duration = u64::MAX;
    assert!(reason(&c).contains("64-bit"));
    // A track ID of u32::MAX is fine now: next_track_ID is always 2 in a fragmented init segment.
    let mut c = good.clone();
    c.tracks[0].track_id = u32::MAX;
    assert!(write_init(&c).is_ok());

    let one = |size| Sample {
        duration: 1,
        size,
        flags: 0,
        composition_offset: 0,
    };
    let fragment = |samples: Vec<Sample>| {
        vec![TrackFragment {
            track_id: 1,
            base_decode_time: 0,
            samples,
        }]
    };
    assert!(write_moof(0, &[]).is_err());
    assert!(write_moof(0, &fragment(vec![])).is_err());
    assert!(write_moof(0, &fragment(vec![one(u32::MAX), one(u32::MAX)])).is_err());
    assert!(write_mdat_header(u32::MAX).is_err());
    let mut zero_id = fragment(vec![one(1)]);
    zero_id[0].track_id = 0;
    assert!(write_moof(0, &zero_id).is_err());
}
