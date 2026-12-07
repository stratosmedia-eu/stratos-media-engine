// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! Property tests for the command-line parser and the router (`proptest`, a dev-dependency of this crate only): random
//! argument vectors never panic, and the router's contract holds for generated commands (never guesses: an unknown
//! option anywhere is a fallback; a handled command always parses). Failures are not persisted to a file; a failing case
//! is printed with its seed and minimised, and should become a unit test.

use proptest::prelude::*;
use proptest::test_runner::{Config, FileFailurePersistence};
use sme_cli::args::{Program, parse, parse_fragment, parse_map, parse_with_program};
use sme_cli::route::{Route, decide, route_args};
use sme_cli::stream_spec::StreamSpec;

fn config() -> ProptestConfig {
    Config {
        cases: 1000,
        failure_persistence: Some(Box::new(FileFailurePersistence::Off)),
        ..Config::default()
    }
}

/// A token as it can appear on a command line: option-like, number-like, path-like, a specifier, a filter, or noise.
fn token() -> impl Strategy<Value = String> {
    prop_oneof![
        3 => prop::sample::select(vec![
            "-i", "-y", "-n", "-f", "-c", "-codec", "-c:v", "-c:a:0", "-map", "-ss", "-t", "-vf", "-af", "-filter_complex", "-hls_time",
            "-hls_segment_type", "-hls_segment_options", "-start_number", "-copyts", "-nostdin", "-threads", "-v", "-print_format",
            "-show_streams", "-show_format", "-show_chapters", "-vn", "-bsf:v", "-tag:v:0", "-map_metadata", "-unknown_option", "--", "-",
        ]).prop_map(str::to_owned),
        2 => prop::sample::select(vec![
            "copy", "hls", "fmp4", "mpegts", "json", "0:v:0", "0:a:0?", "-0:s", "[v]", "0", "6", "-1", "disabled", "vod", "in.mkv", "in.mp4",
            "out.m3u8", "concat:a|b", "rtsp://h/x", "movflags=+frag_discont+skip_sidx", "scale=640:360,format=yuv420p", "a:m:language:eng", "v:0",
        ]).prop_map(str::to_owned),
        2 => "[ -~]{0,12}",
        1 => any::<String>(),
        1 => "-[a-z_:0-9?]{0,10}",
    ]
}

fn arguments() -> impl Strategy<Value = Vec<String>> {
    prop::collection::vec(token(), 0..30)
}

const REMUX: &[&str] = &[
    "-nostdin",
    "-i",
    "in.mkv",
    "-map_metadata",
    "-1",
    "-map_chapters",
    "-1",
    "-threads",
    "1",
    "-map",
    "0:v:0",
    "-map",
    "0:a:0",
    "-codec:v:0",
    "copy",
    "-codec:a:0",
    "copy",
    "-copyts",
    "-avoid_negative_ts",
    "disabled",
    "-max_muxing_queue_size",
    "2048",
    "-f",
    "hls",
    "-max_delay",
    "5000000",
    "-hls_time",
    "6",
    "-hls_segment_type",
    "fmp4",
    "-hls_fmp4_init_filename",
    "init.mp4",
    "-start_number",
    "0",
    "-hls_segment_filename",
    "seg%d.mp4",
    "-hls_playlist_type",
    "vod",
    "-hls_list_size",
    "0",
    "-hls_segment_options",
    "movflags=+frag_discont+skip_sidx",
    "-y",
    "out.m3u8",
];

fn owned(args: &[&str]) -> Vec<String> {
    args.iter().map(|s| (*s).to_owned()).collect()
}

