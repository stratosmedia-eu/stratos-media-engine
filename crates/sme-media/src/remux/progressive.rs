// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Progressive fragmented MP4: the one file Jellyfin's progressive direct play asks for
//! (`-f mp4 -movflags frag_keyframe+empty_moov+delay_moov`), from the same packets, sample entries and edit lists as
//! the HLS remux of [`super::run`]. The reference muxer's rules (`movenc.c`, read for this card, behaviour measured
//! against the reference build on generated files):
//!
//! - **Layout:** `ftyp` (major `isom`, minor 512, compatible `isom iso6 [dby1] iso2 [avc1] mp41`) and `moov` when the
//!   first fragment is cut (`delay_moov`; the edit lists come from that fragment's packets, as in
//!   [`FragmentMode::Continuous`](super::builder::FragmentMode::Continuous)), then one `moof` + `mdat` per fragment, then
//!   `mfra` (one `tfra` per track, `mfro`). No `styp`, no `sidx`; each `tfhd` states the `moof`'s file position as its
//!   base data offset. No `udta` (the reference writes its own encoder name there).
//! - **Where a fragment ends:** before every video key frame once the fragment holds video (`frag_keyframe`).
//! - **Sample durations:** the distance to the next packet of the track, also for a fragment's last sample: the muxer
//!   takes it from its interleaving queue when it cuts (`mov_flush_fragment`), so every fragment continues exactly
//!   where the previous one ended. Only the last sample of the file takes its packet's own duration (0: the one before).
//! - **`tfdt`:** the first decode time of the track in the fragment minus the track's first decode time in the file.
//! - **`tfra`:** per fragment of the track, its first presentation time (decode time + composition offset, negative
//!   written as 0) and the `moof`'s position.
//!
//! Nothing is written before the first fragment is complete: a track without packets in it (the muxer would wait
//! with the `moov`) is refused then, so the caller can still hand the command to the fallback.

use super::builder::{BuildError, MOVIE_TIMESCALE, init_edits_continuous};
use super::run::{RunError, RunTrack};
use super::session::{Packet, PacketSource};
use crate::fmp4::WriteError;
use crate::fmp4::fragment::{
    FragmentStart, SAMPLE_FLAGS_NON_SYNC, SAMPLE_FLAGS_SYNC, Sample, TrackFragment, write_mdat_header, write_mfra,
    write_moof_with_base,
};
use crate::fmp4::init::{Handler, InitConfig, TrackInit, write_init};
use crate::limits::{MAX_INDEX_ENTRIES, MAX_PROBE_MEMORY_PER_FILE};
use crate::source::ByteSource;
use std::collections::VecDeque;
use std::io::Write;

/// What a finished progressive run wrote.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ProgressiveOutcome {
    /// The number of `moof` + `mdat` fragments.
    pub fragments: u32,
    /// The number of video packets written.
    pub video_packets: u64,
    /// The bytes written.
    pub bytes: u64,
}

/// The `ftyp` brands the reference writes for an MP4 with fragments: `isom iso6`, `dby1` with AC-3 or E-AC-3, `iso2`,
/// `avc1` with H.264, `mp41`.
fn brands(tracks: &[TrackInit]) -> Vec<[u8; 4]> {
    let has = |names: &[&[u8; 4]]| {
        tracks.iter().any(|t| {
            t.sample_entry
                .get(4..8)
                .is_some_and(|n| names.iter().any(|m| n == m.as_slice()))
        })
    };
    let mut out = vec![*b"isom", *b"iso6"];
    if has(&[b"ac-3", b"ec-3"]) {
        out.push(*b"dby1");
    }
    out.push(*b"iso2");
    if has(&[b"avc1", b"avc3"]) {
        out.push(*b"avc1");
    }
    out.push(*b"mp41");
    out
}

