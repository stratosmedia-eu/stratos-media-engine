// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001 Fabrice Bellard
// Copyright (c) 2002-2013 Michael Niedermayer <michaelni@gmx.at>
// Copyright (c) Stratos Contributors. Modified: assemble progressive MPEG-1/2 program-stream video parameters, TS-06.
// Derived from: jellyfin-ffmpeg/libavcodec/mpeg12dec.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavcodec/bsf/extract_extradata.c @ 7250de8375a4

use super::{CLOCK, UNSUPPORTED_VIDEO};
use crate::codec::CodecId;
use crate::malformed::Result;
use crate::mpeg2_sequence::{self, Mpeg2Sequence, next_start_code};
use crate::probe::{Rational, SideData, StreamInfo};

#[derive(Debug)]
pub(super) struct Video {
    seq: Mpeg2Sequence,
    extradata: Vec<u8>,
    // MPEG-1's nominal frame rate and the raw PES duration rate can differ by one field.
    raw_rate: Rational,
}

/// The byte offset interval of a fully delimited picture, including the preceding sequence or GOP header.
#[derive(Debug)]
pub(super) struct Picture {
    pub(super) start: usize,
    pub(super) end: usize,
}

impl Video {
    pub(super) fn parse(data: &[u8], eof: bool) -> Result<(Self, Vec<Picture>)> {
        let seq = mpeg2_sequence::parse(data)?;
        let is_mpeg1 = seq.profile_code.is_none();
        if !seq.progressive_sequence || seq.chroma_format != 1 || (is_mpeg1 && seq.aspect_ratio_code != 1) {
            return Err(UNSUPPORTED_VIDEO);
        }
        let (first, 0xb3) = next_start_code(data, 0, data.len()).ok_or(UNSUPPORTED_VIDEO)? else {
            return Err(UNSUPPORTED_VIDEO);
        };
        if first != 0 {
            return Err(UNSUPPORTED_VIDEO);
        }
        let headers = sequence_headers(data, first)?;
        let raw_rate = if is_mpeg1 {
            Rational {
                num: seq.frame_rate.num * 2,
                den: seq.frame_rate.den,
            }
        } else {
            seq.frame_rate
        };
        let mut start = 0;
        let mut cursor = 0;
        let mut pictures = Vec::new();
        let mut picture = false;
        let mut extension = false;
        let mut has_slice = false;
        while let Some((at, code)) = next_start_code(data, cursor, data.len()) {
            cursor = at + 4;
            if picture && matches!(code, 0x00 | 0xb3 | 0xb8 | 0xb7) {
                if !has_slice || (!is_mpeg1 && !extension) {
                    return Err(UNSUPPORTED_VIDEO);
                }
                pictures.push(Picture { start, end: at });
                start = at;
                picture = false;
                extension = false;
                has_slice = false;
            }
            match code {
                0xb3 if sequence_headers(data, at)? == headers => {}
                0xb8 | 0xb7 => {}
                0x00 => {
                    // Limit the served shape to I/P pictures; B pictures use reordered timing.
                    let kind = (data.get(cursor + 1).ok_or(UNSUPPORTED_VIDEO)? >> 3) & 7;
                    if !matches!(kind, 1 | 2) {
                        return Err(UNSUPPORTED_VIDEO);
                    }
                    picture = true;
                }
                0xb5 if !is_mpeg1 => {
                    let body = data.get(cursor..).ok_or(UNSUPPORTED_VIDEO)?;
                    match body {
                        [header, ..] if !picture && header >> 4 == 1 => {}
                        [header, _, mode, flags, progressive, ..]
                            if picture
                                && !extension
                                && header >> 4 == 8
                                && mode & 3 == 3
                                && flags & 2 == 0
                                && progressive & 0x80 != 0 =>
                        {
                            extension = true;
                        }
                        _ => return Err(UNSUPPORTED_VIDEO),
                    }
                }
                1..=0xaf if picture => has_slice = true,
                _ => return Err(UNSUPPORTED_VIDEO),
            }
        }
        if eof && picture && has_slice && (is_mpeg1 || extension) {
            pictures.push(Picture { start, end: data.len() });
        }
        if pictures.len() < 5 {
            return Err(UNSUPPORTED_VIDEO);
        }
        Ok((
            Self {
                seq,
                extradata: headers.to_vec(),
                raw_rate,
            },
            pictures,
        ))
    }

    pub(super) fn codec(&self) -> CodecId {
        if self.seq.profile_code.is_none() {
            CodecId::Mpeg1Video
        } else {
            CodecId::Mpeg2Video
        }
    }

    pub(super) fn frame_step(&self) -> i64 {
        self.step(self.seq.frame_rate)
    }

    pub(super) fn raw_step(&self) -> i64 {
        self.step(self.raw_rate)
    }

    fn step(&self, rate: Rational) -> i64 {
        (CLOCK * rate.den as i64) / rate.num as i64
    }

    pub(super) fn stream_bit_rate(&self) -> Option<u64> {
        (self.seq.profile_code.is_none()).then_some(self.seq.bit_rate)
    }

    pub(super) fn apply(&self, stream: &mut StreamInfo) -> Result<()> {
        let seq = self.seq;
        let is_mpeg1 = seq.profile_code.is_none();
        let (sar, dar) = if seq.aspect_ratio_code == 1 {
            let (num, den) =
                crate::video::y4m::reduce(u64::from(seq.width), u64::from(seq.height)).ok_or(UNSUPPORTED_VIDEO)?;
            (
                Rational { num: 1, den: 1 },
                Rational {
                    num: u64::from(num),
                    den: u64::from(den),
                },
            )
        } else {
            (
                seq.sample_aspect_ratio,
                seq.display_aspect_ratio.ok_or(UNSUPPORTED_VIDEO)?,
            )
        };
        let extra = stream.ffprobe_extra.as_mut().ok_or(UNSUPPORTED_VIDEO)?;
        extra.coded_size = Some((0, 0));
        extra.has_b_frames = Some(u32::from(!seq.low_delay));
        extra.chroma_location = Some(if is_mpeg1 { "center" } else { "left" });
        extra.extradata_size = self.extradata.len();
        stream.width = Some(u32::from(seq.width));
        stream.height = Some(u32::from(seq.height));
        stream.pix_fmt = Some("yuv420p".to_owned());
        stream.level = Some(seq.level.map_or(-99, i32::from));
        stream.profile = seq.profile_name().map(str::to_owned);
        stream.r_frame_rate = Some(self.raw_rate);
        stream.avg_frame_rate = Some(seq.frame_rate);
        stream.sample_aspect_ratio = Some(sar);
        stream.display_aspect_ratio = Some(dar);
        stream.color_range = Some("tv");
        stream.field_order = Some("progressive");
        let max_bit_rate = if is_mpeg1 || seq.bit_rate == 0x3ffff * 400 {
            0
        } else {
            seq.bit_rate
        };
        stream.side_data.push(SideData::CpbProperties {
            max_bit_rate,
            buffer_size: seq.vbv_buffer_size,
        });
        stream.codec_private.clone_from(&self.extradata);
        Ok(())
    }
}

/// Keep the sequence and its immediately following extensions (`extract_extradata_mpeg12`).
fn sequence_headers(data: &[u8], start: usize) -> Result<&[u8]> {
    let mut cursor = start + 4;
    while let Some((at, code)) = next_start_code(data, cursor, data.len()) {
        if code != 0xb5 {
            return data.get(start..at).ok_or(UNSUPPORTED_VIDEO);
        }
        cursor = at + 4;
    }
    Err(UNSUPPORTED_VIDEO)
}
