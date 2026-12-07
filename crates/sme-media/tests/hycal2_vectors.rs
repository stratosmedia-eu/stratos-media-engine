// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! `sps_of_avcc` against the reference ffprobe (jellyfin-ffmpeg 8.1.3-2) on corrupted `avcC` records.
//!
//! Each vector was put into `h264_ac3_seek.mp4` in place of its `avcC` (a record), or of the SPS inside its `avcC`
//! (a flipped SPS), and `ffprobe -show_streams` was asked whether it still printed a profile, which it takes from the
//! SPS. "Keeps" below is a printed profile; "drops" is `profile=unknown`.
//! - [`MEASURED`] is the measured vectors, whole: up to ten vectors of each class where the product and the
//!   two blind ports disagreed.
//! - [`OWN`] are vectors where all three agreed and ffprobe did not, judged the same way.
//!
//! What ffprobe prints also depends on the stream's packets. Two kinds of damage are therefore not decided from the
//! record and not tested here: a changed NAL length size (byte 4), and a PPS whose own id changed.

#[path = "common/paths.rs"]
mod paths;

use paths::fixtures;
use sme_media::h264_sps::{parse_sps_nal, sps_of_avcc};

fn bytes(hex: &str) -> Vec<u8> {
    (0..hex.len() / 2)
        .map(|i| u8::from_str_radix(&hex[2 * i..2 * i + 2], 16).expect("hex"))
        .collect()
}

/// The `avcC` record of `h264_ac3_seek.mp4`, the file every vector was judged in.
fn fixture_record() -> Vec<u8> {
    let data = std::fs::read(fixtures().join("h264_ac3_seek.mp4")).expect("fixture");
    let at = data.windows(4).position(|w| w == b"avcC").expect("avcC");
    let size = u32::from_be_bytes(data[at - 4..at].try_into().expect("size")) as usize;
    data[at + 4..at - 4 + size].to_vec()
}

/// The fixture's record with its SPS replaced by `nal`, as `judge.py` builds it.
fn with_sps(record: &[u8], nal: &[u8]) -> Vec<u8> {
    let old = usize::from(u16::from_be_bytes([record[6], record[7]]));
    let mut out = record[..6].to_vec();
    out.extend_from_slice(&u16::try_from(nal.len()).expect("length").to_be_bytes());
    out.extend_from_slice(nal);
    out.extend_from_slice(&record[8 + old..]);
    out
}

/// What kind of input a vector is.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    /// A whole `avcC` record.
    Record,
    /// One SPS NAL, judged inside the fixture's record.
    Sps,
}

fn check(name: &str, vectors: &[(Kind, bool, &str)]) {
    let record = fixture_record();
    for (row, &(kind, keeps, hex)) in vectors.iter().enumerate() {
        let input = match kind {
            Kind::Record => bytes(hex),
            Kind::Sps => with_sps(&record, &bytes(hex)),
        };
        let result = sps_of_avcc(&input);
        assert_eq!(
            matches!(result, Ok(Some(_))),
            keeps,
            "{name} row {row} ({kind:?} {hex}): ffprobe {}, sps_of_avcc gave {result:?}",
            if keeps { "keeps" } else { "drops" }
        );
    }
}