proptest! {
    #![proptest_config(config())]

    #[test]
    fn parse_random_arguments_never_panics_for_either_program(args in arguments()) {
        let _ = parse(Program::Ffmpeg, &args);
        let _ = parse(Program::Ffprobe, &args);
        let _ = parse_fragment(Program::Ffmpeg, &args);
        let _ = parse_fragment(Program::Ffprobe, &args);
    }

    #[test]
    fn route_random_arguments_never_panics_and_a_handled_one_parses(args in arguments(), program in prop::sample::select(vec!["ffmpeg", "ffprobe", "sme", ""])) {
        let mut full = vec![program.to_owned()];
        full.extend(args);
        let route = route_args(&full);
        if matches!(route, Route::Handled(_)) {
            prop_assert!(parse_with_program(&full).is_ok());
        }
    }

    #[test]
    fn parse_is_deterministic(args in arguments()) {
        prop_assert_eq!(parse(Program::Ffmpeg, &args), parse(Program::Ffmpeg, &args));
    }

    #[test]
    fn stream_specifier_and_map_parsers_never_panic_on_any_text(text in any::<String>()) {
        let _ = StreamSpec::parse(&text);
        let _ = parse_map(&text);
    }

    #[test]
    fn stream_specifier_that_parses_is_plain_ascii_without_surprises(text in "[a-zA-Z0-9:#?\\-]{0,12}") {
        if StreamSpec::parse(&text).is_ok() {
            prop_assert!(text.is_ascii());
            prop_assert!(!text.is_empty());
        }
    }

    #[test]
    fn an_unknown_option_anywhere_makes_the_remux_a_fallback(position in 0usize..=REMUX.len(), name in "[a-z]{3,10}") {
        // Names that happen to be known options are not unknown: skip them.
        prop_assume!(!REMUX.iter().any(|a| *a == format!("-{name}")) && !["i", "f", "c", "y", "n", "v", "t", "ss", "to", "re", "an", "vn", "sn", "dn", "b", "r", "ac", "ab", "tag", "map", "vf", "af", "bsf", "crf", "rc", "level", "preset", "profile", "quality", "strict", "threads", "codec", "acodec", "vcodec", "scodec", "maxrate", "bufsize"].contains(&name.as_str()));
        let mut args = owned(REMUX);
        args.insert(position, format!("-{name}"));
        // A value after the unknown option keeps the shape plausible whatever its position.
        args.insert(position + 1, "1".to_owned());
        let mut full = vec!["ffmpeg".to_owned()];
        full.extend(args);

        prop_assert!(matches!(route_args(&full), Route::Fallback(_)), "{full:?}");
    }

    #[test]
    fn varying_the_allowed_values_keeps_the_remux_handled(seconds in 1u32..=60, start in 0u32..10_000, offset in prop::option::of(0u32..100_000), hvc1 in any::<bool>()) {
        let mut args = owned(REMUX);
        let hls_time = args.iter().position(|a| a == "-hls_time").map(|i| i + 1).expect("-hls_time is in the base line");
        args[hls_time] = seconds.to_string();
        let start_number = args.iter().position(|a| a == "-start_number").map(|i| i + 1).expect("-start_number is in the base line");
        args[start_number] = start.to_string();
        if let Some(offset) = offset {
            let input = args.iter().position(|a| a == "-i").expect("-i is in the base line");
            args.insert(input, "-ss".to_owned());
            args.insert(input + 1, offset.to_string());
        }
        if hvc1 {
            let video = args.iter().position(|a| a == "-codec:v:0").expect("video copy is in the base line");
            args.insert(video + 2, "-tag:v:0".to_owned());
            args.insert(video + 3, "hvc1".to_owned());
        }
        let command = parse(Program::Ffmpeg, &args).expect("the base line parses");

        prop_assert!(matches!(decide(&command), Route::Handled(_)), "{args:?}");
    }

    #[test]
    fn dropping_any_one_argument_never_panics_and_never_yields_a_handled_command_with_fewer_files(position in 0usize..REMUX.len()) {
        let mut args = owned(REMUX);
        args.remove(position);
        let mut full = vec!["ffmpeg".to_owned()];
        full.extend(args);

        if let Route::Handled(_) = route_args(&full) {
            let command = parse_with_program(&full).expect("handled implies parsed");
            prop_assert_eq!(command.inputs.len(), 1);
            prop_assert_eq!(command.outputs.len(), 1);
        }
    }
}

