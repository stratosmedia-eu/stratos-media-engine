// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The MP4 input seek: `mov_seek_stream` moves the target onto the decode timeline by
//! `min_corrected_pts + dts_shift` and searches the decode times, so an open-GOP key frame (or any key frame of a file
//! without an edit list) can start the output although its presentation time is after `-ss`. The expected first video
//! packet of each case is the reference's (jellyfin-ffmpeg 8.1.3-1, Jellyfin's command with `-ss`; the sweeps over
//! 0 to 3 s in 0.05 s steps were checked).

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::session::PacketSource;
use sme_media::source::SliceSource;

/// The first video packet (pts, dts) after `-ss ss_us`.
fn first_video_after_seek(fixture: &str, ss_us: i64) -> (i64, i64) {
    let data = std::fs::read(fixtures().join(fixture)).expect("fixture");
    let mut packets = Mp4PacketSource::open(&mut SliceSource::new(&data), &[]).expect("valid");
    packets.seek(0, ss_us).expect("seek");
    while let Some(packet) = packets.next_packet().expect("packet") {
        if packet.stream == 0 {
            return (packet.pts.unwrap_or(packet.dts), packet.dts);
        }
    }
    panic!("{fixture}: no video packet after the seek");
}

#[test]
fn seek_starts_where_the_reference_starts_on_open_gop_and_edit_list_free_files() {
    // (fixture, -ss in µs, the reference's first video packet in 1/10240 s)
    let cases = [
        // Open GOP with an edit list: the third key frame (pts 2.0 s, dts 1.5 s) starts the output from 1.70 s on.
        ("h264_aac_open_gop_el.mp4", 1_650_000, (10240, 8192)),
        ("h264_aac_open_gop_el.mp4", 1_700_000, (20480, 15360)),
        // No edit list: the decode time alone decides (the key frame at pts 1.2 s, dts 1.0 s, from 1.00 s on).
        ("h264_aac_open_gop_noel.mp4", 950_000, (2048, 0)),
        ("h264_aac_open_gop_noel.mp4", 1_000_000, (12288, 10240)),
        ("h264_aac_open_gop_noel.mp4", 1_700_000, (22528, 17408)),
        ("h264_aac_gop_noel.mp4", 1_950_000, (12288, 10240)),
        ("h264_aac_gop_noel.mp4", 2_000_000, (22528, 20480)),
        // The open-GOP fixture: the second key frame (pts 1.0 s, dts 0.8 s) from 0.90 s on.
        ("h264_aac_open_gop.mp4", 850_000, (0, -1024)),
        ("h264_aac_open_gop.mp4", 900_000, (10240, 8192)),
    ];
    for (fixture, ss, expected) in cases {
        assert_eq!(first_video_after_seek(fixture, ss), expected, "{fixture} -ss {ss} µs");
    }
}
