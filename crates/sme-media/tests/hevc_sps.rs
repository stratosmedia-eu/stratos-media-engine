// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The HEVC SPS reader: the fixtures' real SPS, the `hvcC` reader's agreement with `codec_config`, hand-built
//! SPS units for the range checks, a truncation sweep and a property test.

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use proptest::prelude::*;
use sme_media::hevc_sps::{Sps, parse_sps_nal, sps_of_hvcc};

fn hvcc(name: &str) -> Vec<u8> {
    let result = sme_media::probe_reader(std::fs::File::open(fixtures().join(name)).expect("fixture")).expect("probes");
    result.streams.first().expect("video stream").codec_private.clone()
}

/// The SPS NAL unit inside an `hvcC` record (the test walks the arrays itself).
fn sps_nal(record: &[u8]) -> Vec<u8> {
    let mut at = 23;
    for _ in 0..record[22] {
        let kind = record[at] & 0x3F;
        let count = usize::from(u16::from_be_bytes([record[at + 1], record[at + 2]]));
        at += 3;
        for _ in 0..count {
            let length = usize::from(u16::from_be_bytes([record[at], record[at + 1]]));
            if kind == 33 {
                return record[at + 2..at + 2 + length].to_vec();
            }
            at += 2 + length;
        }
    }
    panic!("no SPS in the record");
}

/// A bit writer for hand-built SPS units.
#[derive(Default)]
struct Writer {
    bits: Vec<bool>,
}

impl Writer {
    fn put(&mut self, value: u64, count: usize) {
        for i in (0..count).rev() {
            self.bits.push(i < 64 && (value >> i) & 1 == 1);
        }
    }

    fn ue(&mut self, value: u64) {
        let coded = value + 1;
        let length = 64 - coded.leading_zeros() as usize;
        self.put(0, length - 1);
        self.put(coded, length);
    }

    fn nal(&self) -> Vec<u8> {
        let mut out = vec![0x42, 0x01];
        let mut bits = self.bits.clone();
        bits.push(true); // rbsp trailing bits
        while bits.len() % 8 != 0 {
            bits.push(false);
        }
        for chunk in bits.chunks(8) {
            out.push(chunk.iter().fold(0u8, |acc, &b| (acc << 1) | u8::from(b)));
        }
        out
    }
}

/// A minimal SPS: `sub_layers` sub-layers (1 to 7), the given SPS id, chroma format, size and bit depths, then the rest at
/// its smallest valid values and no VUI.
fn build(sub_layers: u64, sps_id: u64, chroma: u64, width: u64, height: u64, depth_minus8: u64) -> Vec<u8> {
    let mut w = Writer::default();
    w.put(0, 4); // vps id
    w.put(sub_layers - 1, 3);
    w.put(1, 1); // temporal id nesting
    w.put(0, 88 + 8); // general profile and level
    for _ in 1..sub_layers {
        w.put(0, 2); // no sub-layer profile or level
    }
    if sub_layers > 1 {
        w.put(0, 2 * (8 - (sub_layers as usize - 1)));
    }
    w.ue(sps_id);
    w.ue(chroma);
    if chroma == 3 {
        w.put(0, 1);
    }
    w.ue(width);
    w.ue(height);
    w.put(0, 1); // conformance window
    w.ue(depth_minus8);
    w.ue(depth_minus8);
    w.ue(4); // log2_max_pic_order_cnt_lsb_minus4
    w.put(1, 1); // sub-layer ordering info present
    for _ in 0..sub_layers {
        w.ue(4); // max_dec_pic_buffering_minus1
        w.ue(2); // num_reorder_pics
        w.ue(0); // max_latency_increase_plus1
    }
    w.ue(0); // log2_min_luma_coding_block_size_minus3
    w.ue(2); // log2_diff_max_min_luma_coding_block_size
    w.ue(0); // log2_min_luma_transform_block_size_minus2
    w.ue(2); // log2_diff_max_min_luma_transform_block_size
    w.ue(1);
    w.ue(1); // max_transform_hierarchy_depth_inter and intra
    w.put(0, 1); // scaling_list_enabled_flag
    w.put(0, 2); // amp, sao
    w.put(0, 1); // pcm
    w.ue(0); // num_short_term_ref_pic_sets
    w.put(0, 1); // long_term_ref_pics_present_flag
    w.put(0, 2); // temporal mvp, strong intra smoothing
    w.put(0, 1); // vui_parameters_present_flag
    w.put(0, 1); // sps_extension_flag
    w.nal()
}