/// The measured vectors, in their order: the kind, whether ffprobe keeps the SPS, the bytes.
const MEASURED: &[(Kind, bool, &str)] = &[
    // a record cut inside its PPS list; product / h / x: K / K / E (K keeps, E refuses, N none)
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a80100",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a8010004",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468ce",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468ce0f",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c044000003000400000300503c489a8001",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c044000003000400000300503c489a800100",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c044000003000400000300503c489a80010005",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c044000003000400000300503c489a8001000568",
    ),
    // one byte of a record changed; product / h / x: K / E / E (K keeps, E refuses, N none)
    (
        Kind::Record,
        false,
        "0042c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "8142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "fe42c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "1142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0542c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    // one byte of a record changed; product / h / x: N / E / E (K keeps, E refuses, N none)
    (
        Kind::Record,
        false,
        "0142c00aff1e00166742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00afff100166742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe500166742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    // one byte of a record changed; product / h / x: K / K / E (K keeps, E refuses, N none)
    (
        Kind::Record,
        false,
        "0142c00affe100066742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100126742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a881000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a8fe000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a811000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a805000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801010468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801800468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801ff0468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801100468ce0fc8",
    ),
    // one byte of a record changed; product / h / x: K / E / E (K keeps, E refuses, N none)
    (
        Kind::Record,
        false,
        "0042c00affe100186742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "8142c00affe100186742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "fe42c00affe100186742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "1142c00affe100186742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0542c00affe100186742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    // one byte of a record changed; product / h / x: N / E / E (K keeps, E refuses, N none)
    (
        Kind::Record,
        false,
        "0142c00aff1e00186742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00afff100186742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe500186742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00aff1e00186742c00ada082fe5c05b2000000300200000030281e244d401000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00afff100186742c00ada082fe5c05b2000000300200000030281e244d401000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe500186742c00ada082fe5c05b2000000300200000030281e244d401000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00aff1e001b6742c00ada082fe5c05a810100a000000300200000030281e244d401000568ce039c80",
    ),
    // one to four bits of an SPS flipped; product / h / x: K / K / E (K keeps, E refuses, N none)
    (Kind::Sps, false, "6742c00ada11ee7c0440000002004000100c87c489a8"),
    (Kind::Sps, false, "6742800bda11fe780440000002004000000c83c489a8"),
    (Kind::Sps, false, "6742c00ade11ee7c0440000002004000000c83c489a8"),
    (Kind::Sps, false, "6742c00ada11ee7c0440000002004000000c83c489a8"),
    (Kind::Sps, false, "6742c00ada11ee7c0440000002004000008c83c489a8"),
    (Kind::Sps, false, "6742c00ada15fe780440000002004000000483c489a8"),
    // one to four bits of an SPS flipped; product / h / x: E / E / K (K keeps, E refuses, N none)
    (Kind::Sps, true, "6742c00ad251fe7c0c40000002004000000c83c489a8"),
    // one to four bits of an SPS flipped; product / h / x: K / K / E (K keeps, E refuses, N none)
    (Kind::Sps, false, "6742c00ade082de5c044000002000400000300503c489880"),
    (Kind::Sps, true, "6742c10ada082fe5c046000002000400040300503c489a80"),
    (Kind::Sps, false, "6742c00ada082ee4c0440000020004000003005038489a80"),
    (Kind::Sps, true, "6742c00ada083fe5c044000002008400080300503c489a80"),
    (Kind::Sps, true, "6742c00ada082fe5c044000002020400020300503c489a80"),
    (Kind::Sps, true, "6742c00ada082fe5c344000002000400000b00503c489a80"),
    (Kind::Sps, true, "6742c00ada082ee5c054000003000400000200503c489a80"),
    (Kind::Sps, true, "6742c00ada082fe5c044000002200440000300503c489a80"),
    (Kind::Sps, true, "6742c01ada082fe5c044000002000400001300503c489a80"),
    (Kind::Sps, true, "6742c00ada082fe5c044000002000400200300103c489a80"),
    (Kind::Sps, true, "6742c00ada082fe5c044000002000402420300503c489a80"),
    (Kind::Sps, false, "6742c00ada082fe5c044000002000400010300503c489a80"),
    (Kind::Sps, true, "6742c00ada082fe5c044000002000500000700503c489a80"),
    (Kind::Sps, false, "6702c00ada082fe5c044000803000400000280503c489a80"),
    // one to four bits of an SPS flipped; product / h / x: K / K / K (K keeps, E refuses, N none)
    (Kind::Sps, true, "6764400aacd9447bff0110000003001000000303c0f1225960"),
    // one to four bits of an SPS flipped; product / h / x: E / K / E (K keeps, E refuses, N none)
    (Kind::Sps, true, "677a000afcb4905fc4e02d9000000300100000070140f5226a"),
];

/// Vectors of the second calibration's own judging: every cut, every byte mask and a sample of the flips, where the product was
/// wrong before and the two blind ports agreed with it.
const OWN: &[(Kind, bool, &str)] = &[
    // cut: ffprobe drops
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c044000003000400000300503c489a80",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c05b2000000300200000030281e244d4",
    ),
    // SPS length of a record: ffprobe drops
    (
        Kind::Record,
        false,
        "0142c00affe100176742c00ada11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100196742c00ada082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100196742c00ada082fe5c05b2000000300200000030281e244d401000568ce039c80",
    ),
    // SPS body of a record: ffprobe drops
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00a5a11fe7c0440000003004000000c83c489a801000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00a5a082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00a25082fe5c044000003000400000300503c489a8001000568ce039c80",
    ),
    // PPS count of a record: ffprobe drops
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a800000468ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c044000003000400000300503c489a8000000568ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c05b2000000300200000030281e244d400000568ce039c80",
    ),
    // PPS length of a record: ffprobe drops
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000068ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c044000003000400000300503c489a8001000168ce039c80",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c05b2000000300200000030281e244d401000168ce039c80",
    ),
    // PPS NAL header of a record: ffprobe drops
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000469ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000478ce0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a80100046cce0fc8",
    ),
    // PPS body of a record: ffprobe drops
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a8010004684e0fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100166742c00ada11fe7c0440000003004000000c83c489a801000468310fc8",
    ),
    (
        Kind::Record,
        false,
        "0142c00affe100186742c00ada082fe5c044000003000400000300503c489a80010005684e039c80",
    ),
    // flipped SPS: ffprobe drops
    (Kind::Sps, false, "6742c00a7a11fe7c0440000003004000100c03c489a8"),
    (Kind::Sps, false, "6742c00a5a11fe7c0440040003044000000c83c489a8"),
    (Kind::Sps, false, "6742c00a5a11fe7c0440000003004000040e83c489a8"),
    // flipped SPS: ffprobe keeps
    (Kind::Sps, true, "6742c00ade11fe7c0640000003005040000c83c489a8"),
    (Kind::Sps, true, "6764040aacd9447b9f0110000003101000000780f1225960"),
    (Kind::Sps, true, "6764000aacd9447b9f0110000003101000000780f1225960"),
];

