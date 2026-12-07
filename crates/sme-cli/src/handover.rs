// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Mid-run hand-over to the fallback: when a
//! streamed HLS remux fails after segments were written, FFmpeg takes over from the first segment not yet written, as
//! Jellyfin or Stratos would restart it: the same command with `-ss` at that segment's key frame and `-start_number` of
//! its number. The playlist the fallback writes lists only its own segments, so it is completed with those `sme` wrote.

use sme_media::hls_playlist::Segment;
use sme_media::remux::session::segment_name;
use std::ffi::{OsStr, OsString};

/// The command restarted at a segment: `-ss <start>` and `-start_number <number>` replaced (an `-ss` is inserted before
/// the input when the command has none). `None` when the command has several of either option, no `-i`, or an option
/// without a value: the hand-over is then not proven and the run fails as before.
pub fn restart_args(args: &[OsString], start_us: i64, number: u64) -> Option<Vec<OsString>> {
    let find = |name: &str| -> Option<Option<usize>> {
        let mut at = args
            .iter()
            .enumerate()
            .filter(|(_, a)| a.as_os_str() == OsStr::new(name));
        let first = at.next().map(|(i, _)| i);
        if at.next().is_some() { None } else { Some(first) }
    };
    let ss_value = format!(
        "{}.{:06}",
        start_us.checked_div(1_000_000)?,
        start_us.checked_rem(1_000_000)?
    );
    if start_us < 0 {
        return None;
    }
    let mut out = args.to_vec();
    let start_number = find("-start_number")??;
    *out.get_mut(start_number + 1)? = number.to_string().into();
    match find("-ss")? {
        Some(i) => *out.get_mut(i + 1)? = ss_value.into(),
        None => {
            let input = find("-i")??;
            out.splice(input..input, [OsString::from("-ss"), ss_value.into()]);
        }
    }
    Some(out)
}

/// The segment file the failed run may have left half written: the number's name from the pattern, without `file:`.
pub fn partial_segment(pattern: &str, number: u64) -> Option<String> {
    let name = segment_name(pattern, number)?;
    Some(name.strip_prefix("file:").unwrap_or(&name).to_owned())
}

/// The playlist after a hand-over: the fallback's `text` with the `done` segments (those `sme` wrote) before its own,
/// `#EXT-X-MEDIA-SEQUENCE` set to `first_number` and the target duration the larger of both. `None` for a text that is not
/// a media playlist with segments.
pub fn merged_playlist(done: &[Segment], text: &str, first_number: u64) -> Option<String> {
    let mut lines: Vec<String> = text.lines().map(str::to_owned).collect();
    let first_inf = lines.iter().position(|l| l.starts_with("#EXTINF:"))?;
    let mut target = 0u64;
    let mut inserted = Vec::new();
    for segment in done {
        inserted.push(format!(
            "#EXTINF:{}.{:06},",
            segment.duration_us / 1_000_000,
            segment.duration_us % 1_000_000
        ));
        inserted.push(segment.uri.clone());
        target = target.max(segment.duration_us.div_ceil(1_000_000));
    }
    for line in &mut lines {
        if line.starts_with("#EXT-X-MEDIA-SEQUENCE:") {
            *line = format!("#EXT-X-MEDIA-SEQUENCE:{first_number}");
        } else if let Some(value) = line.strip_prefix("#EXT-X-TARGETDURATION:") {
            let theirs: u64 = value.trim().parse().ok()?;
            *line = format!("#EXT-X-TARGETDURATION:{}", theirs.max(target));
        }
    }
    lines.splice(first_inf..first_inf, inserted);
    Some(lines.join("\n") + "\n")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn os(list: &[&str]) -> Vec<OsString> {
        list.iter().map(OsString::from).collect()
    }

    #[test]
    fn restart_args_replaces_ss_and_start_number() {
        let args = os(&["-ss", "0", "-i", "in.mkv", "-start_number", "0", "x"]);
        let got = restart_args(&args, 12_040_000, 2).unwrap();
        assert_eq!(
            got,
            os(&["-ss", "12.040000", "-i", "in.mkv", "-start_number", "2", "x"])
        );
    }

    #[test]
    fn restart_args_inserts_ss_before_the_input() {
        let args = os(&["-i", "in.mkv", "-start_number", "0"]);
        let got = restart_args(&args, 6_000_000, 1).unwrap();
        assert_eq!(got, os(&["-ss", "6.000000", "-i", "in.mkv", "-start_number", "1"]));
    }

    #[test]
    fn restart_args_refuses_what_is_not_unique() {
        assert!(restart_args(&os(&["-ss", "1", "-ss", "2", "-i", "a", "-start_number", "0"]), 1, 1).is_none());
        assert!(restart_args(&os(&["-i", "a"]), 1, 1).is_none());
        assert!(restart_args(&os(&["-i", "a", "-start_number"]), 1, 1).is_none());
        assert!(restart_args(&os(&["-i", "a", "-start_number", "0"]), -1, 1).is_none());
    }

    #[test]
    fn partial_segment_drops_file_prefix() {
        assert_eq!(partial_segment("file:seg%d.m4s", 3).as_deref(), Some("seg3.m4s"));
        assert_eq!(partial_segment("seg.m4s", 3), None);
    }

    #[test]
    fn merged_playlist_puts_done_segments_first() {
        let text = "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:6\n#EXT-X-MEDIA-SEQUENCE:2\n#EXT-X-PLAYLIST-TYPE:VOD\n\
                    #EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:6.000000,\nseg2.mp4\n#EXT-X-ENDLIST\n";
        let done = [Segment::new("seg0.mp4", 6_000_000), Segment::new("seg1.mp4", 6_500_000)];
        let got = merged_playlist(&done, text, 0).unwrap();
        assert_eq!(
            got,
            "#EXTM3U\n#EXT-X-VERSION:7\n#EXT-X-TARGETDURATION:7\n#EXT-X-MEDIA-SEQUENCE:0\n#EXT-X-PLAYLIST-TYPE:VOD\n\
             #EXT-X-MAP:URI=\"init.mp4\"\n#EXTINF:6.000000,\nseg0.mp4\n#EXTINF:6.500000,\nseg1.mp4\n#EXTINF:6.000000,\nseg2.mp4\n\
             #EXT-X-ENDLIST\n"
        );
        assert!(merged_playlist(&done, "#EXTM3U\n", 0).is_none());
    }
}
