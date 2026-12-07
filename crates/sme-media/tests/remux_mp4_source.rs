// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The MP4/MOV packet source against the packet lists of the reference demuxer
//! (`corpus/golden/fixtures-hls/<name>/packets.json`, which equal `ffprobe -show_packets` of the source for these files)
//! for every MP4, fragmented MP4 and MOV fixture, the 3 s synthetic file, and hostile input.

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

use json::{Json, parse_json};
use paths::fixtures;
use sme_media::malformed::Error;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::session::{Packet, PacketSource};
use sme_media::source::{ReaderSource, SliceSource};
use std::fs::File;
use std::path::{Path, PathBuf};

type Row = (usize, i64, i64, u32, u32, bool);

fn repo() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")
}

fn packets_of(source: &mut Mp4PacketSource) -> Vec<Packet> {
    let mut out = Vec::new();
    while let Some(p) = source.next_packet().expect("no error from memory") {
        out.push(p);
    }
    out
}

fn open_path(path: &Path) -> Mp4PacketSource {
    Mp4PacketSource::open(
        &mut ReaderSource::new(File::open(path).expect("file exists")).expect("length"),
        &[],
    )
    .expect("valid file")
}

fn rows(packets: &[Packet]) -> Vec<Row> {
    packets
        .iter()
        .map(|p| {
            (
                p.stream,
                p.dts,
                p.pts.expect("MP4 gives a pts"),
                p.duration,
                p.data.size,
                p.keyframe,
            )
        })
        .collect()
}

fn golden(path: &Path) -> Vec<Row> {
    let json: Json = parse_json(&std::fs::read_to_string(path).expect("golden")).expect("json");
    json.get("packets")
        .arr()
        .iter()
        .map(|p| {
            (
                p.get("stream_index").num().expect("stream") as usize,
                p.get("dts").num().expect("dts") as i64,
                p.get("pts").num().expect("pts") as i64,
                p.get("duration").num().expect("duration") as u32,
                p.get("size").str().expect("size").parse().expect("number"),
                p.get("flags").str().is_some_and(|f| f.starts_with('K')),
            )
        })
        .collect()
}

/// The packets of one stream, in order.
fn stream(rows: &[Row], index: usize) -> Vec<Row> {
    rows.iter().copied().filter(|r| r.0 == index).collect()
}

#[test]
fn packets_of_every_mp4_and_mov_fixture_equal_the_reference_packet_lists() {
    for (file, golden_dir) in [
        ("h264_aac.mp4", "h264_aac_mp4"),
        ("h264_aac_fmp4.mp4", "h264_aac_fmp4"),
        ("mp4_bframes.mp4", "mp4_bframes_mp4"),
        ("mp4_editlist.mp4", "mp4_editlist_mp4"),
        ("mov_qt.mov", "mov_qt_mov"),
    ] {
        let mut source = open_path(&fixtures().join(file));
        let got = rows(&packets_of(&mut source));
        let want = golden(&repo().join(format!("corpus/golden/fixtures-hls/{golden_dir}/packets.json")));
        assert_eq!(got.len(), want.len(), "{file}: packet count");
        for index in 0..2 {
            assert_eq!(stream(&got, index), stream(&want, index), "{file}: stream {index}");
        }
    }
}

#[test]
fn packets_come_in_decode_time_order_across_tracks() {
    for file in [
        "h264_aac.mp4",
        "mp4_bframes.mp4",
        "mp4_editlist.mp4",
        "h264_aac_fmp4.mp4",
    ] {
        let mut source = open_path(&fixtures().join(file));
        let scales: Vec<u64> = source.time_bases().iter().map(|r| r.den).collect();
        let packets = packets_of(&mut source);
        for pair in packets.windows(2) {
            let (a, b) = (&pair[0], &pair[1]);
            let left = i128::from(a.dts) * i128::from(scales[b.stream]);
            let right = i128::from(b.dts) * i128::from(scales[a.stream]);
            assert!(left <= right, "{file}: {a:?} before {b:?}");
        }
    }
}

#[test]
fn time_bases_are_the_media_time_scales_and_streams_are_the_track_order() {
    let source = open_path(&fixtures().join("h264_aac.mp4"));
    let bases: Vec<String> = source.time_bases().iter().map(ToString::to_string).collect();
    assert_eq!(bases, ["1/10240", "1/8000"]);
}

