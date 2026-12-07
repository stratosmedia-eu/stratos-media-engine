// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! a text subtitle track re-encoded like Stratos's `-map 0:1 -c:s webvtt|subrip|ass -f webvtt|srt|ass`
//! against the reference. `tests/fixtures/reencode_subs/<name>.mkv|mp4` has the answer for each format as
//! `<name>.webvtt|srt|ass`, or `<name>.<fmt>.refused` when the reference writes nothing. Where the
//! engine serves a file it must equal the answer byte for byte; the files it leaves to the reference are counted.

use sme_media::source::SliceSource;
use sme_media::subtitles::reencode::{Target, reencode_matroska, reencode_matroska_many, reencode_mp4};
use std::path::PathBuf;

fn dir() -> PathBuf {
    PathBuf::from(env!("CARGO_MANIFEST_DIR")).join("tests/fixtures/reencode_subs")
}

const FORMATS: [(&str, Target); 3] = [
    ("webvtt", Target::WebVtt),
    ("srt", Target::SubRip),
    ("ass", Target::Ass),
];

#[test]
fn served_tracks_equal_the_reference() {
    let mut files: Vec<String> = std::fs::read_dir(dir())
        .expect("fixtures")
        .filter_map(|e| e.ok()?.file_name().into_string().ok())
        .filter(|f| f.ends_with(".mkv") || f.ends_with(".mp4"))
        .collect();
    files.sort();
    let (mut served, mut left, mut per_group) = (0, 0, std::collections::BTreeMap::<String, usize>::new());
    for file in &files {
        let data = std::fs::read(dir().join(file)).expect("fixture");
        let name = &file[..file.len() - 4];
        for (ext, target) in FORMATS {
            let got = if file.ends_with(".mkv") {
                reencode_matroska(&mut SliceSource::new(&data), 1, target)
            } else {
                reencode_mp4(&mut SliceSource::new(&data), 1, target)
            };
            let Some(got) = got else {
                left += 1;
                continue;
            };
            let expected = std::fs::read(dir().join(format!("{name}.{ext}")))
                .unwrap_or_else(|_| panic!("{name}.{ext}: served, but the reference refuses"));
            assert_eq!(
                String::from_utf8_lossy(&got),
                String::from_utf8_lossy(&expected),
                "{name}.{ext}"
            );
            served += 1;
            *per_group
                .entry(format!("{}.{ext}", name.split('.').next().unwrap_or("")))
                .or_default() += 1;
        }
    }
    eprintln!("served {served} identical, {left} left to the reference; per input and format: {per_group:?}");
    assert!(served >= 300);
}

/// A SubRip block with line ends inside the cue, as mkvmerge keeps them. The reference's
/// decoder drops every `\r` and ends the text at a blank line; these fixtures are served
/// byte for byte across all three targets: WebVTT (SUB-01a), SubRip (SUB-01b), and ASS (SUB-01c).
#[test]
fn line_ends_inside_subrip_cues_are_served_equal_to_the_reference() {
    let read = |name: &str| std::fs::read(dir().join(name)).expect("fixture");
    for name in [
        "crlf_inside",
        "cr_alone",
        "mixed",
        "trailing",
        "blank_line_cut",
        "space_edges",
        "markup_with_cr",
        "only_crlf",
        "empty_after_cut",
    ] {
        let data = read(&format!("mkv_son01.{name}.mkv"));
        for (ext, target) in FORMATS {
            let got = reencode_matroska(&mut SliceSource::new(&data), 1, target)
                .unwrap_or_else(|| panic!("{name}.{ext} is served"));
            assert_eq!(
                String::from_utf8_lossy(&got),
                String::from_utf8_lossy(&read(&format!("mkv_son01.{name}.{ext}"))),
                "{name}.{ext}"
            );
        }
    }
}

/// A fixture followed by zeros up to `len` bytes: a film-sized file whose subtitle track is the fixture's.
struct Padded<'a> {
    data: &'a [u8],
    len: u64,
}

impl sme_media::source::ByteSource for Padded<'_> {
    fn len(&self) -> u64 {
        self.len
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> sme_media::malformed::Result<()> {
        sme_media::source::check_range(self.len, offset, buf.len() as u64)?;
        for (i, byte) in buf.iter_mut().enumerate() {
            let at = usize::try_from(offset).ok().and_then(|o| o.checked_add(i));
            *byte = at.and_then(|a| self.data.get(a).copied()).unwrap_or(0);
        }
        Ok(())
    }
}

/// 02 (Stratos's fallback shapes, 490 lines): every real film is larger than the 64 MiB the re-encoding
/// used to refuse by file size, so every WebVTT extraction from a film fell back. The limit is on the subtitle bytes
/// held, not on the file.
#[test]
fn a_track_in_a_file_over_64_mib_is_served_as_in_a_small_file() {
    let data = std::fs::read(dir().join("mkv_ass16.ass_basic.mkv")).expect("fixture");
    let small = reencode_matroska(&mut SliceSource::new(&data), 1, Target::WebVtt).expect("served when small");
    let mut big = Padded {
        data: &data,
        len: 200 * 1024 * 1024,
    };
    assert_eq!(reencode_matroska(&mut big, 1, Target::WebVtt), Some(small));
}

/// Counts the bytes read from a slice (over HTTP every byte read is fetched).
struct Counting<'a> {
    inner: SliceSource<'a>,
    read: u64,
}

impl sme_media::source::ByteSource for Counting<'_> {
    fn len(&self) -> u64 {
        self.inner.len()
    }

    fn read_exact_at(&mut self, offset: u64, buf: &mut [u8]) -> sme_media::malformed::Result<()> {
        self.read += buf.len() as u64;
        self.inner.read_exact_at(offset, buf)
    }
}

/// 02 (Stratos 14:45): films with 23 to 27 text tracks are extracted in one run. Each output used to scan the
/// whole file again, so over HTTP a 27-output run read the film 27 times and ran out of the reader's fetch budget; the
/// tracks are now read in one pass, and every output equals the one made alone.
#[test]
fn twenty_seven_outputs_read_the_file_about_once_and_equal_single_runs() {
    let data = std::fs::read(dir().join("mkv_ass16.ass_basic.mkv")).expect("fixture");
    let single = reencode_matroska(&mut SliceSource::new(&data), 1, Target::WebVtt).expect("served alone");
    let mut one = Counting {
        inner: SliceSource::new(&data),
        read: 0,
    };
    reencode_matroska_many(&mut one, &[(1, Target::WebVtt)]).expect("served");
    let wanted: Vec<_> = (0..27)
        .map(|i| (1, if i % 2 == 0 { Target::WebVtt } else { Target::SubRip }))
        .collect();
    let mut many = Counting {
        inner: SliceSource::new(&data),
        read: 0,
    };
    let files = reencode_matroska_many(&mut many, &wanted).expect("served");
    assert_eq!(files.len(), 27);
    assert_eq!(files.first(), Some(&single));
    let srt = reencode_matroska(&mut SliceSource::new(&data), 1, Target::SubRip).expect("srt alone");
    assert_eq!(files.get(1), Some(&srt));
    assert!(
        many.read <= one.read * 2,
        "27 outputs read {} bytes, one output {}",
        many.read,
        one.read
    );
}
