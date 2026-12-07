// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Stable stand-ins for the `ebml`, `subtitles`, `h264_sps`, `mpeg4audio` and `mp4_fragments`
//! fuzz targets
//! (`fuzz/`), run in every `cargo test`: every byte of each fixture set to 0x00, 0xFF and flipped, and every
//! truncation; each reader returns a result.

use sme_media::codec::CodecId;
use sme_media::h264_sps::{parse_sps_nal, sps_of_avcc};
use sme_media::hevc_sps;
use sme_media::malformed::Error;
use sme_media::matroska::ebml::walk;
use sme_media::mp4::boxes::walk as mp4_walk;
use sme_media::mp4::probe::probe_detailed;
use sme_media::mpeg4audio;
use sme_media::probe::probe;
use sme_media::source::SliceSource;
use sme_media::subtitles::{ass, srt, webvtt};
use sme_media::video_signal::{ContainerVideo, h264, hevc};
use std::path::{Path, PathBuf};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures")
}

/// Calls `check` on every single-byte mutation and every truncation of `original`.
fn every_mutation(original: &[u8], mut check: impl FnMut(&[u8], &str)) {
    let mut data = original.to_vec();
    for at in 0..data.len() {
        for value in [0x00, 0xFF, original[at] ^ 0x80] {
            data[at] = value;
            check(&data, &format!("byte {at} = {value:#04x}"));
        }
        data[at] = original[at];
        check(&original[..at], &format!("cut at {at}"));
    }
}

#[test]
fn ebml_walk_every_mutation_of_the_matroska_fixtures_returns_a_result() {
    for name in ["h264_aac.mkv", "vp9_opus.webm", "mkv_multi.mkv"] {
        let original = std::fs::read(fixtures().join(name)).expect("fixture");
        every_mutation(&original, |data, what| match walk(&mut SliceSource::new(data)) {
            Ok(_) | Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
            Err(Error::Io(err)) => panic!("{name} {what}: I/O error from a memory source: {err}"),
        });
    }
}

#[test]
fn subtitle_readers_every_mutation_of_the_subtitle_fixtures_returns_a_result() {
    let dir = fixtures().join("subtitles");
    let mut files: Vec<PathBuf> = [
        "bom_crlf.srt",
        "overlap.vtt",
        "rules.ass",
        "styled.ass",
        "rules.ass.vtt",
    ]
    .iter()
    .map(|n| dir.join(n))
    .collect();
    files.extend(
        std::fs::read_dir(dir.join("edge"))
            .expect("edge fixtures")
            .map(|e| e.expect("entry").path())
            .filter(|p| p.extension().is_some_and(|e| e != "md")),
    );
    for path in files {
        let original = std::fs::read(&path).expect("fixture");
        // Each reader returns Ok or Malformed by its type; what is checked is that none panics or hangs.
        every_mutation(&original, |data, _| {
            let _ = srt::parse_srt(data);
            let _ = webvtt::parse_webvtt(data);
            if let Ok(file) = ass::parse_ass(data) {
                let _ = ass::ass_to_cues(&file);
            }
        });
    }
}

/// The codec private data of every stream of `codec` in the probed fixtures (`avcC` records, AudioSpecificConfigs).
fn codec_privates(codec: &CodecId) -> Vec<(String, Vec<u8>)> {
    let names = [
        "h264_aac.mp4",
        "h264_aac.mkv",
        "h264_aac_gop.mp4",
        "h264_aac_fmp4.mp4",
        "mp4_bframes.mp4",
        "mov_qt.mov",
        "h264_dts.mkv",
        "av1_aac.mp4",
        "mjpeg_aac.mov",
        "hevc_aac.mkv",
        "hevc_aac_probe.mp4",
        "hevc_hev1.mp4",
        "hevc_main10_crop.mp4",
        "hevc_yuvj420p.mp4",
        "mp4/hevc_aac_hvc1.mp4",
    ];
    let mut found = Vec::new();
    for name in names {
        let data = std::fs::read(fixtures().join(name)).expect("fixture");
        let result = probe(&mut SliceSource::new(&data)).expect("the fixture probes");
        for stream in result
            .streams
            .iter()
            .filter(|s| &s.codec == codec && !s.codec_private.is_empty())
        {
            found.push((name.to_owned(), stream.codec_private.clone()));
        }
    }
    found
}

#[test]
fn h264_sps_every_mutation_of_the_fixtures_avcc_records_returns_a_result() {
    let records = codec_privates(&CodecId::H264);
    assert!(records.len() >= 5, "{} avcC records", records.len());
    for (name, record) in records {
        assert!(
            sps_of_avcc(&record).is_ok_and(|s| s.is_some()),
            "{name}: the record itself reads"
        );
        every_mutation(&record, |data, _| {
            if let Ok(sps) = sps_of_avcc(data) {
                let _ = h264(ContainerVideo::default(), sps, 1920, 1080);
            }
            // The record minus its 8-byte header and the SPS length: the NAL unit (or garbage) on its own.
            let _ = parse_sps_nal(data.get(8..).unwrap_or_default());
        });
    }
}

