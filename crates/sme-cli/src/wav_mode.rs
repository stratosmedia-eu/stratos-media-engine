// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The loopback HTTP audio cut used by fingerprinting.

use crate::args::{CommandLine, MapSource, Opt, OptValue};
use crate::input::{Input, Location, locate, output_path};
use crate::remux_mode::{
    InputOffset, RemuxOutcome, input_offset_us, probe_transcode_input, source_timing, ss_micros, ticks_nearest,
};
use crate::route::{FallbackReason, bad_value, extension, overwrite_mode, text, unsupported};
use crate::stream_spec::{StreamSpec, StreamType};
use sme_media::codec::CodecId;
use sme_media::matroska::packet_payloads::MatroskaPayloads;
use sme_media::probe::{Container, StreamKind};
use sme_media::remux::ac3_transcode::SourceCodec;
use sme_media::remux::mkv_remux::open_remux_for_audio_cut;
use sme_media::remux::mp3_source::Mp3PacketSource;
use sme_media::remux::mp4_source::Mp4PacketSource;
use sme_media::remux::session::PacketSource;
use sme_media::remux::wav::{SAMPLE_RATE, WavInfo, WavWriter};
use sme_media::remux::wav_cut::{self, MAX_SAMPLES};
use sme_media::source::{ByteSource, ReaderSource};
use std::io::BufWriter;

type Cut = (Vec<i16>, WavInfo);

/// The input seek, output duration and file for a supported cut.
pub struct Plan {
    input: Location,
    start_us: i64,
    duration: Option<(i64, i64)>,
    output: String,
}

fn unique<'a>(options: &'a [Opt], names: &[&str]) -> Result<Option<&'a Opt>, FallbackReason> {
    let mut matches = options.iter().filter(|opt| names.contains(&opt.name.as_str()));
    let first = matches.next();
    if let Some(opt) = matches.next() {
        return Err(unsupported(opt));
    }
    Ok(first)
}

/// Validates the fingerprint cut line.
///
/// # Errors
/// Unsupported flags, options, stream map, URL, or output path.
pub fn plan(command: &CommandLine) -> Result<Plan, FallbackReason> {
    let ([input], [output]) = (command.inputs.as_slice(), command.outputs.as_slice()) else {
        return Err(FallbackReason::WrongFileCount);
    };
    if overwrite_mode(command) != Some(false) {
        return Err(FallbackReason::Missing("-y"));
    }
    if !command.global.iter().any(|option| option.name == "nostdin") {
        return Err(FallbackReason::Missing("-nostdin"));
    }
    for opt in &command.global {
        match opt.name.as_str() {
            "hide_banner" | "nostdin" | "y" if opt.spec.is_none() => (),
            "v" | "loglevel" if opt.spec.is_none() && text(opt) == "error" => (),
            _ => return Err(unsupported(opt)),
        }
    }
    for opt in &input.options {
        if opt.spec.is_some() || !matches!(opt.name.as_str(), "ss" | "protocol_whitelist") {
            return Err(unsupported(opt));
        }
    }
    let seek = unique(&input.options, &["ss"])?.ok_or(FallbackReason::Missing("-ss"))?;
    let start_us = ss_micros(text(seek)).ok_or_else(|| bad_value(seek))?;
    let protocols = unique(&input.options, &["protocol_whitelist"])?.map(text);
    let Some(location @ Location::Http(_)) = locate(&input.url, protocols).filter(|_| protocols == Some("http,tcp"))
    else {
        return Err(FallbackReason::UnsupportedInput(input.url.clone()));
    };
    for opt in &output.options {
        let valid = match opt.name.as_str() {
            "c" | "codec" => matches!(
                opt.spec,
                None | Some(StreamSpec::Type(StreamType::Audio) | StreamSpec::TypeIndex(StreamType::Audio, 0))
            ),
            "map" | "ac" | "ar" | "f" | "t" => opt.spec.is_none(),
            _ => false,
        };
        if !valid {
            return Err(unsupported(opt));
        }
    }
    let require =
        |names: &[&str], option: &'static str| unique(&output.options, names)?.ok_or(FallbackReason::Missing(option));
    let map = require(&["map"], "-map")?;
    if !matches!(
        &map.value,
        OptValue::Map(map) if !map.negative && !map.optional && matches!(
            map.source, MapSource::Stream { file: 0, spec: Some(StreamSpec::TypeIndex(StreamType::Audio, 0)) }
        )
    ) {
        return Err(bad_value(map));
    }
    for (names, label, wanted) in [
        (&["c", "codec"][..], "-c", "pcm_s16le"),
        (&["ac"][..], "-ac", "1"),
        (&["ar"][..], "-ar", "11025"),
        (&["f"][..], "-f", "wav"),
    ] {
        let opt = require(names, label)?;
        if text(opt) != wanted {
            return Err(bad_value(opt));
        }
    }
    let duration = unique(&output.options, &["t"])?
        .map(|opt| {
            ss_micros(text(opt))
                .and_then(|us| ticks_nearest(us, SAMPLE_RATE).map(|samples| (us, samples)))
                .filter(|&(_, samples)| samples > 0 && samples as u64 <= MAX_SAMPLES as u64)
                .ok_or_else(|| bad_value(opt))
        })
        .transpose()?;
    let path = output_path(&output.url)
        .filter(|_| extension(&output.url).as_deref() == Some("wav"))
        .ok_or_else(|| FallbackReason::UnsupportedOutput(output.url.clone()))?;
    Ok(Plan {
        input: location,
        start_us,
        duration,
        output: path,
    })
}

