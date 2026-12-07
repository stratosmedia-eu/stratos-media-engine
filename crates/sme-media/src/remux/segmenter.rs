// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Where an HLS run cuts segments: the rule of FFmpeg's HLS muxer for `-hls_time`, which Jellyfin's direct-stream
//! command relies on (segment `n` ends where the player expects it). Behaviour reference:
//! `upstream/ffmpeg/libavformat/hlsenc.c`, `hls_write_packet` (n8.1.3), read for the rule; no code is copied.
//!
//! The rule, per packet:
//! - The run's start is the first packet's pts (a later video packet with a smaller pts replaces a start taken from
//!   audio). The muxer keeps the start as a bare number and compares and subtracts it as one, whatever track's time
//!   base it came in (measured: an audio start of 278544 at 1/48000, 5.803 s, is replaced by a video pts of
//!   94000 at 1/16000, 5.875 s, and the cuts then follow 5.875 s).
//! - With a video track, only a **keyframe of a video track** may cut; without video, any packet may.
//! - Segment `k` (counting from 1 in this run) ends at the first cut candidate whose `pts − start ≥ k × hls_time`, the
//!   difference read in the candidate's time base, so the targets are cumulative from the start (a long GOP does not
//!   shift every later cut), and only when its pts is above the previous cut's (the first reference packet's before the
//!   first cut: the video's with a video track, any packet's without).
//! - `-start_number` only names the segments; it does not change where they are cut.

use crate::probe::Rational;

/// One packet as the segmenter sees it.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PacketInfo {
    /// The packet's track carries video.
    pub is_video: bool,
    /// A keyframe (sync sample).
    pub keyframe: bool,
    /// Presentation time in `time_base`; `None` when the container gave none (such a packet never cuts).
    pub pts: Option<i64>,
    /// The track's time base (denominator not zero).
    pub time_base: Rational,
}

/// What to do with a packet.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Decision {
    /// The packet belongs to the current segment.
    Continue,
    /// The packet starts a new segment; the previous one (`finished`, the segment's number as written in the
    /// playlist) is complete.
    Cut {
        /// The number of the segment that just ended (`start_number` + its position in the run).
        finished: u64,
    },
}

/// The cutting state of one run.
#[derive(Debug, Clone)]
pub struct Segmenter {
    hls_time_us: u64,
    start_number: u64,
    has_video: bool,
    /// `start_pts` and whether it came from a packet that is not video (`start_pts_from_audio`).
    start: Option<(i64, bool)>,
    /// `end_pts`: the pts of the first reference packet, then of each cut, in the reference track's time base.
    last_cut: Option<i64>,
    /// Segments started in this run (1 after the first packet).
    number: u64,
}

impl Segmenter {
    /// A run with segments of `hls_time_us` microseconds (`-hls_time 6` = 6,000,000), named from `start_number`;
    /// `has_video` when any mapped track is video.
    pub fn new(hls_time_us: u64, start_number: u64, has_video: bool) -> Self {
        Self {
            hls_time_us,
            start_number,
            has_video,
            start: None,
            last_cut: None,
            number: 0,
        }
    }

    /// The number the current segment has in the playlist.
    pub fn current_number(&self) -> u64 {
        // The CLI keeps `start_number` at least 2^32 below INT64_MAX, so this never saturates.
        self.start_number.saturating_add(self.number.saturating_sub(1))
    }

    /// Decides for the next packet in muxing order.
    pub fn push(&mut self, packet: &PacketInfo) -> Decision {
        let Some(pts) = packet.pts.filter(|_| packet.time_base.den != 0) else {
            return Decision::Continue;
        };
        match self.start {
            None => self.start = Some((pts, !packet.is_video)),
            Some((start, true)) if packet.is_video && start > pts => self.start = Some((pts, false)),
            _ => {}
        }
        // `is_ref_pkt`: the video with a video track, every packet without.
        let reference = !self.has_video || packet.is_video;
        if reference && self.last_cut.is_none() {
            self.last_cut = Some(pts);
        }
        if self.number == 0 {
            self.number = 1;
            return Decision::Continue;
        }
        let candidate = if self.has_video {
            packet.is_video && packet.keyframe
        } else {
            true
        };
        let after_last = self.last_cut.is_some_and(|cut| i128::from(pts) - i128::from(cut) > 0);
        if !(candidate && after_last && self.reached_target(pts, packet.time_base)) {
            return Decision::Continue;
        }
        let finished = self.current_number();
        self.number += 1;
        self.last_cut = Some(pts);
        Decision::Cut { finished }
    }

