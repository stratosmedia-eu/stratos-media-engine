// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The streaming Matroska remux (`open_remux_owned`) against the whole-file one (`open_remux_with_offset`): the
//! same init descriptions and the same packets in the same order on every Matroska/WebM fixture, and a broken cluster
//! further into the file reported by the packet stream when it gets there.

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::matroska::probe::probe_detailed;
use sme_media::probe::StreamKind;
use sme_media::remux::mkv_remux::{open_remux_owned, open_remux_with_offset};
use sme_media::remux::session::{Packet, PacketSource};
use sme_media::source::{ByteSource, ReaderSource, SliceSource};
use std::io::Cursor;
use std::path::PathBuf;

/// Every `.mkv` and `.webm` fixture, one folder deep.
fn matroska_fixtures() -> Vec<PathBuf> {
    let mut found = Vec::new();
    let mut folders = vec![fixtures()];
    while let Some(folder) = folders.pop() {
        for entry in std::fs::read_dir(&folder).expect("fixtures folder") {
            let path = entry.expect("entry").path();
            if path.is_dir() && folder == fixtures() {
                folders.push(path);
            } else if path.extension().is_some_and(|e| e == "mkv" || e == "webm") {
                found.push(path);
            }
        }
    }
    found.sort();
    found
}

fn owned(data: &[u8]) -> Box<dyn ByteSource> {
    Box::new(ReaderSource::new(Cursor::new(data.to_vec())).expect("in memory"))
}

/// The first video and the first audio stream of a file, if it has both.
fn first_video_and_audio(data: &[u8]) -> Option<(usize, usize)> {
    let probed = probe_detailed(&mut SliceSource::new(data)).ok()?;
    let index = |kind| probed.tracks.iter().position(|t| t.kind == kind);
    Some((index(StreamKind::Video)?, index(StreamKind::Audio)?))
}

fn drain(packets: &mut dyn PacketSource) -> Vec<Packet> {
    let mut out = Vec::new();
    while let Some(p) = packets
        .next_packet()
        .expect("no error in a fixture the batch path reads")
    {
        out.push(p);
    }
    out
}

#[test]
fn open_remux_owned_equals_the_whole_file_remux_on_every_matroska_fixture() {
    let (mut compared, mut refused) = (0, 0);
    for path in matroska_fixtures() {
        let data = std::fs::read(&path).expect("fixture");
        let Some((video, audio)) = first_video_and_audio(&data) else {
            continue;
        };
        for offset_us in [0, 12_500_000, -1_000_000] {
            let batch = open_remux_with_offset(&mut SliceSource::new(&data), video, audio, None, offset_us);
            let streamed = open_remux_owned(owned(&data), video, audio, None, offset_us);
            match (batch, streamed) {
                (Ok((mut batch_packets, batch_setups)), Ok((mut streamed_packets, streamed_setups))) => {
                    assert_eq!(
                        batch_setups,
                        streamed_setups,
                        "{} at {offset_us}: setups",
                        path.display()
                    );
                    assert_eq!(
                        drain(&mut batch_packets),
                        drain(streamed_packets.as_mut()),
                        "{} at {offset_us}: packets",
                        path.display()
                    );
                    compared += 1;
                }
                (Err(_), Err(_)) => refused += 1,
                (batch, streamed) => panic!(
                    "{} at {offset_us}: batch {:?}, streamed {:?}",
                    path.display(),
                    batch.err(),
                    streamed.err()
                ),
            }
        }
    }
    // Most fixtures are in the gate; a run that compares nothing proves nothing.
    assert!(compared >= 60, "compared {compared}, refused {refused}");
}

