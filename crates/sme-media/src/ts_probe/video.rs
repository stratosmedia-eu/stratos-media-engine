// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: MPEG-TS parameter extraction and frame timing.
// Derived from: jellyfin-ffmpeg/libavcodec/bsf/extract_extradata.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/libavformat/demux.c @ 7250de8375a4

//! H.264, HEVC and MPEG-2 transport-stream analysis for one progressive picture per PES.

use super::CLOCK;
use crate::codec_config;
use crate::malformed::{Error, Result};
use crate::probe::{Rational, StreamInfo, StreamKind};
use crate::video_signal::{self, ContainerVideo};

const UNSUPPORTED: Error =
    Error::Unsupported("MPEG-TS video access units, parameters or frame timing outside the supported subset");

#[derive(Clone, Copy, PartialEq, Eq)]
pub(crate) enum Encoding {
    Avc,
    Hevc,
    Mpeg2,
}

pub(crate) struct Video {
    encoding: Encoding,
    config: Vec<u8>,
    parameters: Option<Parameters>,
    first_dts: Option<i64>,
    last_dts: Option<i64>,
    presentation: Vec<i64>,
    presentation_before_decode: bool,
}

impl Video {
    pub(crate) fn new(encoding: Encoding) -> Self {
        Self {
            encoding,
            config: Vec::new(),
            parameters: None,
            first_dts: None,
            last_dts: None,
            presentation: Vec::new(),
            presentation_before_decode: false,
        }
    }

    pub(super) fn feed(&mut self, data: &[u8], pts: i64, dts: i64) -> Result<i64> {
        let sets = if self.encoding == Encoding::Mpeg2 {
            mpeg2_headers(data)?.to_vec()
        } else {
            self.annex_b_headers(data)?
        };
        if sets.is_empty() && self.config.is_empty() {
            return Err(UNSUPPORTED);
        }
        if !sets.is_empty() {
            if self.config.is_empty() {
                self.parameters = Some(match self.encoding {
                    Encoding::Avc => avc_parameters(&sets)?,
                    Encoding::Hevc => hevc_parameters(&sets)?,
                    Encoding::Mpeg2 => mpeg2_parameters(&sets)?,
                });
                self.config = sets;
            } else if self.config != sets {
                return Err(Error::Unsupported("MPEG-TS video parameter sets changed"));
            }
        }
        let period = self.period()?;
        let first = *self.first_dts.get_or_insert(dts);
        if frame_index(period, first, dts) != Some(self.presentation.len() as i128) {
            return Err(Error::Unsupported("MPEG-TS video DTS does not follow its frame period"));
        }
        self.last_dts = Some(dts);
        self.presentation.push(pts);
        self.presentation_before_decode |= pts < dts;
        // compute_pkt_fields rounds a synthesized packet duration down, even when DTS steps alternate.
        Ok((period.num / period.den) as i64)
    }

    fn period(&self) -> Result<Rational> {
        let (units, scale) = self.parameters.as_ref().ok_or(UNSUPPORTED)?.timing;
        if units == 0 || scale == 0 {
            return Err(UNSUPPORTED);
        }
        let divisor = if self.encoding == Encoding::Avc { 2 } else { 1 };
        Ok(Rational {
            num: CLOCK as u64 * divisor * u64::from(units),
            den: u64::from(scale),
        })
    }

