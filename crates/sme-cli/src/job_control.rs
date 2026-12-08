// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000-2003 Fabrice Bellard
// Copyright (c) 2023 Anton Khirnov
// Copyright (c) Stratos Contributors. Modified: cooperative control of piped HLS jobs, 2026-12-08.
// Derived from: jellyfin-ffmpeg/fftools/ffmpeg.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/fftools/ffmpeg_sched.c @ 7250de8375a4
// Derived from: jellyfin-ffmpeg/debian/patches/0028-add-pause-support-for-ffmpeg-cli.patch @ 7250de8375a4

//! The HLS run checks its input pipe between packets, on the scheduler's statistics interval.

use sme_media::probe::{Rational, TimeValue};
use sme_media::remux::session::Packet;
use std::fmt::Write;
use std::io::{self, Read};
use std::ops::ControlFlow;
use std::time::Duration;

const MIN_KEY_INTERVAL: Duration = Duration::from_millis(100);
const PAUSED: &str = "\nTranscoding is paused. Press [u] to resume.";
const HELP: &str =
    "key    function\n?      show this help\np      pause transcoding\nq      quit\nu      unpause transcoding";

pub(crate) struct Keyboard<R> {
    reader: Option<R>,
    next_check: Duration,
    paused_at: Option<Duration>,
    paused: Duration,
}

impl<R: Read> Keyboard<R> {
    pub(crate) fn new(reader: Option<R>, start: Duration, period: Duration) -> Self {
        Self {
            reader,
            next_check: start.saturating_add(period),
            paused_at: None,
            paused: Duration::ZERO,
        }
    }

    pub(crate) fn active_elapsed(&self, now: Duration) -> Duration {
        let current_pause = self.paused_at.map_or(Duration::ZERO, |start| now.saturating_sub(start));
        now.saturating_sub(self.paused).saturating_sub(current_pause)
    }

    // FFmpeg checks for quit before its pause handling. Any other input, including EOF, resumes a paused job.
    fn poll(&mut self, now: Duration, period: Duration, mut notice: impl FnMut(&str)) -> ControlFlow<()> {
        if now < self.next_check {
            return ControlFlow::Continue(());
        }
        let Some(reader) = self.reader.as_mut() else {
            return ControlFlow::Continue(());
        };
        self.next_check = now.saturating_add(period.max(MIN_KEY_INTERVAL));
        let mut key = [0];
        let key = match reader.read(&mut key) {
            Ok(0) => {
                self.reader = None;
                None
            }
            Ok(_) => Some(key[0]),
            Err(err) if matches!(err.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::Interrupted) => {
                return ControlFlow::Continue(());
            }
            Err(_) => {
                self.reader = None;
                None
            }
        };
        if key == Some(b'q') {
            return ControlFlow::Break(());
        }
        if let Some(start) = self.paused_at.take() {
            self.paused = self.paused.saturating_add(now.saturating_sub(start));
        }
        match key {
            Some(b'p') => {
                self.paused_at = Some(now);
                notice(PAUSED);
            }
            Some(b'?') => notice(HELP),
            _ => {}
        }
        ControlFlow::Continue(())
    }

    pub(crate) fn check(&mut self, clock: &dyn crate::remux_mode::Clock, period: Duration) -> ControlFlow<()> {
        loop {
            let now = clock.elapsed();
            self.poll(now, period, |message| eprintln!("{message}"))?;
            if self.paused_at.is_none() {
                return ControlFlow::Continue(());
            }
            std::thread::sleep(self.next_check.saturating_sub(now));
        }
    }
}

/// The most recent decode-time endpoint of each mapped stream (`send_to_mux` and `trailing_dts`).
pub(crate) struct Progress {
    streams: Vec<(usize, Option<i64>)>,
    copy_ts: bool,
    first_pts: Option<i64>,
    has_video: bool,
}

impl Progress {
    pub(crate) fn new(streams: &[usize], copy_ts: bool, has_video: bool) -> Self {
        Self {
            streams: streams.iter().map(|&stream| (stream, None)).collect(),
            copy_ts,
            first_pts: None,
            has_video,
        }
    }

