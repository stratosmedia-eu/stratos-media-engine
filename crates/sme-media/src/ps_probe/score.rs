// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) 2000, 2001, 2002 Fabrice Bellard
// Copyright (c) Stratos Contributors. Modified: reproduce MPEG program-stream probe scores, TS-06.
// Derived from: jellyfin-ffmpeg/libavformat/mpeg.c @ 7250de8375a4

use crate::mpeg2_sequence::next_start_code;

// format.c's av_probe_input_buffer2 grows the buffer from 2 KiB. Only the strong program-stream
// score is modeled; a low or ambiguous score remains with the reference.
const MIN_PROBE: usize = 2048;
const MAX_PROBE: usize = 1 << 20;
const RETRY_SCORE: u32 = 25;

pub(super) fn probe_score(data: &[u8]) -> Option<u32> {
    for size in std::iter::successors(Some(MIN_PROBE), |&n| (n < MAX_PROBE).then_some(n * 2)) {
        let prefix = data.get(..size).unwrap_or(data);
        if let Some(score) = score_prefix(prefix) {
            return Some(score);
        }
        if size >= data.len() {
            break;
        }
    }
    None
}

/// The `check_pes` acceptance conditions in mpeg.c:37–56, after the length field.
fn is_pes(header: &[u8]) -> bool {
    let pes2 = matches!(header, [first, flags, _, next, ..] if first & 0xc0 == 0x80
        && flags & 0xc0 != 0x40 && (flags & 0xc0 == 0 || (flags & 0xc0) >> 2 == next & 0xf0));
    let fill = header.iter().take_while(|&&byte| byte == 0xff).count();
    let Some(header) = header.get(fill..) else {
        return pes2;
    };
    let start = if header.first().is_some_and(|byte| byte & 0xc0 == 0x40) {
        2
    } else {
        0
    };
    let pes1 = match header.get(start..).unwrap_or_default() {
        [0x0f, ..] => true,
        [a, _, c, _, e, f, _, h, _, j, ..] if a & 0xf0 == 0x30 => (a & c & e & f & h & j & 1) != 0,
        [a, _, c, _, e, ..] if a & 0xf0 == 0x20 => (a & c & e & 1) != 0,
        _ => false,
    };
    pes1 || pes2
}

/// `mpegps_probe`, mpeg.c:64–117. Stop at a high-confidence score from pack and system/PES headers.
fn score_prefix(data: &[u8]) -> Option<u32> {
    let (mut system, mut packs, mut private, mut video, mut audio, mut invalid) = (0u32, 0u32, 0u32, 0u32, 0u32, 0u32);
    let (mut cursor, mut end_video) = (0, 0);
    while let Some((at, code)) = next_start_code(data, cursor, data.len()) {
        cursor = at + 4;
        let after = data.get(cursor..).unwrap_or_default();
        let len = after
            .first_chunk::<2>()
            .map_or(0, |bytes| usize::from(u16::from_be_bytes(*bytes)));
        let pes = end_video <= at + 3 && after.get(2..).is_some_and(is_pes);
        match code {
            0xbb => system += 1,
            0xba if after
                .first()
                .is_some_and(|byte| byte & 0xc0 == 0x40 || byte & 0xf0 == 0x20) =>
            {
                packs += 1
            }
            0xe0..=0xef if pes => {
                end_video = at + 3 + len;
                video += 1;
            }
            0xc0..=0xdf if pes => {
                audio += 1;
                cursor += len;
            }
            0xbd if pes => {
                private += 1;
                cursor += len;
            }
            0xfd if pes => video += 1,
            0xc0..=0xef | 0xbd => invalid += 1,
            _ => {}
        }
    }
    if system > invalid && system * 9 <= packs * 10 {
        if audio > 12 || video > 3 || packs > 2 {
            Some(52)
        } else if audio + video + packs > 1 {
            Some(RETRY_SCORE + 1)
        } else {
            None
        }
    } else if packs > invalid && (private + video + audio) * 10 >= packs * 9 && packs > 2 {
        Some(52)
    } else {
        None
    }
}