    pub(crate) fn annex_b_headers(&self, data: &[u8]) -> Result<Vec<u8>> {
        let hevc = self.encoding == Encoding::Hevc;
        let starts = crate::avc_annexb::start_codes(data);
        let mut sets = Vec::new();
        let mut pictures = 0;
        let mut aud = 0;
        for (index, &(start, prefix)) in starts.iter().enumerate() {
            let end = starts.get(index + 1).map_or(data.len(), |&(at, size)| at + size - 3);
            let nal = data.get(start + prefix..end).ok_or(UNSUPPORTED)?;
            let (_, _, raw_size) = crate::nal_split::extract_nal(nal, nal.len());
            let Some(nal) = nal.get(..raw_size) else {
                return Err(UNSUPPORTED);
            };
            let head = nal
                .first()
                .copied()
                .filter(|head| head & 0x80 == 0)
                .ok_or(UNSUPPORTED)?;
            let (kind, header) = if hevc {
                let second = nal.get(1).copied().ok_or(UNSUPPORTED)?;
                if head & 1 != 0 || second >> 3 != 0 || second & 7 == 0 {
                    return Err(UNSUPPORTED);
                }
                ((head >> 1) & 63, 2)
            } else {
                (head & 31, 1)
            };
            match (hevc, kind) {
                (false, 1 | 5) => pictures += 1,
                (true, 0..=31) if nal.get(header).is_some_and(|byte| byte & 0x80 != 0) => pictures += 1,
                (false, 9) | (true, 35) => aud += 1,
                (false, 7 | 8) | (true, 32..=34) => {
                    if pictures != 0 {
                        return Err(UNSUPPORTED);
                    }
                    sets.extend_from_slice(&[0, 0, 1]);
                    sets.extend_from_slice(nal);
                }
                (false, 6) | (true, 39 | 40) if unregistered_user_data(nal, header) => {}
                _ => return Err(Error::Unsupported("MPEG-TS unsupported video NAL unit")),
            }
        }
        if pictures != 1 || aud != 1 {
            return Err(Error::Unsupported(
                "MPEG-TS video PES does not carry one AUD and one picture",
            ));
        }
        Ok(sets)
    }

    pub(super) fn end_packet_duration(&self, data: &[u8]) -> Result<i64> {
        let later = if self.encoding == Encoding::Mpeg2 {
            mpeg2_headers(data)?.to_vec()
        } else {
            self.annex_b_headers(data)?
        };
        if !later.is_empty() && self.config != later {
            return Err(UNSUPPORTED);
        }
        let period = self.period()?;
        Ok((period.num / period.den) as i64)
    }

    pub(super) fn apply(mut self, stream: &mut StreamInfo, complete: bool) -> Result<()> {
        if self.presentation.len() < 5 {
            return Err(UNSUPPORTED);
        }
        let period = self.period()?;
        self.presentation.sort_unstable();
        let first = *self.presentation.first().ok_or(UNSUPPORTED)?;
        let last_dts = i128::from(self.last_dts.ok_or(UNSUPPORTED)?);
        let mut previous = 0;
        for &pts in self.presentation.iter().skip(1) {
            let frame = frame_index(period, first, pts).ok_or(UNSUPPORTED)?;
            let next = previous + 1;
            // A probe that stops mid-GOP can omit presentation times not yet due in decode order.
            let expected = i128::from(first) * i128::from(period.den) + next * i128::from(period.num);
            let pending = !complete
                && !self.presentation_before_decode
                && frame > next
                && expected > (last_dts + 1) * i128::from(period.den);
            if frame != next && !pending {
                return Err(Error::Unsupported("MPEG-TS video presentation times have a gap"));
            }
            previous = frame;
        }
        let params = self.parameters.ok_or(UNSUPPORTED)?;
        let (width, height) = params.size;
        let color = params.color;
        if !color.known {
            return Err(UNSUPPORTED);
        }
        let (num, den) = crate::video::y4m::reduce(CLOCK as u64 * period.den, period.num).ok_or(UNSUPPORTED)?;
        let rate = Rational {
            num: u64::from(num),
            den: u64::from(den),
        };
        let extra = stream.ffprobe_extra.as_mut().ok_or(UNSUPPORTED)?;
        extra.mime_codec_string = params.mime;
        extra.coded_size = Some(params.coded);
        extra.has_b_frames = Some(params.reorder);
        extra.chroma_location = [
            "unspecified",
            "left",
            "center",
            "topleft",
            "top",
            "bottomleft",
            "bottom",
        ]
        .get(usize::from(params.chroma))
        .copied()
        .filter(|&name| name != "unspecified");
        extra.extradata_size = self.config.len();
        stream.kind = StreamKind::Video;
        stream.profile = Some(params.profile.to_owned());
        stream.width = Some(width);
        stream.height = Some(height);
        stream.pix_fmt = Some(params.pix_fmt.to_owned());
        stream.level = Some(params.level);
        stream.bits_per_raw_sample = (self.encoding == Encoding::Avc).then_some(8);
        stream.nal_length_size = (self.encoding == Encoding::Avc).then_some(0);
        stream.r_frame_rate = Some(rate);
        stream.avg_frame_rate = Some(rate);
        stream.sample_aspect_ratio = color.sample_aspect_ratio;
        stream.display_aspect_ratio = color.display_aspect_ratio;
        stream.field_order = if self.encoding == Encoding::Hevc {
            None
        } else {
            color.field_order
        };
        stream.color_range = color.color_range;
        stream.color_space = color.color_space;
        stream.color_transfer = color.color_transfer;
        stream.color_primaries = color.color_primaries;
        if let Some(cpb) = params.cpb {
            stream.side_data.push(cpb);
        }
        stream.codec_private = self.config;
        Ok(())
    }
}