/// Stratos's direct-stream command (`HlsCommandFactory`) with the three time values left open.
fn stratos_with(ss: &str, offset: &str, hls_time: &str) -> Vec<String> {
    format!(
        "sme -hide_banner -nostdin -v error -y -progress pipe:1 -nostats -ss {ss} -i in.mp4 -map 0:v:0 -map 0:a:0 -c:v copy \
         -c:a copy -map_metadata -1 -map_chapters -1 -copyts -output_ts_offset {offset} -max_muxing_queue_size 2048 -f hls \
         -hls_time {hls_time} -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 \
         -hls_fmp4_init_filename init.mp4 -hls_segment_filename file:/t/%d.m4s -start_number 0 file:/t/main.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

proptest! {
    #![proptest_config(config())]

    /// Time values made of digits, `.`, `:`, signs and `e` never panic the parsers or the router, and a plain `S.fraction`
    /// value converts to the microseconds an independent computation gives.
    #[test]
    fn time_option_values_never_panic_and_plain_seconds_convert_exactly(
        ss in "[0-9.:+e-]{0,24}",
        offset in "[0-9.:+e-]{0,24}",
        hls_time in "[0-9.:+e-]{0,24}",
        whole in 0u64..1_000_000,
        fraction in "[0-9]{0,6}",
    ) {
        let _ = sme_cli::remux_mode::ss_micros(&ss);
        let _ = sme_cli::remux_mode::signed_micros(&offset);
        let args = stratos_with(&ss, &offset, &hls_time);
        if let Ok(command) = parse_with_program(&args) {
            let _ = sme_cli::remux_mode::plan(&command);
        }
        let _ = route_args(&args);
        let text = if fraction.is_empty() { whole.to_string() } else { format!("{whole}.{fraction}") };
        let padded: u64 = format!("{fraction:0<6}").parse().expect("six digits");
        let expected = i64::try_from(whole * 1_000_000 + padded).expect("fits");
        prop_assert_eq!(sme_cli::remux_mode::ss_micros(&text), Some(expected));
        prop_assert_eq!(sme_cli::remux_mode::signed_micros(&format!("-{text}")), Some(-expected));
    }
}

/// Stratos's running line with the two absolute `-map` indexes left open.
fn live_with(first: &str, second: &str) -> Vec<String> {
    format!(
        "sme -hide_banner -nostdin -v error -y -i in.mp4 -map 0:{first} -map 0:{second} -map_metadata -1 -map_chapters -1 \
         -sn -c:v copy -c:a copy -copyts -max_muxing_queue_size 2048 -f hls -hls_time 6 -hls_playlist_type event \
         -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename file:/t/segment-%d.m4s \
         -start_number 0 file:/t/ffmpeg.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

proptest! {
    #![proptest_config(config())]

    /// Random text as the absolute map indexes never panics the parser, the router or the plan; a plan exists only for two
    /// plain indexes below the limit (256), and then keeps them as given.
    #[test]
    fn absolute_map_indexes_never_panic_and_a_plan_keeps_the_indexes(first in "[0-9a-z:.+-]{0,8}", second in "[0-9a-z:.+-]{0,8}", a in 0u32..400, b in 0u32..400) {
        let args = live_with(&first, &second);
        if let Ok(command) = parse_with_program(&args) {
            let _ = sme_cli::remux_mode::plan(&command);
        }
        let _ = route_args(&args);
        let args = live_with(&a.to_string(), &b.to_string());
        let command = parse(Program::Ffmpeg, &args[1..]).expect("plain indexes parse");
        let planned = sme_cli::remux_mode::plan(&command);
        if a < 256 && b < 256 {
            prop_assert_eq!(planned.ok().and_then(|p| p.absolute_maps), Some([a as usize, b as usize]));
        } else {
            prop_assert!(!matches!(route_args(&args), Route::Handled(_)) || planned.is_ok());
        }
    }
}

/// Jellyfin's direct-stream command with the audio map option left open.
fn jellyfin_with_audio_map(map_a: &str) -> Vec<String> {
    format!(
        "ffmpeg -nostdin -i in.mkv -map_metadata -1 -map_chapters -1 -threads 1 -map 0:v:0 -map {map_a} -codec:v:0 copy \
         -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
         -hls_time 6 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 \
         -hls_segment_filename seg%d.mp4 -hls_playlist_type vod -hls_list_size 0 \
         -hls_segment_options movflags=+frag_discont+skip_sidx -y out.m3u8"
    )
    .split_whitespace()
    .map(str::to_owned)
    .collect()
}

proptest! {
    #![proptest_config(config())]

    /// Random text as the audio map never panics the parser, router or plan; a plan exists only for plain
    /// audio indexes below the limit (256), and then keeps the index.
    #[test]
    fn jellyfin_audio_map_never_panics_and_numeric_index_is_kept(
        map_text in "[0-9a-z:.+-?]{0,12}",
        index in 0u32..400,
    ) {
        let args = jellyfin_with_audio_map(&map_text);
        if let Ok(command) = parse_with_program(&args) {
            let _ = sme_cli::remux_mode::plan(&command);
        }
        let _ = route_args(&args);

        let map_arg = format!("0:a:{index}");
        let args = jellyfin_with_audio_map(&map_arg);
        let command = parse(Program::Ffmpeg, &args[1..]).expect("plain index parses");
        let planned = sme_cli::remux_mode::plan(&command);
        if index < 256 {
            prop_assert_eq!(planned.ok().map(|p| p.audio_index), Some(index as usize));
            prop_assert!(matches!(route_args(&args), Route::Handled(_)));
        } else {
            prop_assert!(matches!(route_args(&args), Route::Fallback(_)));
        }
    }
}