/// The state of one progressive run.
struct Progressive<'a, W: Write> {
    tracks: &'a [RunTrack],
    out: W,
    /// Bytes written so far: the next box's file position.
    position: u64,
    sequence: u32,
    /// Per track (in `tracks` order): the first decode time in the file, once seen.
    starts: Vec<Option<i64>>,
    /// Per track: where each of its fragments starts.
    index: Vec<Vec<FragmentStart>>,
    moov_written: bool,
}

impl<W: Write> Progressive<'_, W> {
    fn write(&mut self, bytes: &[u8]) -> Result<(), RunError> {
        self.out.write_all(bytes).map_err(RunError::Sink)?;
        self.position = self.position.saturating_add(bytes.len() as u64);
        Ok(())
    }

    fn write_moov(&mut self, packets: &[Packet]) -> Result<(), RunError> {
        let inits: Vec<TrackInit> = self
            .tracks
            .iter()
            .map(|t| {
                let own: Vec<&Packet> = packets.iter().filter(|p| p.stream == t.stream).collect();
                TrackInit {
                    edits: init_edits_continuous(&own, t.init.timescale, MOVIE_TIMESCALE),
                    ..t.init.clone()
                }
            })
            .collect();
        let bytes = write_init(&InitConfig {
            major_brand: *b"isom",
            minor_version: 512,
            compatible_brands: brands(&inits),
            movie_timescale: MOVIE_TIMESCALE,
            movie_duration: 0,
            tracks: inits,
        })
        .map_err(BuildError::from)?;
        self.write(&bytes)?;
        self.moov_written = true;
        Ok(())
    }

    /// Writes one fragment from `packets`; `next(stream)` is the decode time of the stream's next packet after the
    /// fragment (`None` at the end of the file).
    fn flush(
        &mut self,
        input: &mut dyn ByteSource,
        packets: &[Packet],
        next: &dyn Fn(usize) -> Option<i64>,
    ) -> Result<(), RunError> {
        if !self.moov_written {
            // The muxer would hold the `moov` back until every track has data; not reproduced.
            if self
                .tracks
                .iter()
                .any(|t| !packets.iter().any(|p| p.stream == t.stream))
            {
                return Err(RunError::Invalid("a mapped track has no packet in the first fragment"));
            }
            self.write_moov(packets)?;
        }
        let mut fragments = Vec::new();
        let mut ranges = Vec::new();
        let mut total = 0u64;
        let mut firsts = Vec::new();
        for (position, track) in self.tracks.iter().enumerate() {
            let own: Vec<&Packet> = packets.iter().filter(|p| p.stream == track.stream).collect();
            let Some(&first) = own.first() else {
                continue;
            };
            if own.len() as u64 > MAX_INDEX_ENTRIES {
                return Err(RunError::Invalid("more samples than the limit in one fragment"));
            }
            let start = match self.starts.get(position).copied().flatten() {
                Some(start) => start,
                None => {
                    if let Some(slot) = self.starts.get_mut(position) {
                        *slot = Some(first.dts);
                    }
                    first.dts
                }
            };
            let mut samples: Vec<Sample> = Vec::with_capacity(own.len());
            for (i, packet) in own.iter().enumerate() {
                let following = match own.get(i + 1) {
                    Some(after) => Some(after.dts),
                    None => next(track.stream),
                };
                let duration = match following {
                    Some(dts) => u32::try_from(
                        dts.checked_sub(packet.dts)
                            .ok_or(RunError::Invalid("decode time distance overflows"))?,
                    )
                    .map_err(|_| RunError::Invalid("decode times are not increasing"))?,
                    None if packet.duration == 0 => samples.last().map_or(0, |s| s.duration),
                    None => packet.duration,
                };
                let composition_offset = match packet.pts {
                    Some(pts) => i32::try_from(
                        pts.checked_sub(packet.dts)
                            .ok_or(RunError::Invalid("composition offset overflows"))?,
                    )
                    .map_err(|_| RunError::Invalid("composition offset does not fit 32 bits"))?,
                    None => 0,
                };
                total = total.saturating_add(u64::from(packet.data.size));
                samples.push(Sample {
                    duration,
                    size: packet.data.size,
                    flags: if packet.keyframe {
                        SAMPLE_FLAGS_SYNC
                    } else {
                        SAMPLE_FLAGS_NON_SYNC
                    },
                    composition_offset,
                });
                ranges.push(packet.data);
            }
            let base_decode_time = first
                .dts
                .checked_sub(start)
                .ok_or(RunError::Invalid("decode time overflows"))?;
            let time = first
                .dts
                .checked_add(i64::from(samples.first().map_or(0, |s| s.composition_offset)))
                .ok_or(RunError::Invalid("presentation time overflows"))?;
            firsts.push((position, time.max(0)));
            fragments.push(TrackFragment {
                track_id: track.init.track_id,
                base_decode_time,
                samples,
            });
        }
        if total > MAX_PROBE_MEMORY_PER_FILE {
            return Err(BuildError::Invalid("fragment larger than the in-memory limit").into());
        }
        let mut payload = Vec::with_capacity(total as usize); // at most MAX_PROBE_MEMORY_PER_FILE
        for range in ranges {
            let at = payload.len();
            payload.resize(at + range.size as usize, 0);
            input
                .read_exact_at(range.offset, payload.get_mut(at..).unwrap_or_default())
                .map_err(BuildError::from)?;
        }
        let payload_len =
            u32::try_from(payload.len()).map_err(|_| BuildError::from(WriteError::new("data larger than 4 GiB")))?;
        let moof_offset = self.position;
        let moof = write_moof_with_base(self.sequence, &fragments, Some(moof_offset)).map_err(BuildError::from)?;
        for (position, time) in firsts {
            if let Some(list) = self.index.get_mut(position) {
                list.push(FragmentStart { time, moof_offset });
            }
        }
        self.write(&moof)?;
        self.write(&write_mdat_header(payload_len).map_err(BuildError::from)?)?;
        self.write(&payload)?;
        self.sequence = self
            .sequence
            .checked_add(1)
            .ok_or(RunError::Invalid("too many fragments"))?;
        Ok(())
    }
}