/// Resolves timestamps on an integral or fractional CFR grid, allowing one tick for timestamp rounding.
fn frame_index(period: Rational, origin: i64, timestamp: i64) -> Option<i128> {
    let ticks = i128::from(timestamp.checked_sub(origin)?);
    let num = i128::from(period.num);
    let den = i128::from(period.den);
    let scaled = ticks * den;
    let index = (scaled + num / 2) / num;
    (scaled >= 0 && (index * num - scaled).abs() <= den).then_some(index)
}

struct Parameters {
    timing: (u32, u32),
    size: (u32, u32),
    coded: (u32, u32),
    color: video_signal::VideoSignal,
    chroma: u8,
    reorder: u32,
    level: i32,
    profile: &'static str,
    pix_fmt: &'static str,
    mime: String,
    cpb: Option<crate::probe::SideData>,
}

fn avc_parameters(data: &[u8]) -> Result<Parameters> {
    let avcc = crate::avc_annexb::avcc_from_annexb(data)?;
    let shape = codec_config::parse_avc(&avcc).ok_or(UNSUPPORTED)?;
    let sps = crate::h264_sps::sps_of_avcc(&avcc).ok().flatten().ok_or(UNSUPPORTED)?;
    let vui = sps.vui.ok_or(UNSUPPORTED)?;
    if !sps.frame_mbs_only || vui.pic_struct_present || shape.pix_fmt != Some("yuv420p") {
        return Err(UNSUPPORTED);
    }
    let (width, height) = sps.display_size;
    let [profile, constraints, level] = avcc.get(1..4).ok_or(UNSUPPORTED)? else {
        return Err(UNSUPPORTED);
    };
    Ok(Parameters {
        timing: vui.timing.ok_or(UNSUPPORTED)?,
        size: sps.display_size,
        coded: sps.display_size,
        color: video_signal::h264(ContainerVideo::default(), Some(sps), width, height),
        chroma: vui.chroma_location,
        reorder: vui.num_reorder_frames.ok_or(UNSUPPORTED)?,
        level: i32::from(*level),
        profile: shape.profile.ok_or(UNSUPPORTED)?,
        pix_fmt: "yuv420p",
        mime: format!("avc1.{profile:02x}{constraints:02x}{level:02x}"),
        cpb: None,
    })
}

fn hevc_parameters(data: &[u8]) -> Result<Parameters> {
    let starts = crate::avc_annexb::start_codes(data);
    let [(vps, vps_prefix), (sps, prefix), (pps, pps_prefix)] = starts.as_slice() else {
        return Err(UNSUPPORTED);
    };
    if !matches!(data.get(vps + vps_prefix), Some(head) if head >> 1 == 32)
        || !matches!(data.get(pps + pps_prefix), Some(head) if head >> 1 == 34)
    {
        return Err(UNSUPPORTED);
    }
    let sps =
        crate::hevc_sps::parse_sps_nal(data.get(sps + prefix..*pps).ok_or(UNSUPPORTED)?).map_err(|_| UNSUPPORTED)?;
    let vui = sps.vui.ok_or(UNSUPPORTED)?;
    let (profile, pix_fmt) = match (sps.profile, sps.chroma_format_idc, sps.bit_depth) {
        (1, 1, 8) => ("Main", "yuv420p"),
        (2, 1, 10) => ("Main 10", "yuv420p10le"),
        _ => return Err(UNSUPPORTED),
    };
    let (width, height) = sps.display_size;
    Ok(Parameters {
        timing: vui.common.timing.ok_or(UNSUPPORTED)?,
        size: sps.display_size,
        coded: (sps.width, sps.height),
        color: video_signal::hevc(ContainerVideo::default(), Some(sps), width, height),
        chroma: vui.common.chroma_location,
        reorder: sps.num_reorder_pics,
        level: i32::try_from(sps.level).map_err(|_| UNSUPPORTED)?,
        profile,
        pix_fmt,
        mime: String::new(),
        cpb: None,
    })
}

