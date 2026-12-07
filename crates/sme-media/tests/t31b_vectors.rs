// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The SPS vectors of the SPS calibration. FFmpeg's `h264_ps.c` refuses a
//! crop that leaves no picture (the reference's ffprobe then drops the stream's profile and everything else the SPS gave):
//! the reader refuses it and `sme probe` leaves the stream to ffprobe. The reorder and read-past-the-end vectors are
//! accepted by the reference's stream analysis and stay accepted.

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::h264_sps::parse_sps_nal;

fn nal(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

const CROP_AAC: &str = "6764000aacd9447f867011000003000100000300140f122596";
const CROP_422: &str = "677a000abcd9447f831c0440000003004000000503c4896580";
const PAST_END_A: &str = "6764000aacd9447f9f011000000300100000030140f1205960";
const PAST_END_B: &str = "677a000abcd9447f8dc044000003000400000300503c481658";
const REORDER_A: &str = "67640015acd941433f26022000000300200000030283e68532c0";
const REORDER_B: &str = "67640015acd941433f26022000000300200000030283f28532c0";
/// The fixture's own SPS (`h264_aac.mp4`, the control).
const CONTROL: &str = "6764000aacd9447f9f011000000300100000030140f1225960";

#[test]
fn parse_sps_nal_refuses_the_two_crop_vectors_ffmpeg_refuses() {
    for (name, hex) in [("crop_aac", CROP_AAC), ("crop_422", CROP_422)] {
        let result = parse_sps_nal(&nal(hex));
        assert!(result.is_err(), "{name}: {result:?}");
    }
}

#[test]
fn parse_sps_nal_keeps_accepting_the_reorder_and_read_past_the_end_vectors() {
    for (name, hex) in [
        ("past_end_a", PAST_END_A),
        ("past_end_b", PAST_END_B),
        ("reorder_a", REORDER_A),
        ("reorder_b", REORDER_B),
    ] {
        assert!(parse_sps_nal(&nal(hex)).is_ok(), "{name}");
    }
}

/// `h264_aac.mp4` with the SPS inside its `avcC` replaced by `hex` (25 bytes in the fixture).
fn probe_with_sps(hex: &str) -> sme_media::ProbeResult {
    let mut data = std::fs::read(fixtures().join("h264_aac.mp4")).expect("fixture");
    let record = data.windows(4).position(|w| w == b"avcC").expect("avcC") + 4;
    let new = nal(hex);
    let at = record + 8; // version, profile, compatibility, level, 6 bits + length size, 3 bits + count, length (2)
    assert_eq!(&data[at - 2..at], &[0, 25], "the fixture's SPS is 25 bytes");
    assert_eq!(new.len(), 25);
    data[at..at + 25].copy_from_slice(&new);
    sme_media::probe_reader(std::io::Cursor::new(data)).expect("probes")
}

#[test]
fn probe_leaves_a_stream_with_a_refused_crop_to_ffprobe_and_answers_the_control() {
    let control = probe_with_sps(CONTROL);
    let video = control.streams.first().expect("video");
    assert!(
        video.video_signal_known && video.ffprobe_extra.is_some(),
        "the control is answered"
    );
    // past_end_a is accepted but has no bitstream restriction left: the reference works has_b_frames out from the pictures
    // (it prints 0 here), so sme has no value to print and leaves the stream to ffprobe rather than guess.
    let past_end = probe_with_sps(PAST_END_A);
    assert!(
        past_end.streams.first().expect("video").ffprobe_extra.is_none(),
        "past_end_a has no has_b_frames to print"
    );
    let video = probe_with_sps(CROP_AAC);
    let video = video.streams.first().expect("video");
    assert!(
        !video.video_signal_known && video.ffprobe_extra.is_none(),
        "crop_aac: left to ffprobe"
    );
}

/// Measured rows 13, 15 and 16: SPS the reference keeps (13 and 16 after "Overread VUI by 8 bits", FFmpeg's third
/// extradata attempt; 15 on the first, its chroma location code too long for `get_ue_golomb_31`). The values are the
/// ones the reference ffprobe printed (`measured.tsv`): SAR 1:1, chroma location `left` (1) or none (0), and no reorder
/// depth (`has_b_frames` 0 there; sme then leaves the field to ffprobe).
#[test]
fn parse_sps_nal_keeps_the_sps_ffmpeg_keeps_with_its_values() {
    for (row, hex, chroma) in [
        (13, "6764000aacd942c4ec044000000300400000050bc4896580", 1),
        (15, "6764000cacd941419f9f019000000300100000030140f1429960", 0),
        (16, "6764000aacd311fe7c044000000300400000050bc4894e", 1),
    ] {
        let sps = parse_sps_nal(&nal(hex)).unwrap_or_else(|e| panic!("row {row}: {e:?}"));
        let vui = sps.vui.expect("a VUI");
        assert!(sps.frame_mbs_only, "row {row}");
        assert_eq!(
            (vui.sar, vui.colour, vui.chroma_location, vui.num_reorder_frames),
            ((1, 1), None, chroma, None),
            "row {row}"
        );
    }
}

/// Measured rows 14, 17, 18, 21 (4 refused SPS that ffprobe keeps after `Overread VUI` or
/// `cpb_count 33 invalid`) and rows 16, 19, 20, 22, 23, 24 (6 accepted SPS that ffprobe refuses after
/// `Clipping illegal num_reorder_frames 32` and its `decode_extradata_ps_mp4` escape retry).
#[test]
fn acal2_ten_measured_cases_match_reference_ffprobe() {
    // 4 rows (`sonnet_err_argon_ok` where Argon matches ffprobe):
    // - rows 14, 18, 21: HRD `get_ue_golomb_long` (`h264_ps.c:120-121`) reads past the end without failing on 32 zero bits,
    //   and the third attempt of `decode_extradata_ps` (`h264_parse.c:394`) keeps the SPS with `ignore_truncation = 1`.
    // - row 17: unescaped `00 00 01` inside the NAL stops `ff_h2645_extract_rbsp` (`h2645_parse.c:121-122`), and the third
    //   attempt keeps the prefix before the start code with `Overread VUI by 8 bits`.
    for (row, hex, chroma) in [
        (14, "6764000aacd9447f9f011000000300100000030144f1625960", 1),
        (17, "677a000abcd9447f8dc044080003000400000100503c4896d8", 1),
        (18, "6764000aacd9447f9f011000000300100000030144d1225b60", 1),
        (21, "6764000aacd9447f9f01273c000003000400000300513c489658", 0),
    ] {
        let bytes = nal(hex);
        let sps = parse_sps_nal(&bytes).unwrap_or_else(|e| panic!("ACAL-cmp row {row}: {e:?}"));
        let vui = sps.vui.expect("VUI present");
        assert!(sps.frame_mbs_only, "ACAL-cmp row {row}");
        assert_eq!(
            (
                vui.sar,
                vui.video_signal_type_present,
                vui.full_range,
                vui.colour,
                vui.pic_struct_present,
                vui.chroma_location,
                vui.num_reorder_frames,
            ),
            ((1, 1), false, false, None, false, chroma, None),
            "ACAL-cmp row {row}"
        );
    }

    // 6 rows (`sonnet_ok_argon_err` where Argon matches ffprobe):
    // `decode_vui_parameters` (`h264_ps.c:187-194`) refuses `num_reorder_frames > 16` when not overread, and
    // `decode_extradata_ps_mp4` (`h264_parse.c:421-464`) retries after escaping `00 00 00..=03` in the `avcC` entry,
    // which also fails (`sps_id 0 out of range` or `num_reorder_frames 32`), leaving the stream with no SPS profile.
    for (row, fixture_rel, hex) in [
        (
            16,
            "h264_interlaced_aac.mp4",
            "67640015acd941432f24022000200300200000030283e28532c0",
        ),
        (19, "mp4_editlist.mp4", "6764000aacd311fe780440800003004000000503cc894e"),
        (
            20,
            "frag_every_frame.mp4",
            "6764020aacd9447b9f011000000700100000030140f1225960",
        ),
        (
            22,
            "h264_aac_open_gop_noel.mp4",
            "6764000aacd9428db93011000403000100000300140f122796",
        ),
        (
            23,
            "h264_422_aac.mp4",
            "677a000abcd9447f8d8044000203000400000300503c489658",
        ),
        (
            24,
            "h264_320x180_aac.mp4",
            "6764000cacd941419b9f011000010300100000030140f1429960",
        ),
    ] {
        let bytes = nal(hex);
        assert!(
            parse_sps_nal(&bytes).is_err(),
            "ACAL-cmp row {row} parse_sps_nal must fail"
        );
        let mut data = std::fs::read(fixtures().join(fixture_rel)).expect("fixture");
        let record_at = data.windows(4).position(|w| w == b"avcC").expect("avcC") + 4;
        let sps_len = usize::from(u16::from_be_bytes([data[record_at + 6], data[record_at + 7]]));
        assert_eq!(bytes.len(), sps_len, "ACAL-cmp row {row} SPS length");
        data[record_at + 8..record_at + 8 + sps_len].copy_from_slice(&bytes);
        let box_size = u32::from_be_bytes(data[record_at - 8..record_at - 4].try_into().expect("size")) as usize;
        let avcc = &data[record_at..record_at - 8 + box_size];
        assert!(
            sme_media::h264_sps::sps_of_avcc(avcc).is_err(),
            "ACAL-cmp row {row} sps_of_avcc must fail"
        );
    }
}
