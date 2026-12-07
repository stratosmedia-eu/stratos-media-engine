// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! The stable stand-in for the `cli_args` fuzz target: Jellyfin's and Stratos's direct-stream commands and
//! Stratos's probe command as NUL-separated bytes, every byte set to 0x00, 0xFF and flipped, and every truncation,
//! through the parser, the route and the remux plan. Each returns; none opens a file.

use sme_cli::args::parse_with_program;
use sme_cli::remux_mode::plan;
use sme_cli::route::{Route, route_args};

const COMMANDS: [&str; 3] = [
    "ffmpeg -nostdin -i in.mkv -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map 0:a:0 -codec:v:0 copy \
     -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
     -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 -hls_segment_filename \
     seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 -hls_segment_options movflags=+frag_discont+skip_sidx -y \
     out/index.m3u8",
    "ffmpeg -hide_banner -nostdin -v error -y -progress pipe:1 -nostats -ss 12.5 -protocol_whitelist http,tcp -i \
     http://127.0.0.1:5000/media/abc -map 0:v:0 -map 0:a:1 -c:v copy -c:a copy -map_metadata -1 -map_chapters -1 \
     -copyts -output_ts_offset 12.5 -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event \
     -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename file:/t/%d.m4s \
     -start_number 2 file:/t/main.m3u8",
    "ffprobe -v error -print_format json -show_format -show_streams -show_chapters -protocol_whitelist http,tcp -i \
     http://127.0.0.1:8096/media/lease",
];

fn run(data: &[u8]) -> Route {
    let args: Vec<String> = data
        .split(|&b| b == 0)
        .map(|a| String::from_utf8_lossy(a).into_owned())
        .collect();
    if let Ok(command) = parse_with_program(&args) {
        let _ = plan(&command);
    }
    route_args(&args)
}

#[test]
fn every_mutation_and_truncation_of_the_served_commands_returns() {
    for command in COMMANDS {
        let original: Vec<u8> = command.split_whitespace().collect::<Vec<_>>().join("\0").into_bytes();
        assert!(
            matches!(run(&original), Route::Handled(_)),
            "{command}: served as it is"
        );
        let mut data = original.clone();
        for at in 0..data.len() {
            for value in [0x00, 0xFF, original[at] ^ 0x80] {
                data[at] = value;
                let _ = run(&data);
            }
            data[at] = original[at];
            let _ = run(&original[..at]);
        }
    }
}