#[test]
fn parse_sps_nal_reads_the_fixtures_sps_and_agrees_with_the_hvcc_reader() {
    for (name, depth, crop_coded) in [
        ("hevc_aac_probe.mp4", 8, (64, 64)),
        ("hevc_main10_crop.mp4", 10, (64, 64)),
    ] {
        let record = hvcc(name);
        let sps = sps_of_hvcc(&record).expect("reads").expect("one SPS");
        assert_eq!((sps.width, sps.height), crop_coded, "{name}");
        assert_eq!(sps.bit_depth, depth, "{name}");
        assert_eq!(sps.chroma_format_idc, 1, "{name}");
        assert_eq!(sps.num_reorder_pics, 2, "{name}");
        // The same bytes through the `hvcC` record reader of the Matroska/MP4 probe: profile, level, pixel format.
        let config = sme_media::codec_config::parse_hevc(&record).expect("hvcC");
        assert_eq!(
            config.profile,
            Some(if depth == 8 { "Main" } else { "Main 10" }),
            "{name}"
        );
        assert_eq!(config.level, Some(30), "{name}");
        assert_eq!(
            config.pix_fmt,
            Some(if depth == 8 { "yuv420p" } else { "yuv420p10le" }),
            "{name}"
        );
        // And the SPS says what the container's record said.
        assert_eq!(parse_sps_nal(&sps_nal(&record)).expect("parses"), sps, "{name}");
    }
    let main10 = sps_of_hvcc(&hvcc("hevc_main10_crop.mp4"))
        .expect("reads")
        .expect("one SPS");
    let common = main10.vui.expect("a VUI").common;
    assert!(common.video_signal_type_present && common.full_range);
    assert_eq!(common.colour, Some((9, 16, 9)), "bt2020, smpte2084, bt2020nc");
}

#[test]
fn parse_sps_nal_gives_the_same_fields_with_emulation_prevention_bytes() {
    // The profile/tier/level bits of a built SPS are zero bytes, so the unit needs `03` bytes to be a valid NAL unit.
    let nal = build(2, 3, 1, 128, 72, 0);
    let plain = parse_sps_nal(&nal).expect("parses");
    let mut escaped = nal[..2].to_vec();
    let mut zeros = 0;
    for &byte in &nal[2..] {
        if zeros >= 2 && byte <= 3 {
            escaped.push(3);
            zeros = 0;
        }
        zeros = if byte == 0 { zeros + 1 } else { 0 };
        escaped.push(byte);
    }
    assert!(escaped.len() > nal.len(), "the unit needed escaping");
    assert_eq!(parse_sps_nal(&escaped).expect("parses"), plain);
}

#[test]
fn parse_sps_nal_reads_one_to_seven_sub_layers_and_refuses_values_out_of_range() {
    for layers in 1..=7 {
        let sps =
            parse_sps_nal(&build(layers, 0, 1, 128, 72, 0)).unwrap_or_else(|e| panic!("{layers} sub-layers: {e:?}"));
        assert_eq!(
            (sps.width, sps.height, sps.bit_depth, sps.num_reorder_pics),
            (128, 72, 8, 2)
        );
    }
    assert!(parse_sps_nal(&build(1, 16, 1, 128, 72, 0)).is_err(), "sps_id 16");
    assert!(parse_sps_nal(&build(1, 15, 1, 128, 72, 0)).is_ok(), "sps_id 15");
    assert!(
        parse_sps_nal(&build(1, 0, 4, 128, 72, 0)).is_err(),
        "chroma_format_idc 4"
    );
    assert!(parse_sps_nal(&build(1, 0, 1, 128, 72, 9)).is_err(), "bit depth 17");
    assert!(parse_sps_nal(&build(1, 0, 1, 0, 72, 0)).is_err(), "width 0");
    assert!(
        parse_sps_nal(&build(1, 0, 1, 20_000, 20_000, 0)).is_err(),
        "picture size above av_image_check_size limit"
    );
    // An Exp-Golomb code of 32 leading zeros is refused, not read.
    let mut w = Writer::default();
    w.put(0, 4 + 3 + 1 + 96);
    w.put(0, 32);
    w.put(1, 1);
    assert!(parse_sps_nal(&w.nal()).is_err());
}

