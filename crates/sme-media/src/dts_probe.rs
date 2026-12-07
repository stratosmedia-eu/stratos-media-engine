// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2008 Benjamin Larsson
// Copyright (c) 2001 Fabrice Bellard
// Copyright (c) 2005 Alex Beregszaszi
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: serve bounded raw DTS core probes, TS-02.
// Derived from: jellyfin-ffmpeg/libavformat/dtsdec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/rawdec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/options.c @ 7250de8375a4

//! Raw big-endian DTS core probe using the core header parser and the shared analysis loop.

use crate::codec::CodecId;
use crate::dts_header::{self, CORE_HEADER_BYTES, CORE_SYNC_WORD};
use crate::malformed::{Error, Result};
use crate::probe::{Container, ProbeResult};
use crate::raw_audio_probe::{self, AudioFrame, AudioShape, RawAudioFormat};
use crate::source::ByteSource;

const UNSUPPORTED: Error = Error::Unsupported("raw DTS frame outside the constant-rate core subset");
/// The initial part of a DTS probe buffer skipped by `dts_probe` (`dtsdec.c:44`).
const SCORE_SKIP: usize = 4096;
/// Probe buffer sizes large enough to hold several complete DTS core frames after `SCORE_SKIP`.
const SCORE_WINDOWS: [usize; 4] = [8192, 16384, 32768, 65536];
/// The default stream time base (`options.c:294`, used by `ff_raw_audio_read_header`).
const CLOCK: u32 = 90_000;

pub(crate) fn has_sync(data: &[u8]) -> bool {
    data.starts_with(&CORE_SYNC_WORD.to_be_bytes())
}

fn frame_at(source: &mut dyn ByteSource, offset: u64) -> Result<AudioFrame> {
    let mut bytes = [0; CORE_HEADER_BYTES];
    source.read_exact_at(offset, &mut bytes)?;
    let header = dts_header::parse(&bytes)?;
    if header.extension_audio_present || header.frame_size % 2 != 0 {
        return Err(UNSUPPORTED);
    }
    Ok(AudioFrame {
        shape: AudioShape {
            sample_rate: header.sample_rate,
            channels: u32::from(header.channels),
            layout: header.core_layout().ok_or(UNSUPPORTED)?,
            samples: header.samples_per_frame,
        },
        size: header.frame_size,
        bit_rate: header.bit_rate.ok_or(UNSUPPORTED)?,
    })
}

/// `dtsdec.c:44–55,87–131`: require at least four same-rate markers with the expected density and a non-PCM byte pattern.
/// The served subset uses only the canonical big-endian core marker. Other DTS forms go to ffprobe.
fn sufficient_score(data: &[u8]) -> Option<bool> {
    let mut markers = [0usize; 16];
    let mut sum = 0usize;
    let mut diff = 0u64;
    let mut diff_count = 1u64;
    for pos in (SCORE_SKIP..data.len().saturating_sub(2)).step_by(2) {
        let word = i16::from_le_bytes(data.get(pos..pos + 2)?.try_into().ok()?);
        let earlier = i16::from_le_bytes(data.get(pos - 4..pos - 2)?.try_into().ok()?);
        if word != 0 || earlier != 0 {
            diff += u64::from((i32::from(word) - i32::from(earlier)).unsigned_abs());
            diff_count += 1;
        }
        if pos == SCORE_SKIP {
            continue;
        }
        let bytes = data.get(pos - 2..)?;
        if has_sync(bytes) && bytes.get(4).is_some_and(|byte| byte & 0xfc == 0xfc) && dts_header::parse(bytes).is_ok() {
            // sfreq is the four-bit field after sync, frame flags, size and AMODE (`dca.c:106`).
            let rate_code = usize::from(bytes.get(8)? >> 2 & 0x0f);
            let count = markers.get_mut(rate_code)?;
            *count += 1;
            sum += 1;
        }
    }
    let best = markers.into_iter().max()?;
    Some(best > 3 && data.len() / best < 32 * 1024 && best * 4 > sum * 3 && diff / diff_count > 600)
}

fn has_probe_score(source: &mut dyn ByteSource) -> Result<bool> {
    let mut data = Vec::new();
    for bound in SCORE_WINDOWS {
        let count = usize::try_from(source.len().min(bound as u64)).unwrap_or(bound);
        let start = data.len();
        data.resize(count, 0);
        let dest = data.get_mut(start..).unwrap_or_default();
        source.read_exact_at(start as u64, dest)?;
        if sufficient_score(&data) == Some(true) {
            return Ok(true);
        }
        if count as u64 == source.len() {
            break;
        }
    }
    Ok(false)
}

pub(crate) fn probe(source: &mut dyn ByteSource) -> Result<ProbeResult> {
    if !has_probe_score(source)? {
        return Err(Error::Unsupported("raw DTS below the supported probe score"));
    }
    raw_audio_probe::probe(
        source,
        RawAudioFormat {
            container: Container::Dts,
            codec: CodecId::Dts,
            clock: CLOCK,
            profile: "DTS",
            mime_codec: "",
            variable_rate: false,
            min_frames: 1,
            read_frame: frame_at,
        },
    )
}