#[test]
fn only_the_mapped_streams_are_read() {
    let data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let mut audio = Mp4PacketSource::open(&mut SliceSource::new(&data), &[1]).expect("valid");
    let packets = packets_of(&mut audio);
    assert_eq!(packets.len(), 3);
    assert!(packets.iter().all(|p| p.stream == 1));
    assert!(matches!(
        Mp4PacketSource::open(&mut SliceSource::new(&data), &[2]),
        Err(Error::Unsupported(_))
    ));
}

#[test]
fn byte_ranges_name_the_sample_bytes_in_the_file() {
    let data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let mut source = Mp4PacketSource::open(&mut SliceSource::new(&data), &[]).expect("valid");
    let packets = packets_of(&mut source);
    for p in &packets {
        let end = p.data.offset + u64::from(p.data.size);
        assert!(end <= data.len() as u64);
    }
    // The first video sample is an H.264 access unit in length-prefixed form (avcC, 4-byte lengths).
    let first = packets.iter().find(|p| p.stream == 0).expect("video");
    let at = first.data.offset as usize;
    let length = u32::from_be_bytes([data[at], data[at + 1], data[at + 2], data[at + 3]]);
    assert!(length > 0 && length <= first.data.size);
}

#[test]
fn synthetic_three_second_file_equals_the_golden_packet_list_per_stream() {
    let path = repo().join("corpus/media/synthetic/h264_aac_stereo.mp4");
    if !path.is_file() {
        eprintln!("skipped: corpus/media/synthetic/h264_aac_stereo.mp4 is not generated");
        return;
    }
    let got = rows(&packets_of(&mut open_path(&path)));
    let want = golden(&repo().join("corpus/golden/hls/h264_aac_mp4/packets.json"));
    assert_eq!(got.len(), want.len());
    for index in 0..2 {
        assert_eq!(stream(&got, index), stream(&want, index), "stream {index}");
    }
}

#[test]
fn unsupported_edit_lists_are_named_not_guessed() {
    // A rate of 2.0 in the audio track's edit list of the tiny file.
    let mut data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let at = data.windows(4).rposition(|w| w == b"elst").expect("elst");
    data[at + 20..at + 24].copy_from_slice(&0x2_0000u32.to_be_bytes());
    assert!(matches!(
        Mp4PacketSource::open(&mut SliceSource::new(&data), &[]),
        Err(Error::Unsupported(r)) if r.contains("rate")
    ));
}

#[test]
fn hostile_input_is_an_error_or_a_source_and_never_panics() {
    for file in ["h264_aac.mp4", "h264_aac_fmp4.mp4", "mov_qt.mov"] {
        let data = std::fs::read(fixtures().join(file)).expect("fixture");
        for length in 0..data.len() {
            match Mp4PacketSource::open(&mut SliceSource::new(&data[..length]), &[]) {
                Ok(_) | Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
                Err(Error::Io(e)) => panic!("{file} cut {length}: {e}"),
            }
        }
        for at in 0..data.len().min(1600) {
            for value in [0x00, 0xFF, 0x7F] {
                let mut copy = data.clone();
                copy[at] = value;
                match Mp4PacketSource::open(&mut SliceSource::new(&copy), &[]) {
                    Ok(mut s) => drop(packets_of(&mut s)),
                    Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
                    Err(Error::Io(e)) => panic!("{file} at {at}: {e}"),
                }
            }
        }
    }
    for entry in std::fs::read_dir(fixtures().join("hostile")).expect("hostile fixtures") {
        let path = entry.expect("entry").path();
        if path.extension().is_some_and(|e| e == "mp4") {
            let data = std::fs::read(&path).expect("read");
            drop(Mp4PacketSource::open(&mut SliceSource::new(&data), &[]));
        }
    }
}

/// Remux ignores the cover art stream, matching reference demuxer.
#[test]
fn remux_ignores_the_cover_stream_as_the_reference_does() {
    for fixture in ["h264_aac_covr_jpeg.mp4", "h264_aac_covr_png.mp4"] {
        let path = fixtures().join(fixture);
        let mut source = open_path(&path);
        assert_eq!(
            source.track_setups().len(),
            2,
            "{fixture}: should have exactly 2 media tracks"
        );
        let pkts = packets_of(&mut source);
        assert!(
            pkts.iter().all(|p| p.stream < 2),
            "{fixture}: no packets for cover stream"
        );
        assert!(pkts.iter().any(|p| p.stream == 0), "{fixture}: has video packets");
        assert!(pkts.iter().any(|p| p.stream == 1), "{fixture}: has audio packets");
    }
}