/// `h264_aac_gop.mkv` with the track number of a block in its last cluster set to 0.
fn broken_last_cluster() -> Vec<u8> {
    let mut data = std::fs::read(fixtures().join("h264_aac_gop.mkv")).expect("fixture");
    let cluster = data
        .windows(4)
        .rposition(|w| w == [0x1F, 0x43, 0xB6, 0x75])
        .expect("a cluster");
    assert!(cluster > data.len() / 2, "the last cluster lies in the second half");
    // A SimpleBlock (0xA3) with a one-byte size (0x80 | n) and track 1 (0x81).
    let block = (cluster..data.len() - 2)
        .find(|&i| data[i] == 0xA3 && data[i + 1] & 0x80 != 0 && data[i + 2] == 0x81)
        .or_else(|| {
            // Or a two-byte size (0x40 | n, n).
            (cluster..data.len() - 3).find(|&i| data[i] == 0xA3 && data[i + 1] & 0xC0 == 0x40 && data[i + 3] == 0x81)
        })
        .expect("a block in the last cluster");
    let number = if data[block + 2] == 0x81 { block + 2 } else { block + 3 };
    data[number] = 0x80;
    data
}

#[test]
fn open_remux_owned_reports_a_broken_later_cluster_from_the_packet_stream() {
    let data = broken_last_cluster();
    assert!(
        open_remux_with_offset(&mut SliceSource::new(&data), 0, 1, None, 0).is_err(),
        "the whole-file remux refuses the file before the first packet"
    );
    let (mut packets, _) = open_remux_owned(owned(&data), 0, 1, None, 0).expect("the start of the file is fine");
    let mut handed_out = 0;
    let error = loop {
        match packets.next_packet() {
            Ok(Some(_)) => handed_out += 1,
            Ok(None) => panic!("the broken block was not noticed"),
            Err(e) => break e,
        }
    };
    assert!(handed_out > 0, "packets before the broken cluster come first");
    assert!(error.to_string().contains("track number 0"), "{error}");
}

/// `h264_aac_gop.mkv` with the size field of its second-to-last cluster halved: the cluster now ends inside
/// one of its blocks, and the rest of its blocks sit at segment level.
fn short_cluster_size() -> Vec<u8> {
    let mut data = std::fs::read(fixtures().join("h264_aac_gop.mkv")).expect("fixture");
    let clusters: Vec<usize> = data
        .windows(4)
        .enumerate()
        .filter(|(_, w)| *w == [0x1F, 0x43, 0xB6, 0x75])
        .map(|(i, _)| i)
        .collect();
    let cluster = clusters[clusters.len() - 2];
    // The fixture's muxer writes cluster sizes as two-byte vints (0x40 | high, low).
    assert_eq!(data[cluster + 4] & 0xC0, 0x40, "a two-byte cluster size");
    let size = u16::from_be_bytes([data[cluster + 4] & 0x3F, data[cluster + 5]]) / 2;
    let [high, low] = size.to_be_bytes();
    data[cluster + 4] = 0x40 | high;
    data[cluster + 5] = low;
    data
}

#[test]
fn open_remux_owned_reports_a_cluster_whose_size_field_is_too_small() {
    let data = short_cluster_size();
    let (mut packets, _) = open_remux_owned(owned(&data), 0, 1, None, 0).expect("the start of the file is fine");
    let mut handed_out = 0;
    let error = loop {
        match packets.next_packet() {
            Ok(Some(_)) => handed_out += 1,
            Ok(None) => panic!("the stream ended without an error after {handed_out} packets"),
            Err(e) => break e,
        }
    };
    assert!(handed_out > 0, "packets before the short cluster come first");
    assert!(error.to_string().contains("past the end of its parent"), "{error}");
}

proptest::proptest! {
    #![proptest_config(proptest::prelude::ProptestConfig::with_cases(64))]

    /// A real file with a byte changed, read to the end through the stream: never a panic (an error or packets).
    #[test]
    fn open_remux_owned_never_panics_on_hostile_bytes(at in 0usize..3300, value in proptest::prelude::any::<u8>()) {
        let mut real = std::fs::read(fixtures().join("h264_aac.mkv")).expect("fixture");
        if let Some(byte) = real.get_mut(at) {
            *byte = value;
        }
        if let Ok((mut packets, _)) = open_remux_owned(owned(&real), 0, 1, None, 0) {
            while let Ok(Some(_)) = packets.next_packet() {}
        }
    }
}