/// The next packet: the look-ahead queue first, then the source.
fn pull(pending: &mut VecDeque<Packet>, packets: &mut dyn PacketSource) -> crate::malformed::Result<Option<Packet>> {
    match pending.pop_front() {
        Some(packet) => Ok(Some(packet)),
        None => packets.next_packet(),
    }
}

/// Runs one progressive remux: every packet of `packets` (which reads `input`) for the mapped `tracks` into one
/// fragmented MP4 written to `out`, front to back. Packets of other streams and empty packets are skipped.
///
/// # Errors
///
/// [`RunError::Invalid`] for no tracks, an input without packets, a mapped track without packets in the first
/// fragment (nothing has been written then), or a fragment above the limits; the source's, builder's and writer's errors
/// as they come. Output already written stays as it is (SME deletes nothing, security.md).
pub fn run_progressive<W: Write>(
    input: &mut dyn ByteSource,
    packets: &mut dyn PacketSource,
    tracks: &[RunTrack],
    out: W,
) -> Result<ProgressiveOutcome, RunError> {
    if tracks.is_empty() {
        return Err(RunError::Invalid("no tracks mapped"));
    }
    let is_video = |stream: usize| {
        tracks
            .iter()
            .any(|t| t.stream == stream && matches!(t.init.handler, Handler::Video))
    };
    let mut run = Progressive {
        tracks,
        out,
        position: 0,
        sequence: 1,
        starts: vec![None; tracks.len()],
        index: vec![Vec::new(); tracks.len()],
        moov_written: false,
    };
    let mut pending: VecDeque<Packet> = VecDeque::new();
    let mut current: Vec<Packet> = Vec::new();
    let mut video_packets = 0u64;
    while let Some(packet) = pull(&mut pending, packets)? {
        if packet.data.size == 0 || !tracks.iter().any(|t| t.stream == packet.stream) {
            continue;
        }
        let video = is_video(packet.stream);
        if video && packet.keyframe && current.iter().any(|p| is_video(p.stream)) {
            // The next packet of every other track in the fragment, read ahead into the queue (the muxer's
            // interleaving queue holds it when the key frame cuts the fragment).
            for track in tracks.iter().filter(|t| t.stream != packet.stream) {
                if !current.iter().any(|p| p.stream == track.stream) {
                    continue;
                }
                while !pending.iter().any(|p| p.stream == track.stream && p.data.size > 0) {
                    if pending.len() as u64 >= MAX_INDEX_ENTRIES {
                        return Err(RunError::Invalid(
                            "more packets than the limit before a track's next one",
                        ));
                    }
                    match packets.next_packet()? {
                        Some(ahead) => pending.push_back(ahead),
                        None => break,
                    }
                }
            }
            let trigger = (packet.stream, packet.dts);
            let queued = &pending;
            let next = |stream: usize| {
                if stream == trigger.0 {
                    Some(trigger.1)
                } else {
                    queued
                        .iter()
                        .find(|p| p.stream == stream && p.data.size > 0)
                        .map(|p| p.dts)
                }
            };
            run.flush(input, &current, &next)?;
            current.clear();
        }
        if current.len() as u64 >= MAX_INDEX_ENTRIES {
            return Err(RunError::Invalid("more packets than the limit in one fragment"));
        }
        if video {
            video_packets += 1;
        }
        current.push(packet);
    }
    if current.is_empty() {
        return Err(RunError::Invalid("no packets in the mapped streams"));
    }
    run.flush(input, &current, &|_| None)?;
    let index: Vec<(u32, Vec<FragmentStart>)> = tracks
        .iter()
        .zip(std::mem::take(&mut run.index))
        .map(|(t, starts)| (t.init.track_id, starts))
        .collect();
    let mfra = write_mfra(&index).map_err(BuildError::from)?;
    run.write(&mfra)?;
    run.out.flush().map_err(RunError::Sink)?;
    Ok(ProgressiveOutcome {
        fragments: run.sequence - 1,
        video_packets,
        bytes: run.position,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::probe::Rational;
    use crate::remux::session::ByteRange;
    use crate::source::SliceSource;

    struct Listed(VecDeque<Packet>);

    impl PacketSource for Listed {
        fn next_packet(&mut self) -> crate::malformed::Result<Option<Packet>> {
            Ok(self.0.pop_front())
        }
    }

    fn packet(stream: usize, dts: i64, duration: u32, keyframe: bool) -> Packet {
        Packet {
            stream,
            dts,
            pts: Some(dts),
            duration,
            keyframe,
            data: ByteRange { offset: 0, size: 1 },
        }
    }

    fn track(stream: usize, handler: Handler, fourcc: &[u8; 4]) -> RunTrack {
        let mut entry = vec![0, 0, 0, 16];
        entry.extend_from_slice(fourcc);
        entry.extend_from_slice(&[0; 8]);
        RunTrack {
            stream,
            init: TrackInit {
                track_id: u32::try_from(stream + 1).expect("small"),
                handler,
                timescale: 1000,
                duration: 0,
                language: *b"und",
                width: 0,
                height: 0,
                width_fraction: 0,
                sample_entry: entry,
                edits: Vec::new(),
            },
            time_base: Rational { num: 1, den: 1000 },
        }
    }

    fn be32(b: &[u8], at: usize) -> u32 {
        u32::from_be_bytes(b[at..at + 4].try_into().expect("4 bytes"))
    }

    /// Per `traf` in file order: track ID and the sample durations (`tfhd` default or the `trun`'s own).
    fn durations(file: &[u8]) -> Vec<(u32, Vec<u32>)> {
        let mut out = Vec::new();
        let mut at = 0;
        while let Some(found) = file[at..].windows(4).position(|w| w == b"tfhd") {
            let tfhd = at + found - 4;
            let track = be32(file, tfhd + 12);
            let default = be32(file, tfhd + 24); // after the 64-bit base data offset
            let trun = tfhd + file[tfhd..].windows(4).position(|w| w == b"trun").expect("trun") - 4;
            let flags = be32(file, trun + 8) & 0xff_ffff;
            let count = be32(file, trun + 12) as usize;
            let mut p = trun + 20 + if flags & 4 != 0 { 4 } else { 0 };
            let fields = [0x100, 0x200, 0x400, 0x800].iter().filter(|&&f| flags & f != 0).count();
            let list = (0..count)
                .map(|_| {
                    let d = if flags & 0x100 != 0 { be32(file, p) } else { default };
                    p += 4 * fields;
                    d
                })
                .collect();
            out.push((track, list));
            at = trun + 8;
        }
        out
    }

    #[test]
    fn a_fragments_last_sample_lasts_until_the_tracks_next_packet() {
        let bytes = [0u8; 16];
        let tracks = [track(0, Handler::Video, b"avc1"), track(1, Handler::Audio, b"mp4a")];
        // Audio packets state 25 but follow each other at 20 or 25: inside the file the distance counts, at its end the
        // packet's own duration.
        let packets = [
            packet(0, 0, 40, true),
            packet(1, 0, 25, true),
            packet(1, 20, 25, true),
            packet(0, 40, 40, false),
            packet(1, 45, 25, true),
            packet(1, 70, 25, true),
            packet(0, 80, 40, true),
            packet(1, 90, 25, true),
        ];
        let mut out = Vec::new();
        let outcome = run_progressive(
            &mut SliceSource::new(&bytes),
            &mut Listed(packets.into_iter().collect()),
            &tracks,
            &mut out,
        )
        .expect("run");
        assert_eq!(outcome.fragments, 2);
        assert_eq!(outcome.video_packets, 3);
        assert_eq!(outcome.bytes, out.len() as u64);
        assert_eq!(&out[4..8], b"ftyp");
        assert_eq!(
            durations(&out),
            vec![
                (1, vec![40, 40]),
                (2, vec![20, 25, 25, 20]),
                (1, vec![40]),
                (2, vec![25])
            ]
        );
        // The trailer: `mfra` with one `tfra` per track and `mfro` stating its size.
        let mfra = out.len() - usize::try_from(be32(&out, out.len() - 4)).expect("size");
        assert_eq!(&out[mfra + 4..mfra + 8], b"mfra");
        assert_eq!(&out[out.len() - 12..out.len() - 8], b"mfro");
    }

    #[test]
    fn a_track_missing_from_the_first_fragment_is_refused_before_anything_is_written() {
        let bytes = [0u8; 4];
        let tracks = [track(0, Handler::Video, b"avc1"), track(1, Handler::Audio, b"mp4a")];
        let packets = [packet(0, 0, 40, true), packet(0, 40, 40, true), packet(1, 50, 25, true)];
        let mut out = Vec::new();
        let result = run_progressive(
            &mut SliceSource::new(&bytes),
            &mut Listed(packets.into_iter().collect()),
            &tracks,
            &mut out,
        );
        assert!(matches!(result, Err(RunError::Invalid(_))));
        assert!(out.is_empty());
    }

    #[test]
    fn brands_follow_the_codecs() {
        let entry = |fourcc: &[u8; 4]| track(0, Handler::Video, fourcc).init;
        assert_eq!(
            brands(&[entry(b"avc1"), entry(b"ac-3")]),
            vec![*b"isom", *b"iso6", *b"dby1", *b"iso2", *b"avc1", *b"mp41"]
        );
        assert_eq!(
            brands(&[entry(b"hvc1"), entry(b"Opus")]),
            vec![*b"isom", *b"iso6", *b"iso2", *b"mp41"]
        );
    }
}