/// VID-06: negative composition offsets (`ctts` v1) without an edit list shift `dts` by `-dts_shift`, keep `pts` at
/// `stts_dts + composition_offset`, and subtract `dts_shift` on seek; with an edit list or when a negative offset sits
/// only in the last two `ctts` entries they return `Error::Unsupported`.
#[test]
fn negative_ctts_without_edit_list_shifts_dts_and_seek() -> sme_media::malformed::Result<()> {
    let shift_ctts = |data: &mut [u8], sub: i32| -> sme_media::malformed::Result<()> {
        let ctts_pos = data
            .windows(4)
            .position(|w| w == b"ctts")
            .ok_or(Error::Unsupported("no ctts"))?;
        let ctts_start = ctts_pos.checked_sub(4).ok_or(Error::Unsupported("bad ctts offset"))?;
        let ctts_size = u32::from_be_bytes(
            data.get(ctts_start..ctts_pos)
                .and_then(|s| <[u8; 4]>::try_from(s).ok())
                .ok_or(Error::Unsupported("bad ctts size"))?,
        ) as usize;
        let ctts_end = ctts_start
            .checked_add(ctts_size)
            .ok_or(Error::Unsupported("ctts end overflow"))?;
        if let Some(ver) = data.get_mut(ctts_pos.saturating_add(4)) {
            *ver = 1;
        }
        let mut pos = ctts_pos.saturating_add(12);
        while pos.saturating_add(8) <= ctts_end {
            let off = i32::from_be_bytes(
                data.get(pos.saturating_add(4)..pos.saturating_add(8))
                    .and_then(|s| <[u8; 4]>::try_from(s).ok())
                    .ok_or(Error::Unsupported("bad ctts entry"))?,
            );
            if let Some(slot) = data.get_mut(pos.saturating_add(4)..pos.saturating_add(8)) {
                slot.copy_from_slice(&off.wrapping_sub(sub).to_be_bytes());
            }
            pos = pos.saturating_add(8);
        }
        Ok(())
    };

    // `mp4_bframes.mp4` has 1 `ctts` entry (`i + 2 >= entries`), so a negative offset there is handed to the fallback.
    let mut single_entry = std::fs::read(fixtures().join("mp4_bframes.mp4"))?;
    shift_ctts(&mut single_entry, 2048)?;
    assert!(matches!(
        Mp4PacketSource::open(&mut SliceSource::new(&single_entry), &[0]),
        Err(Error::Unsupported(r)) if r.contains("last two ctts entries")
    ));

    // `h264_bpyramid_aac.mp4` has an edit list and 10 `ctts` entries; shifting its offsets negative returns Unsupported.
    let mut with_elst = std::fs::read(fixtures().join("h264_bpyramid_aac.mp4"))?;
    shift_ctts(&mut with_elst, 2048)?;
    assert!(matches!(
        Mp4PacketSource::open(&mut SliceSource::new(&with_elst), &[0]),
        Err(Error::Unsupported(r)) if r.contains("negative composition offsets")
    ));

    // `h264_aac_gop_noel.mp4` has no edit list on the video track and 21 `ctts` entries with offsets in `{1024, 2048,
    // 3072, 4096}` (first entry `(1, 2048)`, second `(1, 4096)`, third `(2, 1024)`). Subtracting 2048 gives offsets in
    // `{-1024, 0, 1024, 2048}` (`dts_shift = 1024`, first offset `0`), as `-use_editlist 0 -movflags +negative_cts_offsets`
    // writes it.
    let mut noel = std::fs::read(fixtures().join("h264_aac_gop_noel.mp4"))?;
    shift_ctts(&mut noel, 2048)?;
    let mut source = Mp4PacketSource::open(&mut SliceSource::new(&noel), &[0])?;
    let first = source.next_packet()?.ok_or(Error::Unsupported("no first packet"))?;
    assert_eq!((first.dts, first.pts), (-1024, Some(0)));
    let second = source.next_packet()?.ok_or(Error::Unsupported("no second packet"))?;
    assert_eq!((second.dts, second.pts), (0, Some(3072)));

    // Seek to 1.0 s (`1_000_000` us at timescale `10240` is `10240` ticks): `mov_seek_stream` subtracts `dts_shift = 1024`
    // (`wanted = 9216`), landing on the keyframe at `dts = 9216`, `pts = 10240`.
    let mut seeked = Mp4PacketSource::open(&mut SliceSource::new(&noel), &[0])?;
    seeked.seek(0, 1_000_000)?;
    let seek_first = seeked
        .next_packet()?
        .ok_or(Error::Unsupported("no packet after seek"))?;
    assert_eq!(
        (seek_first.dts, seek_first.pts, seek_first.keyframe),
        (9216, Some(10240), true)
    );
    Ok(())
}