fn read_cut(plan: &Plan) -> Result<Cut, RemuxOutcome> {
    let refuse = |why: &str| RemuxOutcome::NotRun(why.to_owned());
    let open = || {
        Input::open(&plan.input)
            .and_then(ReaderSource::new)
            .map_err(|error| refuse(&error.kind().to_string()))
    };
    let mut reader = open()?;
    let probe = probe_transcode_input(&mut reader).map_err(|error| refuse(&format!("WAV input probe: {error}")))?;
    let container = probe.format.container;
    let (audio, stream) = probe
        .streams
        .iter()
        .enumerate()
        .find(|(_, stream)| stream.kind == StreamKind::Audio)
        .ok_or_else(|| refuse("WAV input lacks an audio stream"))?;
    let codec = match stream.codec {
        CodecId::Ac3 | CodecId::Eac3 => SourceCodec::Ac3,
        CodecId::Dts if container == Container::Matroska => SourceCodec::Dts,
        CodecId::Aac => SourceCodec::from_aac(stream, container).ok_or_else(|| refuse("WAV source AAC outside LC"))?,
        CodecId::Mp3 => SourceCodec::Mp3,
        CodecId::Opus => return Err(refuse("WAV source Opus")),
        _ => return Err(refuse("unsupported WAV source audio codec")),
    };
    if !matches!(container, Container::Matroska | Container::Mp4 | Container::Mp3) {
        return Err(refuse("WAV input container outside Matroska, MP4 and MP3"));
    }
    if !probe.format.tags_complete {
        return Err(refuse("WAV input metadata outside the supported container tags"));
    }
    let info = WavInfo::new(&probe.format.tags).map_err(|error| refuse(&error.to_string()))?;
    let mut videos = probe
        .streams
        .iter()
        .enumerate()
        .filter(|(_, s)| s.kind == StreamKind::Video && !s.disposition.attached_pic);
    let video = videos.next().map(|(index, _)| index);
    if videos.next().is_some() {
        return Err(refuse("WAV seek with more than one video anchor"));
    }
    let offset = input_offset_us(InputOffset::StartAndSeek, Some(plan.start_us), &probe)?;
    let mut mp3_timing = None;
    let (mut packets, mut bytes, payloads): (Box<dyn PacketSource>, Box<dyn ByteSource>, _) = if container
        == Container::Matroska
    {
        let video = video.ok_or_else(|| refuse("WAV seek in Matroska without a video anchor"))?;
        let ((packets, _), payloads) = open_remux_for_audio_cut(Box::new(reader), video, audio, plan.start_us, offset)
            .map_err(|error| refuse(&format!("WAV Matroska seek: {error}")))?;
        let bytes = payloads
            .wrap_bytes(Box::new(open()?))
            .map_err(|error| refuse(&error.to_string()))?;
        (packets, bytes, payloads)
    } else if container == Container::Mp3 {
        let mut packets = Mp3PacketSource::open(&mut reader).map_err(|error| refuse(&error.to_string()))?;
        packets
            .seek(plan.start_us)
            .map_err(|error| refuse(&error.to_string()))?;
        mp3_timing = Some(packets.timing());
        (Box::new(packets), Box::new(reader), MatroskaPayloads::default())
    } else {
        let streams: Vec<usize> = video.into_iter().chain([audio]).collect();
        let mut packets =
            Mp4PacketSource::open(&mut reader, &streams).map_err(|error| refuse(&format!("WAV MP4 input: {error}")))?;
        if packets
            .track_setups()
            .iter()
            .find(|(index, _)| *index == audio)
            .is_none_or(|(_, track)| Some(track.timescale) != stream.sample_rate)
        {
            return Err(refuse("a WAV input time scale other than the audio sample rate"));
        }
        packets
            .seek(video.unwrap_or(audio), -offset)
            .map_err(|error| refuse(&format!("WAV MP4 seek: {error}")))?;
        (Box::new(packets), Box::new(reader), MatroskaPayloads::default())
    };
    let mut clock = source_timing(&plan.input, offset, &probe, audio, &payloads)?;
    if let Some(timing) = mp3_timing {
        clock.timing = timing;
    } else if codec == SourceCodec::Mp3
        && let Some(raw) = clock.raw.as_mut()
    {
        // A short cut can finish before the MP3 track's padded packet. Check the whole track first.
        while raw.next_packet().map_err(|error| refuse(&error.to_string()))?.is_some() {}
        clock = source_timing(&plan.input, offset, &probe, audio, &payloads)?;
    }
    let pcm = wav_cut::decode(packets.as_mut(), bytes.as_mut(), audio, codec, clock, plan.duration)
        .map_err(|error| refuse(&error.to_string()))?;
    Ok((pcm, info))
}

/// Reads the complete cut before opening the destination. Unsupported inputs can delegate before writing.
pub fn run(plan: &Plan) -> RemuxOutcome {
    let (samples, info) = match read_cut(plan) {
        Ok(cut) => cut,
        Err(outcome) => return outcome,
    };
    let result = std::fs::File::create(&plan.output).and_then(|file| {
        let mut writer = WavWriter::new(BufWriter::new(file), info)?;
        writer.samples(&samples)?;
        writer.finish()
    });
    match result {
        Ok(()) => RemuxOutcome::Done,
        Err(error) => RemuxOutcome::Failed(format!("cannot write WAV: {}", error.kind())),
    }
}
