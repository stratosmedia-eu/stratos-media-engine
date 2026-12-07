// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The raw DFPWM stream declaration against the pinned reference ffprobe 8.1.3-1 on files its muxer wrote (`ffmpeg -f dfpwm`,
//! The goldens are the `ffprobe` values with the options given on the command line (`-sample_rate`, `-ch_layout`).

use sme_media::dfpwm_header::{InvalidOption, header};

#[test]
fn mono_48k_file_matches_the_reference_probe() {
    // ffprobe -sample_rate 48000 -ch_layout mono: channels=1, bit_rate=48000, duration_ts=4800 (600 bytes * 8 samples)
    let bytes = include_bytes!("fixtures/dfpwm/ref_mono_48k.dfpwm");
    let stream = header(48_000, 1).unwrap();
    assert_eq!(stream.bit_rate, 48_000);
    assert_eq!(bytes.len() * 8 / usize::try_from(stream.channels).unwrap(), 4800);
}

#[test]
fn stereo_8k_file_matches_the_reference_probe() {
    // ffprobe -sample_rate 8000 -ch_layout stereo: channels=2, bit_rate=16000, duration_ts=2400
    let bytes = include_bytes!("fixtures/dfpwm/ref_stereo_8k.dfpwm");
    let stream = header(8_000, 2).unwrap();
    assert_eq!(stream.bit_rate, 16_000);
    assert_eq!(bytes.len() * 8 / usize::try_from(stream.channels).unwrap(), 2400);
}

#[test]
fn refused_options_are_the_references_refusals() {
    assert_eq!(header(0, 1), Err(InvalidOption::SampleRate));
    assert_eq!(header(2_147_483_647, 1).map(|s| s.sample_rate), Ok(2_147_483_647));
    assert_eq!(header(48_000, 0), Err(InvalidOption::Channels));
}