#[test]
fn sps_of_avcc_matches_ffprobe_on_the_vectors_hycal_1_measured() {
    check("measured.tsv", MEASURED);
}

#[test]
fn sps_of_avcc_matches_ffprobe_on_the_vectors_all_three_ports_had_wrong() {
    check("own", OWN);
}

/// `h264_ps.c:552-553`: FFmpeg gives a sample aspect ratio without a denominator the denominator 1. The SPS is
/// `measured.tsv`'s one vector where the product differed from both blind ports in a value (272:0).
#[test]
fn sps_of_avcc_gives_a_sample_aspect_ratio_of_272_to_0_the_denominator_1() {
    let nal = bytes("6764400aacd9447bff0110000003001000000303c0f1225960");
    let sps = sps_of_avcc(&with_sps(&fixture_record(), &nal))
        .expect("read")
        .expect("kept");
    assert_eq!(sps.vui.expect("VUI").sar, (272, 1));
    assert_eq!(parse_sps_nal(&nal).expect("read").vui.expect("VUI").sar, (272, 1));
}

/// A record cut inside its parameter sets is dropped: FFmpeg fails on a record whose entry runs past the end
/// (`h264_parse.c:487-505`). A cut in the four bytes a High profile record has after its PPS list is kept. ffprobe did
/// the same on every cut of the 34 records judged (the fixture's own: dropped up to 36 bytes, kept from 37).
#[test]
fn sps_of_avcc_drops_a_record_cut_inside_its_parameter_sets() {
    let record = fixture_record();
    let sps = usize::from(u16::from_be_bytes([record[6], record[7]]));
    let pps = usize::from(u16::from_be_bytes([record[9 + sps], record[10 + sps]]));
    let sets_end = 11 + sps + pps;
    assert_eq!((record.len(), sets_end), (41, 37), "the fixture's record");
    for length in 0..=record.len() {
        let result = sps_of_avcc(&record[..length]);
        assert_eq!(
            matches!(result, Ok(Some(_))),
            length >= sets_end,
            "cut at {length}: {result:?}"
        );
    }
}

/// A version byte that is not 1 sends FFmpeg to its start-code reader (`h264_parse.c:476`, `515-519`): no SPS, whatever
/// the rest of the record holds. ffprobe dropped all 272 such records judged.
#[test]
fn sps_of_avcc_drops_a_record_whose_version_byte_is_not_1() {
    let mut record = fixture_record();
    for version in [0u8, 2, 0x11, 0x81, 0xFE] {
        record[0] = version;
        assert!(sps_of_avcc(&record).is_err(), "version {version}");
    }
}