#[test]
fn parse_sps_nal_never_panics_on_a_cut_sps() {
    let nal = sps_nal(&hvcc("hevc_aac_probe.mp4"));
    let mut accepted = 0;
    for length in 0..=nal.len() {
        // Any prefix is an error or a (shorter) SPS; none panics. A cut inside the fields before the VUI is an error.
        if parse_sps_nal(&nal[..length]).is_ok() {
            accepted += 1;
        }
    }
    assert!(
        accepted < nal.len() / 2 + 1,
        "most prefixes are refused: {accepted} of {}",
        nal.len()
    );
    assert!(parse_sps_nal(&nal[..nal.len().min(10)]).is_err());
}

#[test]
fn sps_of_hvcc_refuses_a_cut_record_and_gives_none_without_an_sps() {
    let record = hvcc("hevc_aac_probe.mp4");
    for length in 0..40.min(record.len()) {
        assert!(
            sps_of_hvcc(&record[..length]).is_err() || length >= 23,
            "length {length}"
        );
    }
    // No arrays at all.
    let mut empty = record[..22].to_vec();
    empty.push(0);
    assert_eq!(sps_of_hvcc(&empty), Ok(None::<Sps>));
}

/// The 50 `argon_refuses` measured rows (25 byte-masked `hvcC` records and
/// 25 bit-flipped SPS NAL units) where the reference `ffprobe` refuses the parameter set (`Overread SPS by 8 bits`,
/// `Invalid coded frame dimensions`, `VPS ... does not exist`, or invalid `hvcC`/`VPS` headers).
#[test]
fn acal4_part1_refuses_the_fifty_measured_vectors_ffprobe_refuses() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vectors = std::fs::read_to_string(root.join("crates/sme-media/tests/fixtures/hevc_sps/vectors.tsv"))
        .expect("vectors.tsv");
    let measured = std::fs::read_to_string(root.join("crates/sme-media/tests/fixtures/hevc_sps/measured.tsv"))
        .expect("measured.tsv");

    let mut checked = 0usize;
    for (v_line, m_line) in vectors.lines().skip(1).zip(measured.lines().skip(1)) {
        let v_cols: Vec<&str> = v_line.split('\t').collect();
        let m_cols: Vec<&str> = m_line.split('\t').collect();
        let row = m_cols[0];
        let set = m_cols[1];
        let kind = m_cols[2];
        if kind != "argon_refuses" {
            continue;
        }
        let hex = v_cols[2];
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex byte"))
            .collect();
        match set {
            "bytes" => assert!(
                sps_of_hvcc(&bytes).is_err(),
                "ACAL3-cmp row {row} (bytes/argon_refuses) must be refused: {}",
                m_cols[6]
            ),
            "flips" => assert!(
                parse_sps_nal(&bytes).is_err(),
                "ACAL3-cmp row {row} (flips/argon_refuses) must be refused: {}",
                m_cols[6]
            ),
            other => panic!("unexpected set {other}"),
        }
        checked += 1;
    }
    assert_eq!(checked, 50);
}

