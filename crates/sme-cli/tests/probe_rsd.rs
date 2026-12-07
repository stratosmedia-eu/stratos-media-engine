// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! GameCube RSD: every RSD fixture with a golden is answered byte for byte as the reference
//! ffprobe prints it; a file with an invalid header or unsupported channel count goes to ffprobe.

use sme_cli::probe_json::{InputFile, Sections, missing_fields, write_json};
use std::io::Cursor;
use std::path::{Path, PathBuf};

const ALL: Sections = Sections {
    streams: true,
    chapters: true,
    format: true,
};

fn fixtures() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../sme-media/tests/fixtures/rsd")
}

fn golden(name: &str) -> String {
    let path = Path::new(env!("CARGO_MANIFEST_DIR"))
        .join("../../corpus/golden/fixtures-ffprobe")
        .join(format!("{name}.json"));
    std::fs::read_to_string(path).expect("golden")
}

/// The goldens keep ffprobe's four-space indentation; both sides are compared in two-space form.
fn two_spaces(text: &str) -> String {
    let mut out = String::new();
    let unit = text
        .lines()
        .nth(1)
        .map_or(2, |l| l.len() - l.trim_start_matches(' ').len())
        .max(1);
    for line in text.lines() {
        let body = line.trim_start_matches(' ');
        out.push_str(&" ".repeat((line.len() - body.len()) / unit * 2));
        out.push_str(body);
        out.push('\n');
    }
    out.replace("[\n\n  ]", "[]")
}

#[test]
fn rsd_fixtures_are_answered_exactly_as_the_reference_prints_them() {
    for name in [
        "pcm_s16le_stereo_44k.rsd",
        "pcm_s16be_mono_22k.rsd",
        "adpcm_thp_stereo_32k.rsd",
        "adpcm_thp_le_mono_32k.rsd",
        "adpcm_psx_stereo_44k.rsd",
        "adpcm_ima_rad_stereo_22k.rsd",
        "adpcm_ima_wav_stereo_22k.rsd",
        "no_data.rsd",
    ] {
        let path = fixtures().join(name);
        let result = sme_media::probe_reader(std::fs::File::open(&path).expect("fixture")).expect("served");
        let missing = missing_fields(&result, ALL);
        assert!(
            missing.is_empty(),
            "{name}: the gate refuses a served file: {missing:?}"
        );
        let size = std::fs::metadata(&path).expect("size").len();
        let ours = two_spaces(&write_json(&result, ALL, InputFile { filename: name, size }));
        assert_eq!(ours.trim_end(), two_spaces(&golden(name)).trim_end(), "{name}");
    }
}

#[test]
fn an_unsupported_channel_count_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("bad_channels.rsd")).expect("fixture");
    match sme_media::probe_reader(Cursor::new(bytes)) {
        Err(sme_media::Error::Malformed(_)) => {}
        Err(sme_media::Error::Unsupported(text)) => assert!(text.contains("channel"), "{text}"),
        other => panic!("expected a fallback, got {other:?}"),
    }
}

#[test]
fn a_cut_header_is_left_to_ffprobe() {
    let bytes = std::fs::read(fixtures().join("cut_header.rsd")).expect("fixture");
    assert!(matches!(
        sme_media::probe_reader(Cursor::new(bytes)),
        Err(sme_media::Error::Unsupported(_))
    ));
}

/// A header followed by zeros up to `len` bytes, so a file near 2 GiB needs no disk.
struct Padded {
    head: Vec<u8>,
    len: u64,
}

impl sme_media::source::ByteSource for Padded {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> sme_media::malformed::Result<()> {
        sme_media::source::check_range(self.len, offset, buf.len() as u64)?;
        for (i, byte) in buf.iter_mut().enumerate() {
            let at = usize::try_from(offset).ok().and_then(|o| o.checked_add(i));
            *byte = at.and_then(|a| self.head.get(a).copied()).unwrap_or(0);
        }
        Ok(())
    }
}

fn header(tag: &[u8; 4], rate: u32, start: Option<u32>) -> Vec<u8> {
    let mut head = b"RSD3".to_vec();
    head.extend_from_slice(tag);
    for word in [1u32, 16, rate, 0] {
        head.extend_from_slice(&word.to_le_bytes());
    }
    if let Some(start) = start {
        head.extend_from_slice(&start.to_le_bytes());
        head.extend_from_slice(&[0; 32]);
    }
    head
}

/// Review: `av_get_audio_frame_duration2` returns a C `int`, so the reference prints a duration of 0 (and no
/// format duration) when the ADPCM sample count does not fit; SME printed the full count.
#[test]
fn an_adpcm_sample_count_above_int_max_is_zero_as_the_reference_prints_it() {
    for (tag, start) in [(b"VAG ", None), (b"RADP", None), (b"XADP", None), (b"GADP", Some(0x40))] {
        let head = header(tag, 44100, start);
        let data_start = u64::from(start.unwrap_or(0x800));
        let mut source = Padded {
            head,
            len: data_start + 0x7FFF_FFF0,
        };
        let result = sme_media::probe(&mut source).expect("served");
        let extra = result.streams[0].ffprobe_extra.as_ref().expect("extra");
        assert_eq!(extra.duration_ts, Some(0), "{tag:?}");
        assert_eq!(result.format.duration, None, "{tag:?}");
    }
}

/// Review: the sample rate is a C `int` in the reader; above `i32::MAX` it is negative and the reference
/// refuses the file, so SME leaves it to ffprobe.
#[test]
fn a_sample_rate_above_the_readers_int_is_left_to_ffprobe() {
    let mut head = header(b"PCM ", 0x8000_0000, Some(0x20));
    head.resize(0x20 + 1000, 0);
    assert!(matches!(
        sme_media::probe_reader(Cursor::new(head)),
        Err(sme_media::Error::Unsupported(_))
    ));
}
