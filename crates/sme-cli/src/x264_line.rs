// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The GPL build's decoder and encoder for the video line (VID-02b): libavcodec's H.264 decoder (`sme-avcodec`) and
//! libx264 (`crates/gpl/sme-x264`) behind `sme_media`'s [`PictureDecoder`] and [`PictureEncoder`]. Compiled only with
//! the `gpl` feature.

use crate::video_encode::X264Request;
use sme_media::malformed::{Error, Result};
use sme_media::remux::video_transcode::{
    Colour, DecodedPicture, EncodedPacket, EncoderFactory, EncoderInfo, EncoderSetup, PictureDecoder, PictureEncoder,
    RawFrame,
};

/// libavcodec's H.264 decoder.
pub struct H264Decoder(sme_avcodec::Decoder);

impl H264Decoder {
    /// Opens the decoder with the stream's `avcC` record and automatic threads (FFmpeg's default for a decoder).
    ///
    /// # Errors
    ///
    /// [`Error::Unsupported`] when libavcodec refuses the record.
    pub fn open(avcc: &[u8]) -> Result<Self> {
        sme_avcodec::Decoder::h264(avcc, sme_avcodec::Threads::Auto)
            .map(Self)
            .map_err(|_| Error::Unsupported("the H.264 decoder refuses the stream"))
    }
}

fn picture(p: sme_avcodec::Picture) -> Result<DecodedPicture> {
    let info = p.info;
    if info.flags & sme_avcodec::AV_FRAME_FLAG_INTERLACED != 0 {
        return Err(Error::Unsupported("an interlaced picture"));
    }
    let dim = |v: i32| u32::try_from(v).map_err(|_| Error::Unsupported("a negative picture size"));
    Ok(DecodedPicture {
        width: dim(info.width)?,
        height: dim(info.height)?,
        sar: info.sample_aspect_ratio,
        pts: (info.best_effort_timestamp != sme_avcodec::AV_NOPTS_VALUE).then_some(info.best_effort_timestamp),
        duration: info.duration,
        colour: Colour {
            range: info.color_range,
            primaries: info.color_primaries,
            trc: info.color_trc,
            space: info.colorspace,
            chroma_location: info.chroma_location,
        },
        data: p.data,
    })
}

fn decode_error(e: &sme_avcodec::DecodeError) -> Error {
    match e {
        sme_avcodec::DecodeError::Unsupported(why) => Error::Unsupported(why),
        sme_avcodec::DecodeError::Native(..) => Error::Unsupported("the H.264 decoder failed"),
    }
}

impl PictureDecoder for H264Decoder {
    fn decode(
        &mut self,
        data: &[u8],
        pts: Option<i64>,
        dts: i64,
        duration: i64,
        key: bool,
    ) -> Result<Vec<DecodedPicture>> {
        let pictures = self
            .0
            .decode(data, pts, dts, duration, key)
            .map_err(|e| decode_error(&e))?;
        pictures.into_iter().map(picture).collect()
    }

    fn finish(&mut self) -> Result<Vec<DecodedPicture>> {
        let pictures = self.0.finish().map_err(|e| decode_error(&e))?;
        pictures.into_iter().map(picture).collect()
    }
}

/// libx264.
struct X264(sme_x264::H264Encoder, String, i64);

impl PictureEncoder for X264 {
    fn info(&self) -> EncoderInfo {
        let cpb = self.0.cpb();
        EncoderInfo {
            extradata: self.0.extradata().to_vec(),
            cpb: (cpb.buffer_size, cpb.max_bitrate, cpb.avg_bitrate),
            bit_rate: self.2,
            encoder_tag: self.1.clone(),
        }
    }

    fn encode(&mut self, frame: Option<&RawFrame<'_>>) -> Result<Option<EncodedPacket>> {
        let frame = frame.map(|f| sme_x264::Frame {
            planes: f.planes,
            strides: f.strides,
            pts: f.pts,
            key: f.key,
        });
        let packet = self
            .0
            .encode(frame.as_ref())
            .map_err(|_| Error::Unsupported("libx264 failed on a picture"))?;
        Ok(packet.map(|p| EncodedPacket {
            data: p.data,
            pts: p.pts,
            dts: p.dts,
            key: p.key,
        }))
    }
}

/// `LIBAVCODEC_IDENT`: `Lavc` and the linked libavcodec's version (the reference's when the versions agree).
fn lavc_ident() -> String {
    let v = sme_avcodec_sys::version();
    format!("Lavc{}.{}.{}", v >> 16, (v >> 8) & 0xFF, v & 0xFF)
}

/// The factory that opens libx264 with the command's options from the first filtered frame.
pub fn x264_factory(request: &X264Request) -> EncoderFactory {
    let request = request.clone();
    Box::new(move |setup: &EncoderSetup| -> Result<Box<dyn PictureEncoder>> {
        let mut options = sme_x264::Options::default();
        if let Some(preset) = &request.preset {
            options.preset = preset.clone();
        }
        options.profile = request.profile.clone();
        options.level = request.level.clone();
        options.crf = request.crf.unwrap_or(-1.0);
        options.bit_rate = request.bit_rate.unwrap_or(0);
        options.rc_max_rate = request.maxrate.unwrap_or(0);
        options.rc_buffer_size = request.bufsize.unwrap_or(0);
        options.sc_threshold = request.sc_threshold.unwrap_or(-1);
        options.x264opts = request.x264opts.clone();
        options.threads = request.threads;
        let as_i32 = |v: u32| i32::try_from(v).map_err(|_| Error::Unsupported("a picture size out of range"));
        let stream = sme_x264::StreamParams {
            width: as_i32(setup.width)?,
            height: as_i32(setup.height)?,
            sar: setup.sar,
            time_base: setup.time_base,
            framerate: setup.framerate,
            color_range: setup.colour.range,
            colorspace: setup.colour.space,
            color_primaries: setup.colour.primaries,
            color_trc: setup.colour.trc,
            chroma_location: setup.colour.chroma_location,
        };
        let encoder = sme_x264::H264Encoder::open(&options, &stream)
            .map_err(|_| Error::Unsupported("libx264 refuses the options"))?;
        Ok(Box::new(X264(
            encoder,
            format!("{} libx264", lavc_ident()),
            options.bit_rate,
        )))
    })
}