    pub(crate) fn observe(&mut self, packet: Packet, time_base: Rational) {
        let Some((_, endpoint)) = self.streams.iter_mut().find(|(stream, _)| *stream == packet.stream) else {
            return;
        };
        let dts = packet.dts.saturating_add(i64::from(packet.duration));
        let time = TimeValue {
            ticks: dts.unsigned_abs(),
            time_base,
        };
        *endpoint = time
            .in_units(1_000_000)
            .and_then(|us| i64::try_from(us).ok())
            .map(|us| if dts < 0 { -us } else { us });
    }

    pub(crate) fn block(&mut self, frames: u64, elapsed: Duration) -> String {
        let pts = self
            .streams
            .iter()
            .map(|(_, time)| *time)
            .reduce(|first, second| Some(first?.min(second?)))
            .flatten();
        let pts = pts.map(|pts| {
            if self.copy_ts && self.first_pts.is_none() && pts > 1 {
                self.first_pts = Some(pts);
            }
            pts.saturating_sub(self.first_pts.unwrap_or(0))
        });
        let mut text = String::new();
        let active = elapsed.as_secs_f32();
        if self.has_video {
            let fps = if active > 1.0 { frames as f32 / active } else { 0.0 };
            let _ = write!(text, "frame={frames}\nfps={fps:.2}\nstream_0_0_q=-1.0\n");
        }
        text.push_str("bitrate=N/A\ntotal_size=N/A\n");
        if let Some(pts) = pts {
            let sign = if pts < 0 { "-" } else { "" };
            let us = pts.unsigned_abs();
            let secs = us / 1_000_000;
            let _ = write!(
                text,
                "out_time_us={pts}\nout_time_ms={pts}\nout_time={sign}{:02}:{:02}:{:02}.{:06}\n",
                secs / 3600,
                secs / 60 % 60,
                secs % 60,
                us % 1_000_000,
            );
        } else {
            text.push_str("out_time_us=N/A\nout_time_ms=N/A\nout_time=N/A\n");
        }
        text.push_str("dup_frames=0\ndrop_frames=0\n");
        let speed = pts
            .filter(|&pts| pts >= 0 && active > 0.0)
            .map(|pts| speed_text(pts as f64 / 1_000_000.0 / f64::from(active)));
        if let Some(speed) = speed {
            let _ = writeln!(text, "speed={speed:>4}x");
        } else {
            text.push_str("speed=N/A\n");
        }
        text.push_str("progress=continue\n");
        text
    }
}

/// The three significant digits of `print_report`'s `%.3g` speed (always nonnegative here).
fn speed_text(value: f64) -> String {
    if value == 0.0 {
        return "0".to_owned();
    }
    let scientific = format!("{value:.2e}");
    let (mantissa, power) = scientific.split_once('e').expect("scientific notation");
    let power = power.parse::<i32>().expect("scientific exponent");
    if !(-4..3).contains(&power) {
        return format!("{}e{power:+03}", mantissa.trim_end_matches('0').trim_end_matches('.'));
    }
    let precision = usize::try_from((2 - power).max(0)).expect("0 to 6 digits");
    let decimal = format!("{value:.precision$}");
    if precision == 0 {
        decimal
    } else {
        decimal.trim_end_matches('0').trim_end_matches('.').to_owned()
    }
}

/// Reopen a redirected Linux pipe so nonblocking mode affects only this handle. Terminal settings and the inherited
/// descriptor are untouched. Only the binary calls this, after its usual input and output checks have succeeded.
#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64")))]
pub(crate) fn piped_stdin() -> Option<std::fs::File> {
    use std::os::unix::fs::{FileTypeExt, OpenOptionsExt};
    const O_NONBLOCK: i32 = 0o4000;
    let fd = "/proc/self/fd/0";
    if !std::fs::metadata(fd).ok()?.file_type().is_fifo() {
        return None;
    }
    std::fs::OpenOptions::new()
        .read(true)
        .custom_flags(O_NONBLOCK)
        .open(fd)
        .ok()
}