    /// `pts − start ≥ number × hls_time`, the difference of the bare numbers read in `base`, exactly (see
    /// [`seconds_sign`]).
    fn reached_target(&self, pts: i64, base: Rational) -> bool {
        let Some((start, _)) = self.start else {
            return false;
        };
        let target_us = i128::from(self.hls_time_us).saturating_mul(i128::from(self.number));
        // (pts − start)·b/d − target/10^6 ≥ 0.
        let terms = [
            (i128::from(pts) - i128::from(start), base),
            (-target_us, Rational { num: 1, den: 1_000_000 }),
        ];
        seconds_sign(&terms).is_ge()
    }
}

/// The sign of `Σ ticks·num/den` (denominators not zero): exact in `i128` over the product of the denominators, and
/// in `f64` only when a hostile time base would overflow that (the cut may then be off by rounding, never a panic).
fn seconds_sign(terms: &[(i128, Rational)]) -> std::cmp::Ordering {
    let exact = || -> Option<i128> {
        let common = terms
            .iter()
            .try_fold(1i128, |acc, (_, base)| acc.checked_mul(i128::from(base.den)))?;
        terms.iter().try_fold(0i128, |sum, (ticks, base)| {
            let scaled = ticks
                .checked_mul(i128::from(base.num))?
                .checked_mul(common.checked_div(i128::from(base.den))?)?;
            sum.checked_add(scaled)
        })
    };
    match exact() {
        Some(sum) => sum.cmp(&0),
        None => {
            let sum: f64 = terms
                .iter()
                .map(|(ticks, base)| *ticks as f64 * base.num as f64 / base.den as f64)
                .sum();
            sum.partial_cmp(&0.0).unwrap_or(std::cmp::Ordering::Equal)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const VIDEO: Rational = Rational { num: 1, den: 12800 };
    const AUDIO: Rational = Rational { num: 1, den: 48000 };

    fn video(pts: i64, keyframe: bool) -> PacketInfo {
        PacketInfo {
            is_video: true,
            keyframe,
            pts: Some(pts),
            time_base: VIDEO,
        }
    }

    fn audio(pts: i64) -> PacketInfo {
        PacketInfo {
            is_video: false,
            keyframe: true,
            pts: Some(pts),
            time_base: AUDIO,
        }
    }

    /// Cuts of a 25 fps video with a keyframe every `gop` frames, 6 s segments, as (frame, finished segment).
    fn cuts(frames: i64, gop: i64, start_number: u64) -> Vec<(i64, u64)> {
        let mut s = Segmenter::new(6_000_000, start_number, true);
        (0..frames)
            .filter_map(|f| match s.push(&video(f * 512, f % gop == 0)) {
                Decision::Cut { finished } => Some((f, finished)),
                Decision::Continue => None,
            })
            .collect()
    }

    #[test]
    fn push_cuts_on_the_first_keyframe_at_or_after_each_cumulative_target() {
        // Keyframe every 2 s: cuts exactly at 6 s and 12 s.
        assert_eq!(cuts(400, 50, 0), vec![(150, 0), (300, 1)]);
        // Keyframe every 4 s (100 frames): 8 s ≥ 6, then 12 s ≥ 12 (cumulative, not 8 + 6 = 14), then 20 s ≥ 18.
        assert_eq!(cuts(600, 100, 0), vec![(200, 0), (300, 1), (500, 2)]);
    }

    #[test]
    fn push_a_file_shorter_than_one_segment_never_cuts() {
        // The 3-second goldens (`corpus/golden/hls/*`) have one segment.
        assert_eq!(cuts(75, 25, 0), vec![]);
    }

    #[test]
    fn push_start_number_names_segments_without_moving_cuts() {
        assert_eq!(cuts(400, 50, 7), vec![(150, 7), (300, 8)]);
    }

    #[test]
    fn push_with_video_audio_packets_never_cut() {
        let mut s = Segmenter::new(1_000_000, 0, true);
        assert_eq!(s.push(&video(0, true)), Decision::Continue);
        assert_eq!(s.push(&audio(96_000)), Decision::Continue);
        assert_eq!(s.push(&video(25_600, false)), Decision::Continue);
        assert_eq!(s.push(&video(25_600 + 512, true)), Decision::Cut { finished: 0 });
    }

    #[test]
    fn push_audio_only_cuts_on_any_packet_after_the_target() {
        let mut s = Segmenter::new(1_000_000, 0, false);
        let decisions: Vec<_> = (0..100).map(|i| s.push(&audio(i * 1024))).collect();
        // 1024-sample packets at 48 kHz: the first pts ≥ 1 s is packet 47 (48128), ≥ 2 s is packet 94 (96256).
        let cut_at: Vec<usize> = decisions
            .iter()
            .enumerate()
            .filter(|(_, d)| matches!(d, Decision::Cut { .. }))
            .map(|(i, _)| i)
            .collect();
        assert_eq!(cut_at, vec![47, 94]);
    }

    #[test]
    fn push_start_from_audio_is_replaced_by_an_earlier_video_pts() {
        let mut s = Segmenter::new(1_000_000, 0, true);
        s.push(&audio(48_000)); // 1.0 s
        s.push(&video(6_400, true)); // 0.5 s: the run starts here
        assert_eq!(s.push(&video(12_800, true)), Decision::Continue); // 1.0 − 0.5 < 1
        assert_eq!(s.push(&video(19_200, true)), Decision::Cut { finished: 0 }); // 1.5 − 0.5 ≥ 1
    }

    /// the muxer compares and subtracts the start as a bare number (`hls_write_packet`): an audio start at 5.803 s
    /// (1/48000) is replaced by a video pts at 5.875 s (1/16000), a smaller number, and the cuts follow the video's start.
    #[test]
    fn push_start_is_compared_and_subtracted_as_a_bare_number() {
        const VIDEO_16K: Rational = Rational { num: 1, den: 16000 };
        let video16 = |pts, keyframe| PacketInfo {
            time_base: VIDEO_16K,
            ..video(pts, keyframe)
        };
        let mut s = Segmenter::new(6_000_000, 0, true);
        s.push(&audio(278_544));
        s.push(&video16(94_000, true));
        assert_eq!(s.push(&video16(189_328, true)), Decision::Continue); // 11.833 − 5.875 < 6
        assert_eq!(s.push(&video16(221_312, true)), Decision::Cut { finished: 0 }); // 13.832 − 5.875 ≥ 6
        // A video pts that is a larger number than the audio start leaves it, and the difference mixes the bases.
        let mut s = Segmenter::new(6_000_000, 0, true);
        s.push(&audio(48_000)); // 1.0 s
        assert_eq!(s.push(&video(64_000, true)), Decision::Continue); // 5.0 s, the first video packet
        assert_eq!(s.push(&video(102_400, true)), Decision::Continue); // 8.0 s: (102400 − 48000) / 12800 < 6
        assert_eq!(s.push(&video(124_800, true)), Decision::Cut { finished: 0 }); // (124800 − 48000) / 12800 = 6
    }

    #[test]
    fn push_copyts_restart_cuts_relative_to_its_own_first_pts() {
        // A restart at -ss 2: the first pts is 25600, the first cut 1 s later.
        let mut s = Segmenter::new(1_000_000, 1, true);
        assert_eq!(s.push(&video(25_600, true)), Decision::Continue);
        assert_eq!(s.current_number(), 1);
        assert_eq!(s.push(&video(38_400, true)), Decision::Cut { finished: 1 });
    }

    #[test]
    fn push_packets_without_pts_or_with_a_zero_time_base_are_ignored() {
        let mut s = Segmenter::new(1, 0, true);
        let no_pts = PacketInfo {
            pts: None,
            ..video(0, true)
        };
        assert_eq!(s.push(&no_pts), Decision::Continue);
        let zero = PacketInfo {
            time_base: Rational { num: 1, den: 0 },
            ..video(5, true)
        };
        assert_eq!(s.push(&zero), Decision::Continue);
        assert_eq!(s.number, 0);
        assert_eq!(s.push(&video(i64::MIN, true)), Decision::Continue);
        assert!(matches!(s.push(&video(i64::MAX, true)), Decision::Cut { .. }));
    }

    #[test]
    fn push_hostile_time_bases_do_not_overflow() {
        let huge = Rational {
            num: u64::MAX,
            den: u64::MAX - 1,
        };
        let mut s = Segmenter::new(u64::MAX, 0, true);
        for pts in [i64::MIN, -1, 0, 1, i64::MAX] {
            let _ = s.push(&PacketInfo {
                time_base: huge,
                ..video(pts, true)
            });
        }
    }
}
