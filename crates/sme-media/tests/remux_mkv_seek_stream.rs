// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The streamed Matroska seek (`open_remux_owned` with `-ss`) against the whole-file seek
//! (`open_remux_with_offset`): the same init descriptions and the same packets on every Matroska/WebM fixture at every
//! seek, and a seek on a file with Cues that does not read the whole file.

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::malformed::Result;
use sme_media::matroska::probe::probe_detailed;
use sme_media::probe::StreamKind;
use sme_media::remux::mkv_remux::{open_remux_owned, open_remux_with_offset};
use sme_media::remux::session::{Packet, PacketSource};
use sme_media::source::{ByteSource, SliceSource};
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicU64, Ordering};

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

/// An in-memory input that counts the bytes read from it.
struct Counting {
    data: Vec<u8>,
    read: Arc<AtomicU64>,
}

impl ByteSource for Counting {
    fn len(&self) -> u64 {
        self.data.len() as u64
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> Result<()> {
        self.read.fetch_add(buf.len() as u64, Ordering::Relaxed);
        SliceSource::new(&self.data).read_exact_at(offset, buf)
    }
}

fn counting(data: &[u8]) -> (Box<dyn ByteSource>, Arc<AtomicU64>) {
    let read = Arc::new(AtomicU64::new(0));
    let source = Counting {
        data: data.to_vec(),
        read: Arc::clone(&read),
    };
    (Box::new(source), read)
}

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

/// The seeks compared: before the first key frame, inside the first GOPs, far, near the end and past it.
const SEEKS_US: [i64; 7] = [
    50_000,
    500_000,
    2_000_000,
    7_000_000,
    9_800_000,
    19_000_000,
    1_000_000_000,
];

#[test]
fn streamed_seek_equals_the_whole_file_seek_on_every_matroska_fixture() {
    let (mut compared, mut refused) = (0, 0);
    for path in matroska_fixtures() {
        let data = std::fs::read(&path).expect("fixture");
        let Some((video, audio)) = first_video_and_audio(&data) else {
            continue;
        };
        for seek_us in SEEKS_US {
            for offset_us in [0, -seek_us] {
                let batch =
                    open_remux_with_offset(&mut SliceSource::new(&data), video, audio, Some(seek_us), offset_us);
                let streamed = open_remux_owned(counting(&data).0, video, audio, Some(seek_us), offset_us);
                match (batch, streamed) {
                    (Ok((mut batch_packets, batch_setups)), Ok((mut streamed_packets, streamed_setups))) => {
                        let at = format!("{} -ss {seek_us} offset {offset_us}", path.display());
                        assert_eq!(batch_setups, streamed_setups, "{at}: setups");
                        assert_eq!(
                            drain(&mut batch_packets),
                            drain(streamed_packets.as_mut()),
                            "{at}: packets"
                        );
                        compared += 1;
                    }
                    (Err(_), Err(_)) => refused += 1,
                    (batch, streamed) => panic!(
                        "{} -ss {seek_us}: batch {:?}, streamed {:?}",
                        path.display(),
                        batch.err(),
                        streamed.err()
                    ),
                }
            }
        }
    }
    assert!(compared >= 100, "compared {compared}, refused {refused}");
}

#[test]
fn streamed_seek_with_cues_reads_less_than_the_file() {
    // `h264_aac_gop.mkv`: the reference muxer's Cues at the end, a key frame every GOP.
    let data = std::fs::read(fixtures().join("h264_aac_gop.mkv")).expect("fixture");
    assert!(
        data.windows(4).any(|w| w == [0x1C, 0x53, 0xBB, 0x6B]),
        "the fixture has Cues"
    );
    let (video, audio) = first_video_and_audio(&data).expect("video and audio");
    let (source, read) = counting(&data);
    let (_packets, _) = open_remux_owned(source, video, audio, Some(1_000_000_000), 0).expect("served");
    let opened = read.load(Ordering::Relaxed);
    // The probe and the Cues are read, then the last cue's cluster; not every cluster.
    assert!(
        opened < data.len() as u64 / 2,
        "read {opened} of {} bytes before the first packet",
        data.len()
    );
}

#[test]
fn streamed_seek_without_cues_reads_from_the_start_up_to_the_target_only() {
    // `h264_aac_gop_nocues.mkv`: no Cues; FFmpeg's index then holds the key blocks the demuxer has parsed, and a seek
    // reads clusters from the start until a key frame after the target, not the whole file.
    let data = std::fs::read(fixtures().join("h264_aac_gop_nocues.mkv")).expect("fixture");
    assert!(
        !data.windows(4).any(|w| w == [0x1C, 0x53, 0xBB, 0x6B]),
        "the fixture has no Cues"
    );
    let (video, audio) = first_video_and_audio(&data).expect("video and audio");
    let (source, read) = counting(&data);
    let (mut packets, _) = open_remux_owned(source, video, audio, Some(500_000), 0).expect("served");
    let opened = read.load(Ordering::Relaxed);
    // The probe reads the file's first bytes and first packets; the whole-file path then reads every cluster on top.
    assert!(
        opened < data.len() as u64 * 3 / 4,
        "read {opened} of {} bytes before the first packet",
        data.len()
    );
    let mut batch = open_remux_with_offset(&mut SliceSource::new(&data), video, audio, Some(500_000), 0)
        .expect("served")
        .0;
    assert_eq!(drain(&mut batch), drain(packets.as_mut()));
}
