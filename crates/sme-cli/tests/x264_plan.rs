// SPDX-License-Identifier: LGPL-2.1-or-later
// Copyright (c) Stratos Contributors. See LICENSE in the project root.

//! VID-02b, VID-03: the plan of Jellyfin's and Stratos's libx264 HLS lines (GPL build): what it takes from the command,
//! and the shapes it leaves to the fallback.

use sme_cli::args::parse_with_program;
use sme_cli::remux_mode::plan;

const LINE: &str = "ffmpeg -nostdin -analyzeduration 200M -probesize 1G -i in.mp4 -map_metadata -1 -map_chapters -1 \
     -threads 0 -map 0:0 -map 0:1 -map -0:s -codec:v:0 libx264 -preset veryfast -crf 23 -maxrate 2000000 -bufsize 4000000 \
     -profile:v:0 high -level 41 -x264opts:0 subme=0:me_range=16:rc_lookahead=10:me=hex:open_gop=0 \
     -force_key_frames:0 expr:gte(t,n_forced*3) -sc_threshold:v:0 0 \
     -vf setparams=color_primaries=bt709:color_trc=bt709:colorspace=bt709,scale=-2:720,format=yuv420p \
     -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay 5000000 \
     -hls_time 3 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -start_number 0 -hls_segment_filename seg%d.mp4 \
     -hls_playlist_type vod -hls_list_size 0 -hls_segment_options movflags=+frag_discont+skip_sidx -y index.m3u8";

/// Stratos's transcode line (`HlsCommandFactory.Build`, resumed at segment 5, bit rate capped).
const STRATOS: &str = r"ffmpeg -hide_banner -nostdin -v error -y -ss 30 -protocol_whitelist http,tcp -i http://127.0.0.1:8096/media/lease      -map 0:0 -map 0:1 -map_metadata -1 -map_chapters -1 -sn      -vf scale=w=\'min(iw\,1920)\':h=\'min(ih\,1080)\':force_original_aspect_ratio=\'decrease\':force_divisible_by=\'2\',format=pix_fmts=\'yuv420p\'      -c:v libx264 -preset veryfast -profile:v high -force_key_frames expr:gte(t,n_forced*6) -sc_threshold:v 0      -b:v 7616000 -maxrate:v 7616000 -bufsize:v 15232000 -c:a copy -output_ts_offset 30 -max_muxing_queue_size 2048      -f hls -hls_time 6 -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4      -hls_segment_filename file:/work/segment-%d.m4s -start_number 5 file:/work/ffmpeg.m3u8";

fn planned(line: &str) -> Result<sme_cli::remux_mode::RemuxPlan, &'static str> {
    let args: Vec<String> = line.split_whitespace().map(str::to_owned).collect();
    let command = parse_with_program(&args).map_err(|_| "parse")?;
    plan(&command)
}

#[test]
fn plan_libx264_line_reads_the_encoder_options() {
    let result = planned(LINE);
    if !sme_cli::video_encode::LIBX264 {
        assert!(result.is_err(), "the default build has no encoder");
        return;
    }
    let request = result.expect("planned").video_x264.expect("a video transcode");
    assert_eq!(request.preset.as_deref(), Some("veryfast"));
    assert_eq!(request.crf, Some(23.0));
    assert_eq!((request.maxrate, request.bufsize), (Some(2_000_000), Some(4_000_000)));
    assert_eq!(request.profile.as_deref(), Some("high"));
    assert_eq!(request.level.as_deref(), Some("41"));
    assert_eq!(request.sc_threshold, Some(0));
    assert_eq!(request.force_key_frames, Some(3.0));
    assert_eq!(request.threads, 0);
    assert!(request.filters.scale.is_some() && request.filters.setparams.is_some());
}

#[test]
fn plan_libx264_line_leaves_unproven_shapes_to_the_fallback() {
    for (from, to) in [
        ("-codec:v:0 libx264", "-codec:v:0 libx264 -codec:v:0 copy"),
        (" -avoid_negative_ts disabled", ""),
        // Jellyfin's settings without -copyts, and -output_ts_offset with them.
        (" -copyts", ""),
        ("-copyts", "-copyts -output_ts_offset 5"),
    ] {
        assert!(planned(&LINE.replace(from, to)).is_err(), "{to}");
    }
    // The encoder's options without the encoder.
    assert!(planned(&LINE.replace("-codec:v:0 libx264", "-codec:v:0 copy")).is_err());
}

#[test]
fn plan_libx264_line_takes_an_input_seek() {
    let result = planned(&LINE.replace("-i in.mp4", "-ss 10.5 -i in.mp4"));
    if !sme_cli::video_encode::LIBX264 {
        assert!(result.is_err());
        return;
    }
    let plan = result.expect("planned");
    assert_eq!(plan.start_us, Some(10_500_000));
    assert!(plan.copyts);
}

#[test]
fn plan_stratos_libx264_line_reads_its_options_and_settings() {
    let result = planned(STRATOS);
    if !sme_cli::video_encode::LIBX264 {
        assert!(result.is_err(), "the default build has no encoder");
        return;
    }
    let plan = result.expect("planned");
    assert!(!plan.copyts);
    assert_eq!(plan.start_us, Some(30_000_000));
    assert_eq!(plan.config.output_ts_offset_us, 30_000_000);
    let request = plan.video_x264.expect("a video transcode");
    assert_eq!(request.bit_rate, Some(7_616_000));
    assert_eq!((request.maxrate, request.bufsize), (Some(7_616_000), Some(15_232_000)));
    assert_eq!(request.crf, None);
    assert_eq!(request.profile.as_deref(), Some("high"));
    assert_eq!(request.force_key_frames, Some(6.0));
    assert!(request.filters.scale.is_some());
    // Stratos's settings with -copyts, or with Jellyfin's segment options, are neither shape.
    assert!(planned(&STRATOS.replace("-output_ts_offset 30", "-copyts -output_ts_offset 30")).is_err());
    assert!(
        planned(&STRATOS.replace(
            "-hls_time 6",
            "-hls_time 6 -hls_segment_options movflags=+frag_discont+skip_sidx"
        ))
        .is_err()
    );
    // The CRF variant.
    // Audio re-encoded next to the video (VID-03): AAC and AC-3, in Stratos's shape as in Jellyfin's.
    for audio in ["-c:a aac -ac 2 -ab 192000", "-c:a ac3 -ac 6 -ab 640000"] {
        let line = STRATOS.replace("-c:a copy", audio);
        assert!(line != STRATOS, "the Stratos line copies its audio");
        assert!(planned(&line).expect("planned").audio_ac3.is_some(), "{audio}");
        assert!(planned(&LINE.replace("-codec:a:0 copy", audio)).is_ok(), "{audio}");
    }
    let crf =
        planned(&STRATOS.replace("-b:v 7616000 -maxrate:v 7616000 -bufsize:v 15232000", "-crf 22")).expect("planned");
    assert_eq!(crf.video_x264.and_then(|r| r.crf), Some(22.0));
}