/// The 20 `values_differ` measured rows that the reference `ffprobe` decodes (the other
/// 5 have no source file to measure): a byte-masked `hvcC` record whose array type no longer says what its NAL unit is (the
/// VPS array typed as SPS, the SPS array typed as VPS, ...) still gives the SPS, because `ff_hevc_decode_extradata` sorts
/// the NAL units by their own headers. The size and `has_b_frames` ffprobe printed must be ours.
#[test]
fn acal4b_reads_the_twenty_measured_records_ffprobe_decodes() {
    let root = std::path::Path::new(env!("CARGO_MANIFEST_DIR")).join("../..");
    let vectors = std::fs::read_to_string(root.join("crates/sme-media/tests/fixtures/hevc_sps/vectors.tsv"))
        .expect("vectors.tsv");
    let measured = std::fs::read_to_string(root.join("crates/sme-media/tests/fixtures/hevc_sps/measured.tsv"))
        .expect("measured.tsv");

    let mut checked = 0usize;
    for (v_line, m_line) in vectors.lines().skip(1).zip(measured.lines().skip(1)) {
        let v_cols: Vec<&str> = v_line.split('\t').collect();
        let m_cols: Vec<&str> = m_line.split('\t').collect();
        let (row, kind, ffprobe) = (m_cols[0], m_cols[2], m_cols[5]);
        let Some(numbers) = ffprobe.strip_prefix("accepts (").and_then(|t| t.strip_suffix(')')) else {
            continue;
        };
        if kind != "values_differ" {
            continue;
        }
        let expected: Vec<u32> = numbers.split(", ").map(|n| n.parse().expect("number")).collect();
        let hex = v_cols[2];
        let bytes: Vec<u8> = (0..hex.len())
            .step_by(2)
            .map(|i| u8::from_str_radix(&hex[i..i + 2], 16).expect("hex byte"))
            .collect();
        let sps = sps_of_hvcc(&bytes)
            .unwrap_or_else(|e| panic!("ACAL3-cmp row {row}: {e:?}"))
            .unwrap_or_else(|| panic!("ACAL3-cmp row {row}: ffprobe reads an SPS, we found none"));
        assert_eq!(
            [sps.width, sps.height, sps.num_reorder_pics],
            expected[..],
            "ACAL3-cmp row {row}"
        );
        checked += 1;
    }
    assert_eq!(checked, 20);
}

/// An SPS in an array typed as PPS is still the SPS (the NAL unit's own header decides).
#[test]
fn acal4b_sps_in_an_array_of_another_type_is_read() {
    let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/fixtures/mp4/hevc_aac.mp4")).expect("fixture");
    let at = data.windows(4).position(|w| w == b"hvcC").expect("hvcC") + 4;
    let size = u32::from_be_bytes(data[at - 8..at - 4].try_into().expect("size")) as usize;
    let record = data[at..at - 8 + size].to_vec();
    assert!(sps_of_hvcc(&record).expect("valid").is_some());

    // The SPS array typed as PPS: the NAL unit is still an SPS.
    let mut typed = record.clone();
    let mut pos = 23;
    for _ in 0..typed[22] {
        if typed[pos] & 0x3F == 33 {
            typed[pos] = 0x22;
        }
        let count = usize::from(u16::from_be_bytes([typed[pos + 1], typed[pos + 2]]));
        pos += 3;
        for _ in 0..count {
            pos += 2 + usize::from(u16::from_be_bytes([typed[pos], typed[pos + 1]]));
        }
    }
    assert_eq!(
        sps_of_hvcc(&typed).expect("valid"),
        sps_of_hvcc(&record).expect("valid")
    );
}

