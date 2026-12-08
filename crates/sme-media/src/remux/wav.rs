// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: ported the mono PCM WAV mux to Rust, 2026-12-08.
// Derived from: ffmpeg/libavformat/wavenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/riffenc.c @ 1041abdc962f
// Derived from: ffmpeg/libavformat/mux.c @ 1041abdc962f

//! The seekable RIFF/WAVE output of the fingerprinting command.

use crate::riff::info::INFO_CONV;
use std::collections::BTreeMap;
use std::io::{self, Seek, SeekFrom, Write};

/// The sample clock of the mono PCM stream.
pub const SAMPLE_RATE: u32 = 11_025;
const ENCODER: &str = "Lavf62.12.103";
const MAX_INFO_BYTES: usize = 1 << 20;
const RIFF_TAGS: &[&str] = &[
    "IARL", "IART", "IAS1", "IAS2", "IAS3", "IAS4", "IAS5", "IAS6", "IAS7", "IAS8", "IAS9", "ICMS", "ICMT", "ICOP",
    "ICRD", "ICRP", "IDIM", "IDPI", "IENG", "IGNR", "IKEY", "ILGT", "ILNG", "IMED", "INAM", "IPLT", "IPRD", "IPRT",
    "ITRK", "ISBJ", "ISFT", "ISHP", "ISMP", "ISRC", "ISRF", "ITCH",
];

/// Checked RIFF INFO bytes, prepared before the output is opened.
pub struct WavInfo(Vec<u8>);

impl WavInfo {
    /// Converts the file's metadata and sets the standard encoder tag.
    ///
    /// # Errors
    /// The RIFF INFO payload exceeds 1 MiB.
    pub fn new(tags: &[(String, String)]) -> io::Result<Self> {
        let mut entries = BTreeMap::new();
        for (key, value) in tags {
            let native = INFO_CONV
                .iter()
                .find(|(_, generic)| key.eq_ignore_ascii_case(generic))
                .map_or(key.as_str(), |&(native, _)| native);
            if RIFF_TAGS.contains(&native) {
                entries.insert(native, value.as_str());
            }
        }
        entries.insert("ISFT", ENCODER);
        let mut info = b"INFO".to_vec();
        for (tag, value) in entries {
            let value = value.split('\0').next().unwrap_or("").as_bytes();
            if value.is_empty() {
                continue;
            }
            if value.len() > MAX_INFO_BYTES || info.len() + value.len() + 10 > MAX_INFO_BYTES {
                return Err(io::Error::other("WAV INFO exceeds the metadata size limit"));
            }
            let length = value.len() + 1;
            info.extend_from_slice(tag.as_bytes());
            info.extend_from_slice(&(length as u32).to_le_bytes());
            info.extend_from_slice(value);
            info.resize(info.len() + 1 + length % 2, 0);
        }
        Ok(Self(info))
    }
}

/// A mono PCM S16LE RIFF/WAVE file.
pub struct WavWriter<W> {
    sink: W,
    bytes: u32,
    data_start: u64,
}

impl<W: Write + Seek> WavWriter<W> {
    /// Writes the PCM format and the reference encoder identification.
    ///
    /// # Errors
    /// The output could not be written.
    pub fn new(mut sink: W, WavInfo(info): WavInfo) -> io::Result<Self> {
        sink.write_all(b"RIFF\xff\xff\xff\xffWAVEfmt ")?;
        sink.write_all(&16_u32.to_le_bytes())?;
        sink.write_all(b"\x01\0\x01\0")?; // PCM, mono
        sink.write_all(&SAMPLE_RATE.to_le_bytes())?;
        sink.write_all(&(2 * SAMPLE_RATE).to_le_bytes())?;
        sink.write_all(b"\x02\0\x10\0")?; // byte alignment, sample width
        sink.write_all(b"LIST")?;
        sink.write_all(&(info.len() as u32).to_le_bytes())?;
        sink.write_all(&info)?;
        sink.write_all(b"data\0\0\0\0")?;
        Ok(Self {
            sink,
            bytes: 0,
            data_start: 52 + info.len() as u64,
        })
    }

    /// Appends PCM samples to the data chunk.
    ///
    /// # Errors
    /// The samples exceed the RIFF size limit or the output could not be written.
    pub fn samples(&mut self, pcm: &[i16]) -> io::Result<()> {
        let bytes = u32::try_from(pcm.len())
            .ok()
            .and_then(|len| len.checked_mul(2))
            .and_then(|len| self.bytes.checked_add(len))
            .filter(|&len| u64::from(len) + self.data_start - 8 <= u64::from(u32::MAX))
            .ok_or_else(|| io::Error::other("PCM exceeds the RIFF size limit"))?;
        let mut block = [0; 4096];
        for samples in pcm.chunks(block.len() / 2) {
            for (dst, sample) in block.chunks_exact_mut(2).zip(samples) {
                dst.copy_from_slice(&sample.to_le_bytes());
            }
            let encoded = block
                .get(..samples.len() * 2)
                .ok_or_else(|| io::Error::other("invalid PCM block size"))?;
            self.sink.write_all(encoded)?;
        }
        self.bytes = bytes;
        Ok(())
    }

    /// Patches the sizes at the end of the run and flushes the file.
    ///
    /// # Errors
    /// The output could not be sought or written.
    pub fn finish(mut self) -> io::Result<()> {
        let end = self.data_start + u64::from(self.bytes);
        self.sink.seek(SeekFrom::Start(self.data_start - 4))?;
        self.sink.write_all(&self.bytes.to_le_bytes())?;
        self.sink.seek(SeekFrom::Start(4))?;
        self.sink.write_all(&((end - 8) as u32).to_le_bytes())?;
        self.sink.seek(SeekFrom::Start(end))?;
        self.sink.flush()
    }
}
