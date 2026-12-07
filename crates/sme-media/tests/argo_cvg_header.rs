// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The Argonaut CVG header against the pinned reference ffprobe 8.1.3-1. The fixtures are hand-built around the
//! reader's header (the reference build has no `adpcm_psx` encoder); the goldens are read with `-f argo_cvg`, and the first
//! packet's `pos` is the data offset (12). The file name decides the known-file rate, so each fixture keeps its name.

use sme_media::argo_cvg_header::{PROBE_SCORE, parse, probe_score};

macro_rules! check {
    ($name:literal, $file:literal, $rate:expr, $frames:expr, $duration:expr, $loop_flag:expr, $checksum:expr) => {{
        let bytes = include_bytes!(concat!("fixtures/cvg/", $file));
        let golden = include_str!(concat!("fixtures/cvg/", $name, ".ffprobe.jsonc"));
        let header = parse(bytes, $file).unwrap();
        assert_eq!(header.codec_name, "adpcm_psx", "{}", $file);
        assert_eq!(header.sample_rate, $rate, "{}", $file);
        assert_eq!(header.num_blocks, $frames, "{}", $file);
        assert_eq!(header.duration_samples, $duration, "{}", $file);
        assert_eq!(header.loop_flag, $loop_flag, "{}", $file);
        assert_eq!(header.checksum, $checksum, "{}", $file);
        assert_eq!(header.data_offset, 12, "{}", $file);
        assert_eq!(probe_score(bytes, true), PROBE_SCORE, "{}", $file);
        assert!(
            golden.contains(&format!("\"sample_rate\": \"{}\"", header.sample_rate)),
            "{}",
            $file
        );
        assert!(
            golden.contains(&format!("\"nb_frames\": \"{}\"", header.num_blocks)),
            "{}",
            $file
        );
        assert!(
            golden.contains(&format!("\"duration_ts\": {}", header.duration_samples)),
            "{}",
            $file
        );
        assert!(
            golden.contains(&format!("\"checksum\": \"{}\"", header.checksum)),
            "{}",
            $file
        );
        assert!(golden.contains("\"pos\": \"12\""), "{}", $file);
    }};
}

#[test]
fn generic_file_headers_match_reference_ffprobe() {
    check!("music_generic", "music_generic.cvg", 22_050, 20, 560, 0, 0x1234_5678);
    check!("LOOPED", "LOOPED.CVG", 22_050, 20, 560, 1, 0x1234_5678);
}

#[test]
fn known_file_headers_match_reference_ffprobe() {
    check!("SELECT1", "SELECT1.CVG", 44_100, 317, 8_876, 0, 549_987);
    check!("CRYS", "CRYS.CVG", 88_200, 1_474, 41_272, 0, 2_495_499);
    check!("DANLOOP1", "DANLOOP1.CVG", 37_800, 3_421, 95_788, 1, 5_684_641);
}