/// MPEG-2 progressive frames with invariant sequence headers and an unspecified VBV delay.
/// The first start code after the sequence and its extensions terminates extradata
/// (extract_extradata.c:480–506).
fn mpeg2_headers(data: &[u8]) -> Result<&[u8]> {
    let mut config = None;
    let mut sequence = false;
    let mut picture = false;
    let mut picture_extension = false;
    for (at, prefix) in crate::avc_annexb::start_codes(data) {
        let Some((&code, body)) = data.get(at + prefix..).and_then(|unit| unit.split_first()) else {
            return Err(UNSUPPORTED);
        };
        if sequence && config.is_none() && code != 0xb3 && code != 0xb5 {
            config = Some(data.get(..at + prefix - 3).ok_or(UNSUPPORTED)?);
        }
        match code {
            0xb3 if at == 0 && !sequence => sequence = true,
            0xb5 if body.first().is_some_and(|v| v >> 4 == 1) && sequence && !picture => {}
            0xb8 if !picture => {}
            0x00 if !picture && matches!(body, [_, b, 0xff, d, ..] if b & 7 == 7 && d >> 3 == 31) => {
                picture = true;
            }
            0xb5 if picture
                && !picture_extension
                && matches!(body, [ext, _, mode, flags, progressive, ..]
                    if ext >> 4 == 8 && mode & 3 == 3 && flags & 2 == 0 && progressive & 0x80 != 0) =>
            {
                picture_extension = true;
            }
            1..=0xaf if picture_extension => {}
            _ => return Err(UNSUPPORTED),
        }
    }
    if !picture || !picture_extension {
        return Err(UNSUPPORTED);
    }
    Ok(config.unwrap_or_default())
}

fn mpeg2_parameters(data: &[u8]) -> Result<Parameters> {
    let seq = crate::mpeg2_sequence::parse(data)?;
    if !seq.progressive_sequence || seq.chroma_format != 1 {
        return Err(UNSUPPORTED);
    }
    let size = (u32::from(seq.width), u32::from(seq.height));
    let (sar, dar) = if seq.aspect_ratio_code == 1 {
        let (num, den) = crate::video::y4m::reduce(u64::from(size.0), u64::from(size.1)).ok_or(UNSUPPORTED)?;
        (
            Rational { num: 1, den: 1 },
            Rational {
                num: u64::from(num),
                den: u64::from(den),
            },
        )
    } else {
        (seq.sample_aspect_ratio, seq.display_aspect_ratio.ok_or(UNSUPPORTED)?)
    };
    let max_bit_rate = if seq.bit_rate == 0x3ffff * 400 { 0 } else { seq.bit_rate };
    Ok(Parameters {
        timing: (
            u32::try_from(seq.frame_rate.den).map_err(|_| UNSUPPORTED)?,
            u32::try_from(seq.frame_rate.num).map_err(|_| UNSUPPORTED)?,
        ),
        size,
        coded: (0, 0),
        color: video_signal::VideoSignal {
            sample_aspect_ratio: Some(sar),
            display_aspect_ratio: Some(dar),
            field_order: Some("progressive"),
            color_range: Some("tv"),
            known: true,
            ..video_signal::VideoSignal::default()
        },
        chroma: 1,
        reorder: u32::from(!seq.low_delay),
        level: i32::from(seq.level.ok_or(UNSUPPORTED)?),
        profile: seq.profile_name().ok_or(UNSUPPORTED)?,
        pix_fmt: "yuv420p",
        mime: String::new(),
        cpb: Some(crate::probe::SideData::CpbProperties {
            max_bit_rate,
            buffer_size: seq.vbv_buffer_size,
        }),
    })
}

/// Accept only a single, opaque user-data SEI. Other SEI messages can export codec properties or side data.
fn unregistered_user_data(nal: &[u8], header: usize) -> bool {
    let (rbsp, length, _) = crate::nal_split::extract_nal(nal, nal.len());
    let Some([5, size_bytes @ ..]) = rbsp.get(header..length) else {
        return false;
    };
    let mut length = 0usize;
    let mut rest = size_bytes;
    while let Some((&size, next)) = rest.split_first() {
        length += usize::from(size);
        rest = next;
        if size != 255 {
            return rest
                .get(length..)
                .is_some_and(|tail| matches!(tail, [0x80, zeroes @ ..] if zeroes.iter().all(|&b| b == 0)));
        }
    }
    false
}
