// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: port the end scan over a bounded packet source, TS-03.
// Derived from: jellyfin-ffmpeg/libavformat/demux.c @ 7250de8375a4

//! PTS duration estimates from unparsed PES packets (`estimate_timings_from_pts`, demux.c:1869–1979).

use super::{FormatTimes, StreamTimes, update_stream_timings};
use crate::malformed::{Error, Malformed, Result};

/// Bytes in the first seek and read window (`DURATION_DEFAULT_MAX_READ_SIZE`).
const WINDOW: u64 = 250_000;
/// Number of retries after the first scan (`DURATION_DEFAULT_MAX_RETRY`).
const RETRIES: u32 = 6;
/// Maximum physical end window requested by the default PTS estimate.
pub(crate) const MAX_END_WINDOW: u64 = WINDOW << RETRIES;

/// A packet from the end scan, before frame splitting by the codec parser.
#[derive(Debug, Clone, Copy)]
pub struct EndPacket {
    /// Index in the analyzed stream list.
    pub stream: usize,
    /// PES payload size, counted against the scan budget.
    pub size: u64,
    /// Presentation timestamp in the stream's time base.
    pub pts: Option<i64>,
    /// Packet duration, or the duration of one frame as estimated without the parser.
    pub duration: i64,
}

/// Seekable source of unparsed packets for the end scan.
pub trait EndScan {
    /// Starts a fresh scan at a byte offset, clearing buffered packets and resynchronizing as needed.
    ///
    /// # Errors
    ///
    /// Returns a source error if it cannot start the scan.
    fn seek(&mut self, offset: u64) -> Result<()>;

    /// Reads one packet or returns `None` at EOF.
    ///
    /// # Errors
    ///
    /// Returns a source error if the packet cannot be read.
    fn next_packet(&mut self) -> Result<Option<EndPacket>>;
}

/// Estimates stream durations from the first analyzed timestamp and successive end scans.
///
/// Callers resolve each stream's start timestamp before calling this function. Audio and video streams are
/// required for early termination. Subtitle and data streams are optional (`StreamTimes::text`).
///
/// # Errors
///
/// Passes through source errors and returns malformed for invalid packet or stream timing values.
pub fn estimate_from_pts(streams: &mut [StreamTimes], file_size: u64, source: &mut dyn EndScan) -> Result<FormatTimes> {
    let invalid = |offset| Error::Malformed(Malformed::new(offset, "invalid PTS duration scan timing"));
    let mut last_duration = vec![None::<i64>; streams.len()];
    let mut found_duration = false;
    for retry in 0..=RETRIES {
        let mut is_end = found_duration;
        let offset = file_size.saturating_sub(WINDOW << retry);
        let budget = WINDOW << retry.saturating_sub(1);
        source.seek(offset)?;

        let mut read_size = 0;
        while read_size < budget {
            let Some(packet) = source.next_packet()? else {
                break;
            };
            // Charge even an empty packet so a source that fails to make progress cannot loop indefinitely.
            read_size += packet.size.max(1).min(budget);
            let (Some(stream), Some(last)) = (streams.get_mut(packet.stream), last_duration.get_mut(packet.stream))
            else {
                return Err(invalid(offset));
            };
            let (Some(pts), Some(start)) = (packet.pts, stream.start) else {
                continue;
            };
            let (num, den) = stream.time_base;
            if num <= 0 || den <= 0 || packet.duration < 0 {
                return Err(invalid(offset));
            }
            let duration = pts
                .checked_add(packet.duration)
                .and_then(|end| end.checked_sub(start))
                .ok_or_else(|| invalid(offset))?;
            found_duration = true;
            if duration <= 0 {
                continue;
            }
            let close =
                last.is_some_and(|old| i128::from(duration.abs_diff(old)) < 60 * i128::from(den) / i128::from(num));
            if stream
                .duration
                .is_none_or(|current| last.is_none() || (current < duration && close))
            {
                stream.duration = Some(duration);
            }
            *last = Some(duration);
        }

        is_end |= streams.iter().all(|stream| stream.text || stream.duration.is_some());
        if is_end || offset == 0 {
            break;
        }
    }
    let mut format = FormatTimes::default();
    update_stream_timings(streams, &mut format, i64::try_from(file_size).ok());
    Ok(format)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Recorded {
        windows: std::vec::IntoIter<Vec<EndPacket>>,
        seeks: Vec<u64>,
        packets: std::vec::IntoIter<EndPacket>,
    }

    impl EndScan for Recorded {
        fn seek(&mut self, offset: u64) -> Result<()> {
            self.seeks.push(offset);
            self.packets = self.windows.next().unwrap_or_default().into_iter();
            Ok(())
        }

        fn next_packet(&mut self) -> Result<Option<EndPacket>> {
            Ok(self.packets.next())
        }
    }

    fn packet(stream: usize, pts: i64) -> EndPacket {
        EndPacket {
            stream,
            pts: Some(pts),
            size: 1000,
            duration: 3_600,
        }
    }

    #[test]
    fn retries_for_missing_stream_and_rejects_isolated_timestamp_jump() -> Result<()> {
        let mut source = Recorded {
            windows: vec![
                vec![packet(0, 360_000), packet(0, 9_000_000)],
                vec![packet(0, 356_400), packet(1, 352_800), packet(0, 363_600)],
            ]
            .into_iter(),
            packets: Vec::new().into_iter(),
            seeks: Vec::new(),
        };
        let mut streams = [StreamTimes {
            time_base: (1, 90_000),
            start: Some(90_000),
            duration: None,
            bit_rate: 0,
            text: false,
            video_with_packets: false,
        }; 2];
        let format = estimate_from_pts(&mut streams, 1_000_000, &mut source)?;
        assert_eq!(source.seeks, [750_000, 500_000]);
        assert_eq!(streams.map(|stream| stream.duration), [Some(277_200), Some(266_400)]);
        assert_eq!(format.start_us, Some(1_000_000));
        assert_eq!(format.duration_us, Some(3_080_000));
        Ok(())
    }
}