#[test]
fn mpeg4audio_every_mutation_of_the_fixtures_audio_configs_returns_a_result() {
    let configs = codec_privates(&CodecId::Aac);
    assert!(configs.len() >= 5, "{} AudioSpecificConfigs", configs.len());
    for (name, config) in configs {
        assert!(mpeg4audio::parse(&config).is_ok(), "{name}: the config itself reads");
        every_mutation(&config, |data, _| {
            if let Ok(parsed) = mpeg4audio::parse(data) {
                let _ = (parsed.profile_name(), parsed.rfc6381_codec());
            }
        });
    }
}

/// The stand-in for the `hevc_sps` fuzz target: every mutation of the `hvcC` records of the HEVC fixtures.
#[test]
fn hevc_sps_every_mutation_of_the_fixtures_hvcc_records_returns_a_result() {
    let records = codec_privates(&CodecId::Hevc);
    assert!(records.len() >= 5, "{} hvcC records", records.len());
    for (name, record) in records {
        assert!(
            hevc_sps::sps_of_hvcc(&record).is_ok_and(|s| s.is_some()),
            "{name}: the record itself reads"
        );
        every_mutation(&record, |data, _| {
            if let Ok(sps) = hevc_sps::sps_of_hvcc(data) {
                let _ = hevc(ContainerVideo::default(), sps, 1920, 1080);
            }
            // The record minus its 23-byte header and the array header: the NAL unit (or garbage) on its own.
            let _ = hevc_sps::parse_sps_nal(data.get(28..).unwrap_or_default());
        });
    }
}

/// The stand-in for the `mp4_fragments` fuzz target: every mutation of the `mvex` and the first `moof` of the
/// fragmented fixtures (the four movflags variants: `trun`s with and without per-sample fields, `tfhd` defaults, separate
/// `moof`s per track), and every cut inside them. The rest of each file is what the other stand-ins mutate already (the
/// `moov`) or more of the same (`mdat`, later `moof`s); the whole files are the fuzz target's seeds.
#[test]
fn mp4_fragments_every_mutation_of_the_fragmented_fixtures_returns_a_result() {
    for name in [
        "frag_duration.mp4",
        "frag_every_frame.mp4",
        "frag_keyframe_empty_moov.mp4",
        "frag_separate_moof.mp4",
    ] {
        let original = std::fs::read(fixtures().join(name)).expect("fixture");
        let probed = probe_detailed(&mut SliceSource::new(&original)).expect("the fixture probes");
        assert!(probed.fragmented, "{name}: fragmented");
        let nodes = mp4_walk(&mut SliceSource::new(&original)).expect("the fixture walks");
        let range = |fourcc: &[u8; 4]| {
            let header = &nodes.iter().find(|n| &n.header.fourcc == fourcc).expect("box").header;
            let start = usize::try_from(header.offset).expect("small fixture");
            start..start + usize::try_from(header.size).expect("small fixture")
        };
        let mut data = original.clone();
        for at in range(b"mvex").chain(range(b"moof")) {
            for value in [0x00, 0xFF, original[at] ^ 0x80] {
                data[at] = value;
                check_fragmented(name, &data, &format!("byte {at} = {value:#04x}"));
            }
            data[at] = original[at];
            check_fragmented(name, &original[..at], &format!("cut at {at}"));
        }
    }
}

fn check_fragmented(name: &str, data: &[u8], what: &str) {
    match probe_detailed(&mut SliceSource::new(data)) {
        Ok(_) | Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
        Err(Error::Io(err)) => panic!("{name} {what}: I/O error from a memory source: {err}"),
    }
}

/// Every single-byte mutation of the covr box never panics and returns a valid result.
#[test]
fn mp4_cover_art_every_mutation_returns_a_result_and_never_panics() {
    for name in ["h264_aac_covr_jpeg.mp4", "h264_aac_covr_png.mp4"] {
        let original = std::fs::read(fixtures().join(name)).expect("fixture");
        let nodes = mp4_walk(&mut SliceSource::new(&original)).expect("walks");
        let moov = nodes.iter().find(|n| &n.header.fourcc == b"moov").expect("moov");
        let moov_start = usize::try_from(moov.header.offset).expect("offset");
        let moov_end = moov_start + usize::try_from(moov.header.size).expect("size");
        let covr_idx = original[moov_start..moov_end]
            .windows(4)
            .position(|w| w == b"covr")
            .expect("covr")
            + moov_start;
        let covr_size =
            usize::try_from(u32::from_be_bytes(original[covr_idx - 4..covr_idx].try_into().unwrap())).unwrap();
        let range = covr_idx - 4..(covr_idx - 4 + covr_size).min(original.len());

        let mut data = original.clone();
        for at in range {
            for value in [0x00, 0xFF, original[at] ^ 0x80] {
                data[at] = value;
                match probe_detailed(&mut SliceSource::new(&data)) {
                    Ok(r) => assert!(r.probe.streams.len() <= 3),
                    Err(Error::Malformed(_) | Error::Unsupported(_)) => {}
                    Err(Error::Io(err)) => panic!("{name} byte {at} = {value:#04x}: {err}"),
                }
            }
            data[at] = original[at];
        }
    }
}