#[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64"))))]
pub(crate) fn piped_stdin() -> Option<std::fs::File> {
    None
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Pipe(std::collections::VecDeque<Option<u8>>);

    impl Read for Pipe {
        fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
            match self.0.pop_front() {
                Some(Some(byte)) => {
                    buf[0] = byte;
                    Ok(1)
                }
                Some(None) => Err(io::ErrorKind::WouldBlock.into()),
                None => Ok(0),
            }
        }
    }

    #[test]
    fn pause_counts_only_active_time_until_resume_then_quit() {
        let period = Duration::from_millis(500);
        let pipe = Pipe([Some(b'p'), None, Some(b'u'), Some(b'q')].into());
        let mut keys = Keyboard::new(Some(pipe), Duration::ZERO, period);
        let mut messages = Vec::new();
        let mut notice = |text: &str| messages.push(text.to_owned());
        assert!(keys.poll(Duration::from_millis(499), period, &mut notice).is_continue());
        assert!(keys.paused_at.is_none());
        assert!(keys.poll(period, period, &mut notice).is_continue());
        assert_eq!(keys.paused_at, Some(period));
        assert!(keys.poll(period * 2, period, &mut notice).is_continue());
        assert_eq!(keys.active_elapsed(period * 2), period);
        assert!(keys.poll(period * 3, period, &mut notice).is_continue());
        assert_eq!(keys.active_elapsed(period * 3), period);
        assert_eq!(keys.paused_at, None);
        assert!(keys.poll(period * 4, period, notice).is_break());
        assert_eq!(messages, [PAUSED]);
    }

    #[test]
    fn progress_uses_the_trailing_decode_time_and_copy_timestamp_origin() {
        use sme_media::remux::session::ByteRange;
        let mut progress = Progress::new(&[2, 4], true, true);
        let clock = Rational { num: 1, den: 1000 };
        let mut packet = Packet {
            stream: 2,
            dts: 1500,
            pts: Some(1680),
            duration: 40,
            keyframe: false,
            data: ByteRange { offset: 0, size: 0 },
        };
        progress.observe(packet, clock);
        let missing = progress.block(20, Duration::from_millis(500));
        assert!(missing.contains("out_time_us=N/A\nout_time_ms=N/A\nout_time=N/A\n"));
        packet.stream = 4;
        packet.dts = 1510;
        progress.observe(packet, clock);
        let first = progress.block(21, Duration::from_secs(1));
        assert!(first.contains("frame=21\nfps=0.00\nstream_0_0_q=-1.0\n"));
        assert!(first.contains("out_time_us=0\nout_time_ms=0\nout_time=00:00:00.000000\n"));
        packet.stream = 2;
        packet.dts = 2510;
        progress.observe(packet, clock);
        packet.stream = 4;
        packet.dts = 2500;
        progress.observe(packet, clock);
        let next = progress.block(50, Duration::from_secs(2));
        assert!(next.starts_with("frame=50\nfps=25.00\n"));
        assert!(next.contains("out_time_us=1000000\nout_time_ms=1000000\nout_time=00:00:01.000000\n"));
        assert!(next.ends_with("speed= 0.5x\nprogress=continue\n"));
    }

    #[test]
    fn paused_pipe_eof_and_help_follow_the_reference_commands() {
        let period = Duration::from_millis(500);
        let pipe = Pipe([Some(b'?'), Some(b'p')].into());
        let mut keys = Keyboard::new(Some(pipe), Duration::ZERO, period);
        let mut messages = Vec::new();
        let mut notice = |text: &str| messages.push(text.to_owned());
        assert!(keys.poll(period, period, &mut notice).is_continue());
        assert!(keys.poll(period * 2, period, &mut notice).is_continue());
        assert!(keys.paused_at.is_some());
        assert!(keys.poll(period * 3, period, notice).is_continue());
        assert!(keys.paused_at.is_none());
        assert!(keys.reader.is_none());
        assert_eq!(messages, [HELP, PAUSED]);
    }
}
