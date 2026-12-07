// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) 2009 Robert Swain ( rob opendot cl )
// Copyright (c) 2005-2006 Oded Shimon ( ods15 ods15 dyndns org )
// Copyright (c) 2006-2007 Maxim Gavrilov ( maxim.gavrilov gmail com )
// Copyright (c) Stratos Contributors. Modified: serve bounded raw ADTS AAC-LC probes, TS-02.
// Derived from: jellyfin-ffmpeg/libavformat/aacdec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/aac/aacdec_tab.c @ 7250de8375a4

//! Raw ADTS probe using the ADTS header parser and the shared stream-analysis loop.

use crate::adts_header::{self, HEADER_BYTES};
use crate::codec::CodecId;
use crate::malformed::{Error, Result};
use crate::probe::{Container, ProbeResult};
use crate::raw_audio_probe::{self, AudioFrame, AudioShape, RawAudioFormat};
use crate::source::ByteSource;

const UNSUPPORTED: Error = Error::Unsupported("raw ADTS frame outside the AAC-LC subset");
/// The LCM clock set by the ADTS demuxer (`aacdec.c:132–133`).
const CLOCK: u32 = 28_224_000;
/// `adts_aac_probe` scores three or more frames from offset zero at 51 (`aacdec.c:72–73`).
const PROBE_FRAMES: i64 = 3;
const APE_TAG_FOOTER_BYTES: u64 = 32;

pub(crate) fn has_sync(data: &[u8]) -> bool {
    matches!(data, [0xff, second, ..] if second & 0xf6 == 0xf0)
}

fn frame_at(source: &mut dyn ByteSource, offset: u64) -> Result<AudioFrame> {
    let mut bytes = [0; HEADER_BYTES];
    source.read_exact_at(offset, &mut bytes)?;
    if !has_sync(&bytes) {
        return Err(UNSUPPORTED);
    }
    let header = adts_header::parse(&bytes)?;
    // Implicit HE-AAC usually has a lower base rate; PCE, multiple raw blocks, and protected headers are unmodeled.
    if header.object_type != 2
        || !header.crc_absent
        || header.num_aac_frames != 1
        || header.sample_rate < 32_000
        || header.frame_length <= HEADER_BYTES as u32
    {
        return Err(UNSUPPORTED);
    }
    let layout = match header.channel_configuration {
        1 => "mono",
        2 => "stereo",
        3 => "3.0",
        4 => "4.0",
        5 => "5.0",
        6 => "5.1",
        _ => return Err(UNSUPPORTED),
    };
    Ok(AudioFrame {
        shape: AudioShape {
            sample_rate: header.sample_rate,
            channels: u32::from(header.channel_configuration),
            layout,
            samples: header.samples,
        },
        size: header.frame_length,
        bit_rate: header.bit_rate,
    })
}

/// The ADTS demuxer can read metadata from the file tail before it analyses any packets (`aacdec.c:120–125`).
fn has_tail_tag(source: &mut dyn ByteSource) -> Result<bool> {
    if let Some(offset) = source.len().checked_sub(crate::id3v1::ID3V1_TAG_BYTES as u64) {
        let mut signature = [0; 3];
        source.read_exact_at(offset, &mut signature)?;
        if &signature == b"TAG" {
            return Ok(true);
        }
    }
    if let Some(offset) = source.len().checked_sub(APE_TAG_FOOTER_BYTES) {
        let mut signature = [0; 8];
        source.read_exact_at(offset, &mut signature)?;
        return Ok(&signature == b"APETAGEX");
    }
    Ok(false)
}

pub(crate) fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    if has_tail_tag(source)? {
        return Err(Error::Unsupported("raw ADTS with an ID3v1 or APE tag"));
    }
    raw_audio_probe::probe(
        source,
        RawAudioFormat {
            container: Container::Aac,
            codec: CodecId::Aac,
            clock: CLOCK,
            profile: "LC",
            mime_codec: "mp4a.40.2",
            variable_rate: true,
            min_frames: PROBE_FRAMES,
            read_frame: frame_at,
        },
    )
}
