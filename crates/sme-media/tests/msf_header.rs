// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Sony PS3 MSF header against the pinned reference ffprobe 8.1.3-1. The reference has an MSF demuxer but no
//! muxer, so the files are hand-built: a 0x40-byte header and a 16384-byte body of a byte pattern. The goldens are the
//! `ffprobe -show_packets` counts and sizes of those files, and the MP3 file is the one tests/fixtures/msf/ holds
//! (`mp3_stereo_44k.msf`: the header of codec 7 in front of an MP3 that libmp3lame wrote).

use sme_media::msf_header::{MsfCodec, parse, probe_score};

const BODY: usize = 256 * 64;

/// An MSF file with the given words and the byte-pattern body.
fn file(codec: u32, channels: u32, rate: u32) -> Vec<u8> {
    let mut out = b"MSF\0".to_vec();
    out.extend_from_slice(&codec.to_be_bytes());
    out.extend_from_slice(&channels.to_be_bytes());
    out.extend_from_slice(&0x400u32.to_be_bytes());
    out.extend_from_slice(&rate.to_be_bytes());
    out.resize(0x40, 0);
    out.extend((0..BODY).map(|i| (i % 256) as u8));
    out
}

/// The packet count and the last packet's size for a body of `BODY` bytes split into `packet` bytes.
fn packets(packet: u64) -> (u64, u64) {
    let body = BODY as u64;
    (body.div_ceil(packet), body - (body / packet) * packet)
}

#[test]
fn packet_sizes_match_the_reference() {
    // ffprobe -show_packets on the same files: pcm_s16be mono 16 x 1024; pcm_s16le stereo 2 x 2048;
    // adpcm_psx stereo 512 x 32; atrac3 codec 4 85 x 192 + 64; codec 5 53 x 304 + 272; codec 6 42 x 384 + 256
    let cases = [
        (0, 1, 22_050, 1024u64, 16u64, 0u64),
        (1, 2, 44_100, 2048, 8, 0),
        (3, 2, 32_000, 32, 512, 0),
        (4, 2, 44_100, 192, 86, 64),
        (5, 2, 44_100, 304, 54, 272),
        (6, 2, 44_100, 384, 43, 256),
    ];
    for (codec, channels, rate, packet, count, last) in cases {
        let parsed = parse(&file(codec, channels, rate)).unwrap();
        assert_eq!(parsed.packet_size(), packet, "codec {codec}");
        let (n, rest) = packets(packet);
        assert_eq!(n, count, "codec {codec}");
        assert_eq!(rest, last, "codec {codec}");
        assert_eq!(parsed.data_offset, 0x40);
    }
}

#[test]
fn codec_names_match_the_reference() {
    // ffprobe codec_name: pcm_s16be, pcm_s16le, adpcm_psx, atrac3 (extradata_size=14)
    assert_eq!(parse(&file(0, 1, 22_050)).unwrap().codec, MsfCodec::PcmS16Be);
    assert_eq!(parse(&file(1, 2, 44_100)).unwrap().codec_name(), "pcm_s16le");
    assert_eq!(parse(&file(3, 2, 32_000)).unwrap().codec_name(), "adpcm_psx");
    let atrac = parse(&file(4, 2, 44_100)).unwrap();
    assert_eq!(atrac.codec_name(), "atrac3");
    assert_eq!(atrac.extradata.map(|e| e.len()), Some(14));
}

#[test]
fn refused_headers_are_the_references_refusals() {
    // ffprobe on the reference: channels 0 and sample rate 0 give "Invalid data found when processing input"
    assert!(parse(&file(1, 0, 44_100)).is_err());
    assert!(parse(&file(1, 2, 0)).is_err());
}

#[test]
fn mp3_file_is_detected_and_parsed() {
    // ffprobe on the fixture: codec_name=mp3, channels=2, sample_rate=44100, format_name=msf
    let bytes = include_bytes!("fixtures/msf/mp3_stereo_44k.msf");
    assert_eq!(probe_score(bytes), 66);
    let parsed = parse(bytes).unwrap();
    assert_eq!(parsed.codec_name(), "mp3");
    assert_eq!(parsed.channels, 2);
    assert_eq!(parsed.sample_rate, 44_100);
}