/// PROBE-09: `ff_h2645_extract_rbsp` (`libavcodec/h2645_parse.c:37-150`) only cuts a NAL at `00 00 02` after it has
/// seen a `00 00 03` emulation-prevention byte. A `00 00 02` before the first `00 00 03` (or in a NAL with no
/// escapes) is kept in the RBSP, and the reference `ffprobe` decodes the parameter set.
#[test]
fn probe09_00_00_02_before_first_escape_does_not_cut_the_nal() {
    let record = hvcc("hevc_main10_crop.mp4");
    let expected = sps_of_hvcc(&record).expect("reads").expect("one SPS");

    // In `hevc_main10_crop.mp4`, the VPS NAL starts at byte 28 and its first `00 00 03` is at bytes 36..=38.
    // Turning that `00 00 03` into `00 00 02` (byte 38 ^= 1) leaves `00 00 02` before the remaining escapes (`41..=43`,
    // `44..=46`); `extract_nal` keeps it and `ffprobe` still decodes the `hvcC`.
    assert_eq!(&record[36..39], &[0, 0, 3]);
    let mut vps_00_00_02 = record.clone();
    vps_00_00_02[38] = 2;
    assert_eq!(sps_of_hvcc(&vps_00_00_02), Ok(Some(expected)));

    // And in `unesc_hevc_dovi.mp4` (`real` / `cuts` dispute), the 37-byte SPS NAL (`54..91`) has no `00 00 03`
    // escapes and contains `00 00 02` (`00 00 00 02` at `82..=85` in VUI timing info); `extract_nal` borrows the
    // slice without cutting at `00 00 02`, matching `ffprobe` (`64x48`, 8-bit 4:2:0, `num_reorder_pics = 2`).
    let unescaped_dovi: [u8; 102] = [
        0x01, 0x01, 0x60, 0x00, 0x00, 0x00, 0x90, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1e, 0xf0, 0x00, 0xfc, 0xfd, 0xf8,
        0xf8, 0x00, 0x00, 0x0f, 0x03, // 3 arrays: VPS, SPS, PPS
        0x20, 0x00, 0x01, 0x00, 0x15, 0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x01, 0x60, 0x04, 0x04, 0x04, 0x90, 0x04,
        0x04, 0x04, 0x04, 0x04, 0x1e, 0x95, 0x94, 0x09, // VPS (21 bytes)
        0x21, 0x00, 0x01, 0x00, 0x25, 0x42, 0x01, 0x01, 0x01, 0x60, 0x04, 0x04, 0x04, 0x90, 0x04, 0x04, 0x04, 0x04,
        0x04, 0x1e, 0xa0, 0x20, 0x83, 0x1f, 0x3e, 0x59, 0x59, 0x52, 0x93, 0x0b, 0xc0, 0x5a, 0x02, 0x00, 0x00, 0x00,
        0x02, 0x00, 0x00, 0x00, 0x14, 0x10, // SPS (37 bytes, contains 00 00 02 at bytes 83..=85 and no 00 00 03)
        0x22, 0x00, 0x01, 0x00, 0x06, 0x44, 0x01, 0xc0, 0x73, 0xc0, 0x89, // PPS (6 bytes)
    ];
    let dovi_sps = sps_of_hvcc(&unescaped_dovi).expect("reads").expect("one SPS");
    assert_eq!(
        (
            dovi_sps.chroma_format_idc,
            dovi_sps.width,
            dovi_sps.height,
            dovi_sps.bit_depth,
            dovi_sps.num_reorder_pics
        ),
        (1, 64, 48, 8, 2)
    );
}

/// PROBE-09: when an SPS NAL in `hvcC` has no `00 00 03` escape and no `00 00 01` start code, `ff_h2645_extract_rbsp`
/// leaves `nal->data` pointing into the source buffer (`h2645_parse.c:103-105`), so FFmpeg's `GetBitContext` reads into
/// the following `hvcC` bytes if a field reaches the last byte before the end-of-SPS `get_bits_left < 0` check.
#[test]
fn probe09_uncopied_sps_nal_reads_into_the_following_hvcc_bytes_as_ffmpeg_does() {
    // Disputed `flips` vector from `unesc_hevc_main10_crop.mp4` (without the trailing 2316-byte SEI array):
    // bit flips in the SPS shifted the VUI by 2 bits so the low 2 bits of `matrix_coeffs` (in `common_vui`) spill
    // past the RBSP stop bit of the last SPS byte (`0x01`) into the next `hvcC` byte (`0xa2`, the PPS array header,
    // top 2 bits `10`), giving `matrix_coeffs = (0b000011 << 2) | 0b10 = 15` (`ipt-c2`, which `ffprobe` prints)
    // instead of `(0b000011 << 2) | 0b00 = 12` (`chroma-derived-nc`) when the SPS is copied in isolation.
    let record: [u8; 97] = [
        0x01, 0x02, 0x20, 0x00, 0x00, 0x00, 0x90, 0x00, 0x00, 0x00, 0x00, 0x00, 0x1e, 0xf0, 0x00, 0xfc, 0xfd, 0xfa,
        0xfa, 0x00, 0x00, 0x0f, 0x03, // 3 arrays: VPS, SPS, PPS
        0xa0, 0x00, 0x01, 0x00, 0x15, 0x40, 0x01, 0x0c, 0x01, 0xff, 0xff, 0x02, 0x20, 0x04, 0x04, 0x04, 0x90, 0x04,
        0x04, 0x04, 0x04, 0x04, 0x1e, 0x95, 0x94, 0x09, // VPS
        0xa1, 0x00, 0x01, 0x00, 0x20, 0x42, 0x09, 0x01, 0x02, 0x20, 0x04, 0x04, 0x04, 0x90, 0x24, 0x04, 0x04, 0x04,
        0x04, 0x1e, 0xa0, 0x20, 0x81, 0x07, 0x56, 0xd9, 0x65, 0x65, 0x4a, 0x4c, 0x2f, 0x01, 0x6e, 0x12, 0x20, 0x1e,
        0x01, // SPS (32 bytes, ends with 0x1e, 0x01)
        0xa2, 0x00, 0x01, 0x00, 0x06, 0x44, 0x01, 0xc0, 0x73, 0xc0, 0x89, // PPS array (starts with 0xa2)
    ];
    let sps = sps_of_hvcc(&record).expect("reads").expect("one SPS");
    assert_eq!(
        sps.vui.expect("VUI").common.colour,
        Some((9, 16, 15)),
        "reads top 2 bits of 0xa2 after the uncopied SPS NAL, matching ffprobe's ipt-c2"
    );
}

/// PROBE-09 review: a record whose byte 38 is changed by xor 1 was refused before and is kept
/// now; the reference ffprobe 8.1.3-2 decodes each with this coded size and `has_b_frames`
/// (measured against the reference on the old-against-new disputes).
#[test]
fn probe09_byte_38_xor_1_is_kept_with_ffprobes_size() {
    for (name, width, height, reorder) in [
        ("mp4/hevc_aac_hvc1.mp4", 64, 48, 2),
        ("mp4/range_hevc_colr_limited_vui_full.mp4", 128, 80, 2),
        ("hevc_hev1.mp4", 64, 64, 2),
        ("hevc_aac_probe.mp4", 64, 64, 2),
        ("mp4/hevc_hvc1_hvcc_vps_typed_sps.mp4", 64, 48, 2),
        ("mp4/hevc_hvc1_hvcc_sps_typed_vps.mp4", 64, 48, 2),
        ("hdr/hevc_master_display_clli.mp4", 64, 48, 2),
        ("mp4/hevc_hvc1_hvcc_swapped.mp4", 64, 48, 2),
        ("hevc_yuvj420p.mp4", 64, 64, 2),
        ("hevc_main10_crop.mp4", 64, 64, 2),
        ("dovi/hevc_dovi.mp4", 64, 48, 2),
    ] {
        let mut record = hvcc(name);
        record[38] ^= 1;
        let sps = sps_of_hvcc(&record).expect(name).expect(name);
        assert_eq!(
            (sps.width, sps.height, sps.num_reorder_pics),
            (width, height, reorder),
            "{name}"
        );
    }
}

/// PROBE-09 review: three flipped bits in the real SPS of `hevc_aac_probe.mp4`; ffprobe keeps it as 192x64.
#[test]
fn probe09_flipped_sps_is_kept_with_ffprobes_size() {
    let mut nal = sps_nal(&hvcc("hevc_aac_probe.mp4"));
    for (at, mask) in [(7, 1), (18, 32), (19, 64)] {
        nal[at] ^= mask;
    }
    let sps = parse_sps_nal(&nal).expect("kept");
    assert_eq!((sps.width, sps.height, sps.num_reorder_pics), (192, 64, 2));
}

proptest! {
    #![proptest_config(ProptestConfig::with_cases(512))]

    /// Random bytes and random changes to the real SPS: an error or an SPS, never a panic or a hang.
    #[test]
    fn parse_sps_nal_never_panics_on_hostile_bytes(
        bytes in proptest::collection::vec(any::<u8>(), 0..300),
        at in 0usize..200,
        value in any::<u8>(),
    ) {
        let _ = parse_sps_nal(&bytes);
        let mut real = sps_nal(&hvcc("hevc_aac_probe.mp4"));
        if let Some(byte) = real.get_mut(at) {
            *byte = value;
        }
        let _ = parse_sps_nal(&real);
        let _ = sps_of_hvcc(&bytes);
    }
}
