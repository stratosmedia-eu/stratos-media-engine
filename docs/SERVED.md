<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# What `sme` serves itself today

Kept by hand with every change that widens or narrows what `sme` answers; the release note includes this file as it
is. Measured with `scripts/ci/compare-sme.sh` against the reference jellyfin-ffmpeg 8.1.3-2 on the tiny fixtures (8.1.3-1 until
2026-11-11; the two give byte-identical output on everything we compare, `tools/reference/README.md`). Entries below that
name 8.1.3-1 were measured with it.

- **Jellyfin probe limits (PROBE-10).** Served probes accept `-analyzeduration 200M -probesize 1G` using decimal
  microseconds and packet bytes. MP4 and Matroska check those limits for fields dependent on packet analysis.
  MPEG-TS uses them in the analysis loop, including the bounded streaming path below. MPEG-PS with custom limits uses
  JSON when packet analysis can reach EOF within its 8 MiB head read cap. Values outside the native analysis model
  use the configured ffprobe with a reason naming the relevant option. DVD navigation and raw AAC, AC-3,
  E-AC-3 and DTS use ffprobe at warning verbosity or higher to preserve its diagnostics. The pinned comparison
  across 21 generated inputs and 72 commands gave 47 native matches, 25 matching fallbacks, and zero differences.
- **MPEG-TS probe (TS-03).** JSON, default text sections and quiet no-section probes for stable single-program
  `.ts` and `.m2ts` with supported progressive H.264, HEVC or MPEG-2 video and AC-3, E-AC-3, MP2 or AAC-LC audio.
  The bounded head and PTS end scan also serve DVB subtitle listings and PMT-only teletext listings at error verbosity
  or lower, plus PGS on supported Blu-ray `.m2ts` streams (SUB-04). Jellyfin-ffmpeg 8.1.3-2 comparison gave 141 native byte-identical
  answers, 31 fallbacks and zero differences. The TS-03a long-variant comparison served a 251 MB AC-3 recording.
  Changes to program tables, unsupported frame or stream shapes, teletext page payloads and extra ffprobe modes use
  the configured ffprobe.
- **Long MPEG-TS recordings (TS-03c).** The probe separates parsed packet bytes from the transport framing and
  recognizes regular DTS at fractional frame rates. H.264 and HEVC packet analysis accounts for access-unit
  lookahead before applying the AAC bitrate cutoff. Private audio in a stable HDMV program serves when it probes
  as AAC-LC. The default analysis can read up to 8 MiB of the file to reach its 5,000,000-byte payload limit.
  Larger budgets can stream up to 256 MiB of aligned TS or M2TS with bounded buffering. Unknown frame timing,
  incomplete analysis, and cutoff-sensitive AAC following 44.1 kHz AC-3 or E-AC-3 use the configured ffprobe.
  Across 16 generated TS and M2TS inputs over 32 seconds in two probe and two HLS forms, the pinned comparison
  gave 57 native matches, seven matching fallbacks, and zero differences.
- **MPEG-PS probe (TS-06).** `.mpg`, `.mpeg`, `.vob`, and `.ps` program streams with supported progressive MPEG-1 or
  MPEG-2 I/P pictures, MP2, AC-3, mono/stereo DVD LPCM, complete DVD subtitle packets, and recognized DVD navigation
  use JSON. The probe splits elementary packets for the shared analysis loop, then
  estimates duration from a bounded PES timestamp scan near the end. Unsupported system or private headers, program
  stream maps, reordered or interlaced video, and malformed streams fall back. The pinned
  jellyfin-ffmpeg 8.1.3-2 matrix gave 14 native byte-identical probes and 24 matching
  fallbacks across 19 inputs and two command forms, with zero differences and long inputs above 32 and 35 seconds.
- **MPEG-TS as a remux input (TS-04).** Stable, aligned single-program `.ts` and `.m2ts` with supported H.264 or HEVC
  and 44.1 or 48 kHz AAC-LC or AC-3, or 48 kHz E-AC-3, can feed Jellyfin and Stratos fMP4 HLS and Jellyfin TS HLS.
  Stable streams also feed progressive MP4. The source checks program tables and timestamp continuity before output
  and reassembles PES with bounded buffering. For MP4 output, AAC requires `-bsf:a aac_adtstoasc` and uses the input
  analysis budget for the sample-entry bitrate. AAC input seeks use the configured FFmpeg. Timestamp wraps and discontinuities use the
  configured FFmpeg. The existing AC-3 and GPL libx264 transcode lines can read these TS packets, and the HLS
  handover restarts relative to the TS input timeline. Reference comparisons gave 30 native MP4-output matches
  and 22 native TS-output matches, with 15 fallbacks and zero differences across those two suites.
- **Jellyfin's keyframe probe (V13, CLI-07) — served from the packet index.** `ffprobe -fflags +genpts -v error -skip_frame nokey
  -show_entries format=duration -show_entries stream=duration -show_entries packet=pts_time,flags -select_streams v -of csv
  <file>` (exactly these options, once each, `-v` optional) on one local MP4/MOV or Matroska/WebM file: `packet,<pts_time>,K__|___`
  per video packet in the demuxer's order, then `stream,<duration>` and `format,<duration>`, as ffprobe's CSV writer prints
  them. **Measured** (reference jellyfin-ffmpeg 8.1.3-2, 1,024 files of the fixtures and the
  corpus): 117 answered byte-identical, 907 fall back, 0 differences. Falls back for: more or fewer than one video stream, a
  cover picture, any stream that is not video or audio (a longer subtitle track makes the probe's format duration differ,
  `mov_many`), a codec other than H.264, HEVC, AV1 or VP9 (MPEG-2 prints CPB side data), stream side data, a fragmented MP4 (a
  packet can carry the discard flag), an MP4 without exactly one `moov`, a Matroska file that ends before its segment, a
  packet without a time or before zero, an unknown stream duration (ffprobe finds one for some Matroska files the probe has
  none for, and prints `N/A` for others), and any other option.
- **HLS with MPEG-TS segments (TS-05) — served for MP4, MOV and Matroska/WebM input** when the command is Jellyfin's TS
  copy line (`DynamicHlsController`) exactly: `[-ss <t>] -i <file> -map_metadata -1 -map_chapters -1 -threads <n> -map 0:v:0
  -map 0:a:<n> [-map -0:s] -codec:v:0 copy [-tag:v:0 hvc1] [-bsf:v h264_mp4toannexb|hevc_mp4toannexb] [-start_at_zero]
  -codec:a:0 copy -copyts -avoid_negative_ts disabled -max_muxing_queue_size 2048 -f hls -max_delay <us> -hls_time <s>
  -hls_segment_type mpegts -start_number <n> [-hls_base_url <url>] -hls_segment_filename <name%d.ts> -hls_playlist_type
  vod|event -hls_list_size 0 [-flags -global_header] -y <playlist>`, with H.264 or HEVC video and AAC-LC, AC-3 or E-AC-3
  audio. The MPEG-TS muxer is a port of `mpegtsenc.c` (PAT/PMT/SDT, PCR, PES packing, the resend at every segment start,
  the HLS child's PSI periods and PCR period), the bitstream filters of `h264_mp4toannexb.c`/`hevc_mp4toannexb.c` (also
  the automatic one the muxer inserts without `-bsf:v`), ADTS headers for AAC, and the child muxer's own
  `avoid_negative_ts`. **Measured** (reference jellyfin-ffmpeg 8.1.3-2):
  segments and playlist byte-identical on 29 of 30 variants (MP4, MOV, Matroska; H.264, HEVC `hvc1`/`hev1`; AAC stereo
  and 5.1, AC-3, E-AC-3; 23.976 fps with 44.1 kHz audio; B-frames; `-ss`; vod and event; with and without `-bsf:v`); the
  30th (an `-ss` onto an open-GOP HEVC key frame in Matroska) falls back, as the existing source gate decides. TS-input parity is reported in TS-04. Falls back
  for: Matroska audio at
  a rate that is not a whole number of kHz and MP4 audio whose timescale is not its sample rate (the reference's
  `av_rescale_delta` rounding is not ported for those), AAC with a PCE, explicit SBR or other unusual
  AudioSpecificConfig, audio-only or transcoded lines, `-hls_fmp4_init_filename` or `-hls_segment_options` with
  `mpegts`, a missing `-map_metadata -1` or `-avoid_negative_ts disabled`, `-output_ts_offset`, a `-bsf:v` that does not
  match the codec, other codecs and every other option.
- **Direct-stream HLS (R1.3 §6) — served for MP4 and MOV input** when the command is Jellyfin's exactly: one input,
  `-map 0:v:0 -map 0:a:<n>` (any audio index) or absolute maps (`-map 0:0 -map 0:<j>`), both copied,
  `-copyts -avoid_negative_ts disabled`, `-f hls -hls_segment_type fmp4`,
  `-hls_playlist_type vod|event`, `-hls_list_size 0`, an `-hls_segment_filename` with `%d`, an init name without a
  folder, `-hls_segment_options movflags=+frag_discont+skip_sidx`, `-y`. Playlist and segments equal the reference's
  (packets; `seg0.mp4` byte-identical); `init.mp4` differs only in the encoder tag, which `sme` does not write
  (T29). Goldens `jellyfin-two_audio_mp4_a1` and `jellyfin-mkv_multi_mkv_a1` (index 1). Also served with the global options Jellyfin and Stratos add that change neither the files nor the
  exit code (T30): `-hide_banner`, `-nostats`, `-v`/`-loglevel` quiet…info, `-analyzeduration`/`-probesize` sizes,
  `-fflags +genpts`. MPEG-TS input, `-stats`, other `-fflags`, and every other
  option or value go to the fallback.
- **Audio re-encoded to AC-3 on the direct-stream HLS command — the first transcode `sme` serves.** Jellyfin's line
  with `-codec:a:0 ac3 -ac <n> -ab <b>` (`DynamicHlsController.GetAudioArguments`) in place of `-codec:a:0 copy`: video
  copied as before, audio decoded (float AC-3/E-AC-3 decoder) and encoded by the float AC-3 encoder, which is the pair
  FFmpeg picks for `ac3` (`ac3 (native) -> ac3 (native)`). **Served when** the input is MP4/MOV with AC-3 or E-AC-3 audio
  (up to 5.1) whose layout is the default one of `n` channels (`-ac 1`, `2` or `6`: mono, stereo, 5.1(side)), the sample
  rate is 48, 44.1 or 32 kHz, `-ab` is 32000 to 640000, with or without an input `-ss`. The encoder's rules reproduced:
  the first packet's skipped samples (the edit list that starts inside the first AC-3 frame) are dropped and move the
  first time forward, the encoder's 256-sample delay moves every audio time back, frames of 1536 samples whatever the
  source's frame size (the last one short), the audio is cut at the sample at `-ss` (the decoded frames before it are
  dropped, `atrim`), and the two streams are interleaved by decode time. **Measured against the reference**
  (9 generated variants: AC-3 2.0 and 5.1, E-AC-3 5.1, mono, 44.1 kHz, `-ac` 1/2/6, `-ab` 64000 to
  640000, `-ss`): playlist, `init.mp4` (except `udta`) and the packet structure of every segment (times, sizes, flags)
  are identical in every variant; against the reference **built without SIMD** (`-cpuflags 0`) every segment is byte for
  byte identical (the Rust decoder and encoder follow the scalar C float code exactly); against the reference's own SIMD
  code (what Jellyfin runs) most audio frames are identical (mono all; 5.1 at 448 kb/s 436 of 438) and a few differ because
  FFmpeg's SIMD rounds the float decoder and transform differently by an ulp, which can move an encoder decision: decoded
  SNR 74 dB or more (112 to 150 dB on the full-length variants), never audible. **Falls back:** any other source codec,
  a channel count other than the source's (downmix, which Jellyfin sends for 5.1 to stereo as `-ac 2`, and upmix),
  `-af` other than `volume=<n>`, `-ac` 3, 4, 5, 7 or 8, no `-ac` or no `-ab`,
  the progressive MP4 and
  audio-only inputs outside the FLAC case below, a stream whose frames do not follow each other, and an encoder that refuses the stream. The
  decision is made when the input is opened, before a file is written. Speed (release build, 5 minutes of 5.1 at 640 kb/s,
  50 segments): the reference 1.7 s, `sme` 4.7 s (94 ms a segment, 64 times real time), 30 MB of memory for both.
  On the video-copy fMP4 line with input `-ss`, the first fragment needs an encoded audio packet before its first cut.
  A seek can leave only video in that fragment, including when a keyframe arrives in decode order before the first
  AC-3 packet. Those commands fall back before creating the playlist, segments or progress file (REMUX-03).
- **5.1 mixed down to stereo on that line.** `-codec:a:0 ac3 -ac 2 -ab <b>` from an MP4/MOV AC-3 or E-AC-3 **5.1**
  source (Jellyfin's and Stratos's most common audio shape). FFmpeg does not use the decoder's downmix here: it inserts
  libswresample's rematrix, with the centre and surround levels from the frame's downmix metadata (`cmixlev`/`surmixlev`
  through `AVDownmixInfo`), the LFE at zero and no normalisation (float output); the C kernel is `mix6to2`
  (`t = C*c + LFE*0; L = t + FL*1 + SL*s`), ported from `rematrix_template.c`/`rematrix.c` with the same operation
  order, then the AC-3 encoder at two channels. **Falls back at run time** (before any file is written) for Lt/Rt or
  Pro Logic II preferred mixes (`dmixmod` 1 or 3), an LFE mix level, levels that change mid-stream, and
  `-af` filters outside the supported `volume=` form. **Measured** (6 variants: AC-3 5.1 at 192k and 640k, E-AC-3 5.1,
  `-ss 3.5`, a loud source whose mix passes full scale, other mix levels; `-af volume=2` falls back as intended):
  playlist, `init.mp4` (except `udta`) and packet structure identical; against the reference built without SIMD
  (`-cpuflags 0`) the audio is byte for byte identical in all six; against the reference's SIMD build decoded SNR is
  64.1 to 128.8 dB and equals the reference's own SIMD-versus-scalar gap on the same input in every variant (same
  figure to the digit, since `sme` equals the scalar build). Goldens `corpus/golden/fixtures-hls-ac3enc/down_*`.
- **The AC-3 transcode and the downmix on Matroska input, and Jellyfin's boost `-af volume=<n>`.** The same
  lines from Matroska with AC-3 or E-AC-3 audio, any audio track (`-map 0:a:1`), with an input `-ss`. What
  differs from MP4 is how the times reach the decoder, reproduced from the reference: `matroskadec.c` gives the track's
  `CodecDelay` (256 samples for an AC-3 stream written by FFmpeg) to the first packet as `skip_samples` (also after a
  seek); `decode.c` drops those samples and moves the frame's time by them in **ticks** (1 ms, rounded to nearest); and
  `fftools/ffmpeg_dec.c` converts the tick time to samples with `av_rescale_delta` over the decoded frame (1280 samples
  for the first), so at 44.1 kHz, where a frame is not a whole number of milliseconds, the times jump by a few samples
  between decoded frames. The encoder's frames take the time of the decoded frame that holds their first sample
  (`take_samples`), less its 256-sample delay (measured with `-debug_ts`: `encoder <- frame_pts:N`, `encoder -> pkt_pts:N-256`).
  The packets carry sample counts already rescaled for the muxer, which cannot be taken back to ticks (the rounding
  interval of one tick holds several sample counts), so a second reader gives the blocks' own ticks. **`-af volume=<n>`**
  (`n` a plain decimal above 0 up to 100, once): `af_volume.c` at its default `precision=float` multiplies each float sample
  by `(float)n` (`vector_fmul_scalar_c`, `dst = src * mul`) before the rematrix and the encoder; `n` = 1 passes the frame
  through. Powers of two are exact (measured); other gains are one f32 rounding per sample, in the same order.
  **Falls back:** `volume` with a unit (`2dB`), an expression, an option (`precision=`, `eval=`), another filter, a second
  `-af`; a first decoded frame skipped whole; a jump of 768 samples or more between decoded frames; times the engine cannot
  take back to ticks. **Measured** (23 generated or existing variants on Matroska: AC-3 5.1 at `-ac` 6 and 2,
  E-AC-3 5.1, 44.1 kHz at `-ac` 6 and 2 (with tick jumps), mono, stereo, `-ss` 0, 3.5, 7.2 (44.1 kHz) and 11, an audio start
  at 0.5 s, a shortened file, the first and the second audio track, `volume=2` on a normal, a loud and a mix-level source,
  `volume=1.5` and `volume=0.7`, two fixtures of the test suite and two older spike files): playlist, `init.mp4` (except `udta`) and the packet structure of every segment identical in every
  variant, and **every segment byte for byte identical** to the reference built without SIMD (`-cpuflags 0`). Goldens
  `corpus/golden/fixtures-hls-ac3enc/mkv_*`, tests in `crates/sme-cli/tests/ac3_transcode.rs`. Against the reference's SIMD
  build the decoded SNR is 70.1 to 140.8 dB (three variants are identical), and in all 23 equal to the reference's own
  SIMD-versus-scalar gap on the same input, to the digit (`sme` equals the scalar build).
- **AAC-LC PCM decoder (AUD-02a).** The scalar audio library decodes bounded AAC-LC raw blocks with 1024-sample long
  and 128-sample short transforms, SCE/CPE/LFE, canonical PCE maps, pulse, TNS, PNS, mid/side, and intensity stereo.
  Against jellyfin-ffmpeg 8.1.3-2 with `-cpuflags 0`, 22 of 25 cases matched PCM bytes, one differed only in two
  signed zeros, and two unsupported layouts were rejected. The maximum measured reference SIMD-to-scalar difference
  was `1.7881393e-7` in PCM amplitude. Cases include mono, stereo and 5.1 at 8 through 96 kHz and two files over
  30 seconds. Non-LC profiles, unsupported PCE layouts, 7.1, coupling and 960-sample blocks use the reference.
- **AAC-LC as an HLS transcode source (AUD-02b).** Jellyfin’s video-copy and GPL libx264 fMP4 HLS lines decode native
  1024-sample AAC-LC blocks from MP4/MOV and Matroska with explicitly disabled SBR and mono, stereo or default 5.1.
  The existing AAC and AC-3 encoders take that PCM, with input `-ss`, `-af volume` and 5.1-to-stereo mixing. Measured
  against pinned scalar FFmpeg on 50 commands, 36 served identically, 14 fallbacks matched and zero differed.
  This covers 11 generated sources, including three over 30 seconds, and HE-AAC and AAC Main controls. HE-AAC,
  AAC Main, unknown SBR signalling, other layouts, 960-sample blocks and unsupported HLS command shapes delegate.
  On 31.42 seconds of 48 kHz 5.1 AAC-LC to 384 kb/s AAC with copied H.264, the release medians over three runs were
  12.731 s wall and 11.433 s CPU for `sme`, and 7.206 s wall and 7.757 s CPU for scalar FFmpeg.
- **TrueHD as a Matroska HLS transcode source (AUD-04b).** Jellyfin's video-copy fMP4 line takes 48 kHz
  stereo and 5.1(side) TrueHD to AC-3, AAC or E-AC-3. It supports the 5.1-to-stereo mix, input `-ss`, `-ar`
  and `-af volume=<n>` on the existing audio transcode line. The selected track is decoded before output creation
  to validate each access unit, its layout and its clock. This includes late packets and frames before the seek.
  Other TrueHD sample rates, layouts, codec delay, discontinuous or unsupported Matroska timestamps, passthrough,
  other containers and HLS modes outside the supported command shape delegate. With pinned jellyfin-ffmpeg
  8.1.3-2 and `-cpuflags 0`, 48 native runs matched all playlist and segment bytes and the init bytes apart from
  the muxer's `udta` writer tag. Fourteen fallback runs matched and created no files with fallback disabled.
  On a 32.5-second 1080p 5.1 source downmixed to stereo, median wall times for AC-3, AAC and E-AC-3 were
  1.911, 3.570 and 1.960 seconds in the release build and 0.589, 1.115 and 3.563 seconds in scalar FFmpeg
  on the development host. The reference's SIMD-versus-scalar decoded PCM SNR was 85.40, 36.46 and 86.99 dB.
- **E-AC-3 as an HLS transcode target (AUD-06).** Jellyfin's copied-video fMP4 line accepts `-codec:a:0 eac3`
  with `-ac 1|2|6` and `-ab` from 32,000 to 640,000. It uses the existing AC-3, E-AC-3, DTS core, AAC-LC and
  FLAC source decoders, with input `-ss`, the 5.1-to-stereo mix, and `-af volume=<n>`. The audio-only FLAC line
  also accepts `-acodec eac3`. The six-block encoder keeps the source sample rate. In the `ec-3` entry, `dec3`
  records the largest packet bitrate seen before the first cut and `btrt` carries the encoder's requested bitrate. The first cut delegates when it has no encoded audio. Resampling, other channel layouts, larger bitrates,
  video encoding and TS segment output delegate. All 101 encoder cases match pinned jellyfin-ffmpeg 8.1.3-2 with
  `-cpuflags 0`. Its default SIMD output matches on 93 cases. The other eight decode to 111.3–139.3 dB SNR against
  the scalar output. On 14 generated inputs, 20 HLS commands matched natively and two matched through fallback.
  Playlists, media segments and init sample entries matched the scalar reference, with zero differences.
- **Audio re-encoded to AAC on that line.** `-codec:a:0 aac -ac 1|2|6 -ab <b>` (32000 to 640000; Jellyfin's
  line for the native `aac` encoder, which it picks when the build has no `libfdk_aac`), optionally with
  `-profile:a aac_low` and Jellyfin's `-af volume=<n>`, from every source the AC-3 transcode serves (AC-3 or E-AC-3 in
  MP4/MOV or Matroska, any audio track, an input `-ss`, the 5.1 to stereo mix). The same decoder, gain and mix
  feed a Rust port of FFmpeg's native AAC-LC encoder (`crates/sme-audio/src/aac_enc/`: the two-loop coder, the 3GPP
  psychoacoustic model, TNS, PNS, intensity and mid/side stereo; C code only), on 1024-sample frames dated as
  `audio_frame_queue.c` dates them (one frame of delay, every packet 1024 samples before its frame). A six-channel request
  is encoded as 5.1 with back channels and channel configuration 6, as the reference does (its format negotiation picks the
  encoder's first six-channel layout; the side channels are taken as they are). The `mp4a` entry carries the encoder's
  AudioSpecificConfig, the `esds` and `btrt` the bit rate. **Falls back:** `-ac` 3, 4, 5, 7 or 8, no `-ac` or no
  `-ab`, `-q:a`, another profile, `-aac_coder` or any other encoder option, `libfdk_aac`, and everything the AC-3
  transcode refuses. **Measured:** the encoder alone on 20 generated variants (mono, stereo,
  5.1 side with PCE and back, 7.1, 24/32/44.1/48 kHz, silence, a partial last frame, clipping input, past frame 257, a rate
  above the encoder's clamp, PNS/IS/MS/TNS/short windows and the rate-control retries) byte for byte equal to the reference
  built without SIMD (`-cpuflags 0`), extradata included; the served line on 14 cases (MP4 and Matroska, 44.1 and 48 kHz,
  mono, stereo, 5.1, the downmix with two sets of mix levels, E-AC-3, `-ss`, `-profile:a aac_low`, `volume=2`, Matroska
  tick jumps, the second audio track) **every segment byte for byte equal** to that build, playlist and `init.mp4` (except
  `udta`) too. Against the reference's SIMD build the decoded SNR is 69.0 dB (stereo) and 48.6 dB (5.1), equal to the
  reference's own SIMD-versus-scalar gap, with playlist, `init.mp4`, the video and every audio packet's time and duration
  identical. Goldens `corpus/golden/fixtures-hls-aacenc/`, tests in `crates/sme-cli/tests/aac_transcode.rs`.
- **Audio sample-rate conversion in fMP4 HLS (AUD-09).** The native AAC, AC-3 and E-AC-3 transcodes accept one
  output `-ar` for the mapped audio stream. AC-3 and E-AC-3 take 32, 44.1 or 48 kHz. AAC accepts its standard rates
  from 7.35 to 96 kHz. Without `-ar`, filter format negotiation chooses the closest encoder rate. The scalar
  libswresample port preserves the Kaiser filter's mirrored boundaries, exact rational phases and delay-adjusted
  timestamps. It accepts rates from 7,350 to 192,000 Hz when the reduced output numerator is at most 1024.
  A rate change is applied after the input seek trim and gain and before 5.1-to-stereo mixing. Audio-only HLS
  from native FLAC and video-copy HLS from Matroska FLAC can downsample 88.2 and 96 kHz input. The existing
  video-copy FLAC-to-AC-3 muxing limit keeps that output at 48 kHz. A copied audio stream, a rate outside the
  supported filter or encoder, and unsupported command shapes fall back.
- **MP3 as a transcode source (AUD-08b).** Video-copy fMP4 HLS accepts mono and stereo MP3 from Matroska or
  MP4 with `-codec:a:0 ac3|aac` and input `-ss`. The scalar Layer III decoder accepts constant and variable bitrates,
  MPEG-1, MPEG-2 and MPEG-2.5. Eight generated sources decoded bit for bit against jellyfin-ffmpeg 8.1.3-2 with
  `-cpuflags 0` across 1,361,088 float samples. HLS comparisons matched playlists and segments byte for byte, and the init matched after removing the reference muxer's writer tag. Unsupported frame tools, changed stream parameters, discontinuous
  audio timestamps and Matroska discard padding delegate before HLS creates any output. Free-format MP3 and
  intensity stereo are outside the scalar decoder subset. MP3 to E-AC-3 delegates with a named reason.
  On a 32.544-second 1080p clip, median SME time was 0.849 seconds for AC-3 (38.33× real time, scalar FFmpeg
  0.482 seconds) and 4.652 seconds for AAC (7.00× real time, scalar FFmpeg 2.638 seconds).
- **Standalone MP3 as a transcode source (AUD-08d).** The fingerprint WAV cut and Jellyfin's audio-only fMP4 HLS
  with `-vn -acodec ac3|aac` accept indexed mono and stereo Layer III, including tagless MP3. The frame reader skips
  supported ID3v2, ID3v1 and trailing text APE tags. The Xing or Info frame supplies LAME delay and end padding, and
  `-ss` seeks backward on the generic frame index before trimming decoded samples. Comparisons against scalar
  FFmpeg check complete WAV files and HLS playlists and segments, with the same HLS init writer-tag normalization
  as the container MP3 line. A 32.5-second stereo MP3 took 0.841 seconds for AC-3 (38.66× real time) and
  3.617 seconds for AAC (8.99× real time) on the development host. VBRI, free-format and unsupported framing,
  metadata or decoder tools delegate before creating media.
- **Audio cuts for fingerprinting (AUD-11).** The loopback HTTP line
  `-nostdin -y -ss <start> -protocol_whitelist http,tcp -i <input> -map 0:a:0 -c:a pcm_s16le -ac 1 -ar 11025 -f wav [-t <duration>] <output>.wav`
  writes mono PCM from 44.1 or 48 kHz AAC-LC, AC-3 or E-AC-3 in MP4/MOV and Matroska, and DTS core in Matroska.
  It accepts stereo and supported 5.1 mixes, and mono or stereo MP3 in Matroska and MP4 (AUD-08b). The input seek
  decodes and discards audio up to the sample boundary. The MP3 cuts matched the complete RIFF/WAV bytes,
  including cuts through the end of the stream.
  With a Matroska video seek anchor, only the mapped audio can end packet skipping. The output follows the reference
  duration limit and RIFF layout, including the encoder tag and recognized INFO metadata. The 64 MiB PCM limit
  allows 50 minutes per cut. Opus, unsupported layouts or metadata, and Matroska without a video
  anchor fall back. MP3 audio tracks with Matroska discard padding also fall back.
  All 40 native cuts matched the scalar reference byte for byte, and both fallback controls matched. In three release
  runs on a 1080p MP4, a 300-second cut took 1.242 seconds median in SME and 0.939 seconds in scalar FFmpeg.
- **DTS in Matroska as a transcode source.** Jellyfin's HLS `-codec:a:0 ac3|aac -ac 1|2|6 -ab <b>` (and `-af volume=<n>`,
  `-ss`, any audio track) is served from DTS core audio in Matroska (`A_DTS`): `crates/sme-audio/src/dca/` is a port of
  FFmpeg's `dca` core decoder (C only, float output, 32-band QMF and LFE interpolation). The 5.1 to stereo mix uses
  libswresample's default levels (FFmpeg's DTS decoder attaches no downmix metadata). **Falls back, before any output
  where the first packet shows it:** DTS-HD (an extension sub-stream after the core, so lossless MA too), core extensions
  (XCH, XXCH, X96, flagged in the header), core rates above 48 kHz, little-endian and 14-bit streams, lossless cores,
  frame sizes that change, MP4 input. **Measured:** the decoder alone is bit for bit equal to the reference
  built without SIMD on 17 streams of its `dca` encoder (mono to 5.1, 16 to 48 kHz, ADPCM) and 26 synthetic core
  streams that use every tool the encoder does not (VQ high frequencies, joint intensity, transients, 128x LFE, sum/
  difference, perfect filter, CRC/DRC/sync words, a cleared predictor history, 8 to 128 blocks, all ten arrangements);
  the served line on 26 Matroska cases (AC-3 and AAC output, six-channel AAC including the short-window TNS case) has an identical playlist, `init.mp4` (except `udta`), packets and segments to that
  build; the decoded SNR against the SIMD build equals the reference's own SIMD-versus-scalar gap. Goldens
  `corpus/golden/fixtures-hls-dtsenc/`, tests `crates/sme-cli/tests/dts_transcode.rs`, `crates/sme-media/tests/dca_decode.rs`.
- **Matroska and WebM input on the direct-stream command** for H.264 + AAC-LC (`mkv`, `webm`; the container is
  read from the bytes). Playlist, segments and `init.mp4` (except `moov/udta`) equal the reference's
  for `h264_aac.mkv`, `mkv_multi.mkv` (first audio track) and five generated 14 s files (25 fps, B-frames, 8/44.1/48 kHz
  audio); CONT-01 rows `h264_aac.mkv`, `mkv_multi.mkv`. The reference's rules reproduced: video track time scale 1 ms
  doubled to at least 10000 (16000); decode times from the SPS' `num_reorder_frames` (Matroska has presentation times
  only); audio times kept sample-accurate (`av_rescale_delta` in `fftools/ffmpeg_mux.c`); each segment starts where the
  track's previous one ended (`movenc.c`). Later cards widened this: AC-3, E-AC-3 and Opus audio, HEVC video, `-ss`, H.264 without a stated reorder depth; see their bullets below. **Falls back:**
  any other codec (…; VP9 and AV1, see the last bullets), an H.264 stream without a stated reorder depth whose guessed depth is not certain, `DisplayWidth`/`DisplayHeight` different from the coded size, SBR/PS AAC, and unsupported content encodings.
  **Frame header stripping (REMUX-01):** fMP4 HLS restores a single frame-scope header strip in H.264, HEVC, AAC-LC,
  AC-3 and DTS core, including the DTS-to-AAC line with H.264 copied. The packet source prepends the stored prefix to
  every frame, including after an input seek. The prefix limit is 4 KiB per track. Zlib, bzlib, LZO, encryption and
  combined encodings fall back before a file is written. An input seek with header stripping on an HEVC remux also
  falls back because the final fragment can differ. The HLS comparison against Jellyfin-ffmpeg 8.1.3-2 served seven
  cases with identical playlists and segments, with two fallbacks and zero differences. The DTS-to-AAC output matched
  with and without an input seek.
  **Video encoder tag (REMUX-02):** when stream metadata is kept, the mapped video track's `ENCODER` tag supplies
  the fMP4 sample entry's compressor name. The field stores at most 31 bytes with a length byte and zero padding.
  `-map_metadata -1` leaves the field empty. Incomplete video metadata and metadata-retained HEVC seeks past
  the known input duration use the configured FFmpeg. Compared with the pinned reference on 11 generated H.264
  and HEVC files over 35 seconds, with 44 native matches, one matching fallback and zero differences.
  **Start time:** without `-ss`, with a reorder depth the stream states and with audio other than MP3, the
  clusters are read while the run writes, so the first segment no longer waits for a scan of the whole file (3.7 GB,
  cold cache over loopback HTTP: 28.7 s → 0.15 s; a 262 MB, 19-minute episode: 2.6 s → 46 ms; the output is the same
  byte for byte). **Now** a guessed reorder depth and MP3 audio stream too: their
  answer depends only on what the reference's stream analysis reads from the start of the file (the depth on the first
  64 pictures, the MP3 bit rate on the frames before the probe size), so `sme` reads that prefix and starts (670 MB
  10-minute files, warm cache: guessed depth 141 → 24 ms, MP3 182 → 29 ms). One
  difference: a broken cluster further into such a file used to send the command to the fallback before anything was
  written; now the run stops there after the segments before it and FFmpeg takes over from the failing segment inside the
  same run (exit status the fallback's; without a fallback, exit 1).
  **Stratos's command and the hybrid** are served on the same Matroska/WebM input (loopback HTTP included):
  continuous fragments with `sidx`, `-output_ts_offset`, event playlists, `.m4s` names, any audio index (`mkv_multi.mkv`
  with `-map 0:a:1`). Playlist, every segment and `init.mp4` (except the encoder tag) are byte-identical to the reference
  (goldens `corpus/golden/fixtures-hls/stratos-*_mkv*`, `hybrid-*_mkv*`; CONT-01 rows `stratos …`/`hybrid …` on the three
  Matroska fixtures; generated 14 s files by hand). Known difference: for runs under a second (the two tiny Matroska
  fixtures) the reference prints `out_time*`/`speed` as `N/A` in the `-progress` block and `sme` prints `0`.
- **Progressive fragmented MP4, video and audio copied** — Jellyfin's progressive direct play
  (`GetProgressiveVideoFullCommandLine`): one input as for the direct-stream HLS remux (MP4/MOV/M4V or Matroska/WebM;
  H.264 or HEVC with AAC, AC-3, E-AC-3 or Opus; an input `-ss`), `-map 0:<v> -map 0:<a>` (the first video stream and an
  audio stream) or `-map 0:v:0 -map 0:a:<n>`, an optional `-map -0:s`, `-codec:v:0 copy -codec:a:0 copy`,
  `-map_metadata -1`, `-map_chapters -1`, `-threads`, timestamps as they come (no `-copyts`) or
  `-copyts -avoid_negative_ts disabled -start_at_zero`, `-f mp4 -movflags frag_keyframe+empty_moov+delay_moov`, `-y`, a local
  `.mp4` output (`SME_REPORT` family `progressive-mp4`). The file is byte-identical to the reference's once the reference's
  `udta` (its encoder name, which `sme` does not write) is taken out and the absolute offsets after it are moved back
  (`tfhd` base data offsets, `tfra`): 17 goldens `corpus/golden/fixtures-progressive/` and 53 generated variants (H.264 and
  HEVC, MP4 and Matroska, AAC 44.1/48 kHz mono and stereo, AC-3 and E-AC-3 2.0/5.1, Opus, irregular GOPs, `-ss` in both
  timestamp shapes, typed and absolute maps). The reference's rules reproduced: one fragment per
  video key frame, each fragment's last sample lasting until its track's next packet (the muxer's interleaving queue),
  `tfhd` with the `moof`'s file position, `ftyp` `isom` with `iso6 [dby1] iso2 [avc1] mp41`, the edit lists of the first
  fragment, an `mfra` trailer; without `-copyts` the input's start and `-ss` are subtracted (in Matroska ticks before the
  rescale, `ts_fixup`). The output file is created only once the first fragment is complete. **Falls back:** every other
  option or value (other `-movflags`, `-f mov`, a transcode, `-progress`, metadata kept, `-copyts` alone), no explicit maps
  (R13), the codecs and seeks the HLS remux does not serve (VP9, AV1, MP3, FLAC, HEVC Matroska seeks to an open-GOP key
  frame), a mapped track without a packet in the first fragment, an MP4 audio track whose time scale the muxer would change (not
  at its sample rate) when a shift is needed, and Matroska output (R14). Video below 10000 ticks is rescaled since VID-04
  (its entry below).
- **MP4 seek of the audio (also the direct-stream HLS remux).** After an input `-ss` on MP4/MOV input, the audio
  starts where `mov_seek_stream` puts it: at its last frame not after the video key frame's decode time less the audio
  track's own `min_corrected_pts`. For AC-3, E-AC-3 and Opus, whose edit list starts inside the first frame, that is one
  frame earlier than before (0.1.28 and older wrote one audio frame fewer than the reference after such a seek); AAC's
  frame-aligned edit is unchanged. Golden `corpus/golden/fixtures-hls/h264_ac3_seek_mp4_ss2.5`.
- **Stratos's running line: absolute stream maps and `-sn`/`-dn`.** `-map 0:<i> -map 0:<j>` is served in every
  shape when stream `i` is the file's first video stream and stream `j` an audio stream (so `-map 0:0 -map 0:1`, or `-map 0:0
  -map 0:2` for a second audio track); audio first, a second video, a subtitle, three maps, a mix with `0:v:0`/`0:a:n`
  or an index the file does not have go to the fallback (decided when the input is opened, before anything is written).
  `-sn` and `-dn` are no-ops once the maps are explicit. The exact line (no `-progress`, `segment-%d.m4s`, an `ffmpeg.m3u8`
  playlist, `-output_ts_offset` after a seek) equals the reference on MP4, MOV and Matroska input (goldens
  `corpus/golden/fixtures-hls/live-*`, CONT-01 rows `live …`). **The direct-stream remux is served for H.264 and HEVC video
  only** (all containers; HEVC from MP4/MOV): `mjpeg_aac.mov` and every other video codec go to the fallback
  until their sample entries are rewritten as the reference does.
- **Audio copy, MP4/MOV input:** AAC (an `mp4a` entry whose object type is AAC), **AC-3, E-AC-3 and Opus**
  are served; every other audio codec (DTS, …) goes to the fallback (MP3 and FLAC: see the bullet at the end). As the reference
  writes them (measured on `h264_ac3.mp4`, `h264_eac3.mp4`, `h264_opus.mp4` with Jellyfin's, Stratos's, the hybrid and the
  live command, `init.mp4` byte for byte except `udta`): every AC-3/E-AC-3 packet has the length of its sync frame (the
  demuxer's parser, not the `stts` delta: it matters for the last sample, and for the `trun` durations the reference then
  omits); `ftyp` gets the `dby1` brand before `mp41`; `btrt` carries the bit rate of the `dac3`/`dec3` box. Before this
  card AC-3 and E-AC-3 from MP4 were served with a different last-sample duration, `ftyp` and `btrt` (a defect found by
  comparing). **Matroska input with AC-3, E-AC-3 or Opus:** the reference builds `dac3`/`dec3` from the first
  sync headers and `dOps` from the `OpusHead`, so SME does too (`remux/mkv_audio.rs`; every shape, `-ss` included; measured
  on generated 14 s files at 44.1/48 kHz, stereo and 5.1, `init.mp4` byte for byte except `udta`). The audio times follow
  `ffmpeg_mux.c`: sample-accurate for AC-3 (frame length 1536), each packet on its own for E-AC-3 and Opus (the
  reference knows no frame length for them; at 44.1 kHz E-AC-3 durations alternate between 1544 and 1543). E-AC-3 gets a
  `btrt` with the decoder's bit rate from the frame size, not the `dec3` data rate. **Still falls back:** E-AC-3 with
  dependent substreams or other than six-block frames (Atmos 7.1), AC-3 with a `bsid` above 8, Opus in WebM
  (VP9 video: served). **Opus packets without `BlockDuration`:** the reference writes 960 samples for each (measured
  on `h264_opus_nobd.mkv`, Jellyfin's and Stratos's commands, `corpus/golden/fixtures-hls/README-opus-nobd.md`); SME
  reads each packet's table-of-contents byte and serves only packets of exactly 20 ms, so the 960 is no longer a default
  for any length; a packet of another length without a `BlockDuration` falls back.
- **HEVC in MP4/MOV on the direct-stream commands:** `hvc1` and `hev1` entries, all shapes (Jellyfin's,
  Stratos's, the hybrid, the live line), with and without `-tag:v hvc1`. As `movenc.c` writes the entry (measured; `init.mp4`
  byte for byte except `udta`): the `hvcC` is copied, with the parameter-set array completeness bit set for `hvc1` and
  cleared for `hev1`; `-tag:v hvc1` renames an `hev1` entry; the video entry carries `fiel` (not for H.264) and `colr`
  (`nclx`) from the stream's own parameters when primaries, transfer and matrix are all specified, replacing the source's
  boxes (also for H.264). Goldens `corpus/golden/fixtures-hls/hevc-*`, CONT-01 rows `hevc_*`. `-tag:v hvc1` on any other
  codec or HEVC in TS go to the fallback. **`-tag:v:0 hvc1` (Jellyfin's form for Apple clients) is run as `-tag:v hvc1`** (R06),
  also on Matroska input: 88 runs (11 generated x265 files: 8 and 10 bit, MKV and MP4, `hev1` and `hvc1` sources, AAC/AC-3/Opus;
  both tag forms, Jellyfin's and Stratos's lines, `-ss 0` and `-ss 1`) equal jellyfin-ffmpeg 8.1.3 byte for byte (`init.mp4` except
  `udta`, segments, playlists). `dvh1` and any other tag fall back.
- **HEVC in Matroska/WebM on the direct-stream commands:** `V_MPEGH/ISO/HEVC`, the `CodecPrivate` (`hvcC`) copied into an
  `hev1` entry (`-tag:v hvc1` renames it, array completeness and `fiel`/`colr` as for MP4); the decode times use the
  SPS' `sps_max_num_reorder_pics` (the decoder's `has_b_frames`) where H.264 uses the VUI's. Jellyfin's and Stratos's
  commands, with and without the tag, equal the reference's (goldens `hevc_aac_mkv_*`, `*-hevc10_aac_mkv`,
  `*-hevc_aac_2997_mkv`; CONT-01 rows `hevc_aac.mkv`, `hevc10_aac.mkv`, `hevc_aac_2997.mkv`). An HEVC track without one
  readable SPS in its `hvcC` goes to the fallback. The probe of HEVC in Matroska is served (next bullet).
- **Input `-ss` on MP4/MOV: the reference's key frame search (D17 S27), and negative composition offsets without
  an edit list (VID-06).** `mov_seek_stream` moves the target onto the decode timeline by `min_corrected_pts + dts_shift`
  (the smallest presentation time the edit list shows minus the decode time of the first shown sample; `dts_shift`
  without an edit list) and searches the decode times. `sme` did a binary search over presentation times in decode order,
  which is not sorted with B-frames: right for the fixture and closed GOPs with an edit list, wrong for open GOPs whose
  key frames have different composition offsets and for files without an edit list. Measured on four generated files
  (open and closed GOP, with and without an edit list)'s fixture, 61 `-ss` values each (0 to 3 s in 0.05 s steps):
  byte-identical; the old search differed on 20 of them. **Without an edit list, negative composition offsets (`ctts`
  version 1, as `-use_editlist 0 -movflags +negative_cts_offsets` writes) are served (VID-06):** `mov_read_ctts`
  (`libavformat/mov.c:3718-3796`) sets `dts_shift` to minus the most negative composition offset of the `ctts` entries
  with `count > 0` and `i + 2 < entries`; `mov_build_index` (`mov.c:4790-4793`) subtracts `dts_shift` from every sample's
  decode time (`dts = stts_dts − dts_shift`), `mov_finalize_packet` (`mov.c:11382-11384`) keeps `pts = dts + dts_shift +
  composition_offset`, and `mov_seek_stream` (`mov.c:11685`) subtracts `dts_shift` from the seek target. Measured on
  one generated MP4 and six generated variants (23.976/25/29.97 fps, H.264 and HEVC
  `hvc1`, B-frames 1–3, AAC 44.1/48 kHz, AC-3, E-AC-3, Opus, QuickTime MOV at timescale 600; Jellyfin's and Stratos's HLS
  copy lines without `-ss` and with `-ss` 0.5, 3.3, 4 and 7.1 s, plus progressive fMP4 copy): 70 HLS runs and 42
  progressive runs byte-identical, 0 different; unit and integration tests in `crates/sme-media/src/remux/mp4_source.rs`
  and `crates/sme-media/tests/remux_mp4_source.rs` (`negative_ctts_without_edit_list_shifts_dts_and_seek`). **Falls back:**
  negative composition offsets combined with an edit list, a negative composition offset in the last two `ctts` entries
  that exceeds `dts_shift` (e.g. a 3-frame file), or a fragment `trun` with negative composition offsets. **Matroska:**
  the key frame choice already matched; a seek that lands on an open-GOP key frame followed by leading pictures (decoded
  after it, shown before it) now falls back, because the reference rewrites those pictures' times (17 and 14 of 61 values
  on two open-GOP files were served wrong before).
- **Input `-ss` on Matroska/WebM input**, in Jellyfin's, Stratos's, the hybrid and the live shape. As FFmpeg
  does (`matroska_read_seek`, `ffmpeg_demux.c`; measured with and without `Cues` — the reference finds the same key frames
  by reading ahead when there is no index): the target is `-ss` plus the file's start time, minus 3/23 s when the video
  reorders; the seek lands on the last video key frame at or before it (the first when none), restarts at that frame's
  cluster, drops blocks of all tracks (codec delay already off) until the first key block at or after the key frame's
  time, then the video until its key frame. Playlist, segments and `init.mp4` equal the reference's on 108 combinations
  (`-ss` 0 to 100 s on `h264_aac_gop.mkv`, `h264_aac_gop_nocues.mkv`, three families) and 88 more on four generated files
  (25 fps, 44.1/48 kHz, B-frames 0 to 3, a start time of −23 ms); goldens `corpus/golden/fixtures-hls/*-h264_aac_gop_mkv*`,
  CONT-01 rows. A file without any video key frame falls back.
  **Now** the run streams from the seek point when the file has `Cues` (before the first cluster or named by a
  `SeekHead`), the video's reorder depth is stated and the audio is not MP3: it reads the Cues as the reference does
  (`matroska_add_index_entries`, `matroska_read_seek`), starts at the chosen cue's cluster and reads ahead to the first
  video key frame after the target; it serves from there only when what it read shows the whole-file answer (the cue's
  own key frame and cluster, the next cue's key frame next, key frame times rising), else it reads the whole file as
  before. Output unchanged (104 runs before/after on 13 generated files); on a 1-hour file
  the first segment comes after 9–11 ms instead of 0.6–2 s (warm cache). **Now** also with a guessed depth or
  MP3 audio, and **without Cues** (or with Cues that give the video no entry): the reference's index then holds only the
  key blocks it has parsed and its seek parses clusters on from the start until a key frame after the target, so `sme`
  reads from the first cluster up to that key frame instead of the whole file (a seek to the middle of a 670 MB file:
  385 → 174 ms; the read up to the target stays, as in the reference).
- **Matroska frame periods that are not whole milliseconds:** 23.976, 24, 29.97, 30, 48, 60 fps and the like are
  served (they fell back before). Two rules found in the reference and reproduced: (1) the demuxer states no decode time
  for the first `delay` pictures and `ffmpeg_demux.c` estimates them — the first at `−delay / avg_frame_rate` µs plus the
  first picture's time, then one packet duration (µs) per picture, each rounded to the millisecond tick — so a 23.976 fps
  stream with reorder depth 2 starts at −83 and −42 ms, not at multiples of the period; (2) a segment's `#EXTINF` (all but
  the last) is the distance between the presentation times of the segment starts, and the `sidx` duration adds the
  packet's own duration (both were sums of sample durations, equal only for whole-tick periods). Measured on 58 generated
  files (23.976/24/29.97/30/48/50/60 fps, reorder depth 0 to 2, 8 s), a 4-minute 23.976 fps file, and 126 `-ss` runs; all
  identical. Goldens `corpus/golden/fixtures-hls/frac-*`, CONT-01 rows. Reorder depth 3 and more is not measured.
- **H.264 in Matroska/WebM without a stated reorder depth**, on every direct-stream shape (Jellyfin's,
  Stratos's, the hybrid, the live line, relative `file:` names, `-ss`): real encodes often have no `bitstream_restriction`
  in the SPS (Stratos's "Alien Covenant", H.264 + AC-3), which fell back before. FFmpeg's decoder then guesses the depth
  while the stream analysis decodes the first pictures (`h264_select_output_frame`: the number of earlier pictures with
  a later picture order count, kept for the 16 largest), and the demuxer's decode times use the value it has when the
  analysis stops (`has_decode_delay_been_guessed`: 7 pictures, or the depth `h264_ps.c` derives from the level). `sme`
  counts the same from the presentation times and serves the stream when that answer is certain: the deepest
  reordering of the whole stream already shows in the first 7 pictures, it is at least 1, and it is not above the
  level's depth. Otherwise it falls back: no reordering (the decoder may still choose 1 for a B slice or a gap in the
  picture order counts), deeper reordering later in the stream (x264's adaptive B-frames with a pyramid), or 16 and
  more. Measured byte-identical (playlist and segments) on 50 generated x264 files (320×180 and 1280×720, `-bf` 0–3,
  pyramid none/normal, `b-adapt` 0/2, open GOP on and off; 44 served, 6 fall back), 8 files at 23.976/25/29.97/60 fps
  in Stratos's hybrid line with relative names, with `-ss 1.5` and in Jellyfin's line with and without `-ss 2`, and two
  with 5.1 AC-3 audio; the reference's guess differs from the SPS' own restriction (x264 `-bf 2` states 2, the guess is
  1). Fixtures `h264_norestr_{d1,d2,late}.mkv` (`scripts/corpus/make_no_restriction_fixtures.py`), goldens
  `corpus/golden/fixtures-hls/norestr-*`, CONT-01 rows. The probe of such a stream still goes to ffprobe.
- **Audio-only HLS copy (Jellyfin's `DynamicHlsController` for an audio request):** `-vn -acodec copy` without
  `-map` (`-strict -2` for Opus), `-copyts -avoid_negative_ts disabled`, no `-hls_segment_options`, fMP4 segments, in both
  of Jellyfin's lines: the main playlist (`event`, `-start_number 0`, `-hls_base_url hls/<name>/`) and a segment request
  (`vod`, an input `-ss`, a later `-start_number`). Served for MP4/M4A input with AAC, AC-3, E-AC-3 or Opus when the file
  has exactly one audio stream and no subtitle stream (FFmpeg's own stream selection then picks it), and with an `-ss` no
  video stream other than cover art (FFmpeg seeks its default stream: a video unless it is an attached picture, then the
  audio). Measured byte-identical (playlist and segments; `init` except FFmpeg's encoder tag) on 69 of 96 generated
  variants (16 inputs × event, vod, vod with `-hls_time 3` and three seeks: AAC 44.1/48 kHz mono to 5.1, 44.1 kHz stereo
  192k 30 s with and without cover art, AC-3 and E-AC-3 stereo and 5.1, Opus, AAC next to H.264, a file shorter than one
  segment) and 18 further review variants; goldens `corpus/golden/fixtures-hls-audio/` (13). The last segment's
  `#EXTINF` follows `hlsenc.c`: the run's first packet's duration (`dpp`) plus the others of that segment, so a last
  segment of one short 44.1 kHz frame is listed as 1024 samples; an MP4 sample that crosses the edit list's end keeps its
  `stts` duration, as FFmpeg's demuxer gives it (both also in the video lines; there the reference stream is the video and
  16 generated 44.1 kHz AAC variants of the HLS and progressive lines were equal before and after). **Falls back:**
  Matroska/MKA, FLAC and MP3 input, two or more audio streams, a subtitle stream, `-ss` with a real video stream, E-AC-3
  in MP4 whose `dec3` rate is not the demuxer's
  average (44.1 kHz: the engine's average is not the reference's yet), an absolute or escaping `-hls_base_url`, any
  `-map` or other `-strict`. The audio's own seek offset (AC-3, E-AC-3 and Opus edit lists that start inside the first
  frame) is the same fix as for the MP4 audio seek. `-hls_base_url` is also served on the video lines (it changes only the playlist
  entries, as `hlsplaylist.c` writes it, not the `EXT-X-MAP` URI).
- **Probe (`sme probe`, ffprobe JSON) — served for MP4 and MOV input with H.264 video (with a VUI) and AAC-LC audio**
  when the answer equals ffprobe's in every field it prints (measured byte-identical on `h264_aac.mp4`,
  `mp4_bframes.mp4`, `mp4_editlist.mp4`, `tags.mp4`, `tags_udta.mp4`, `mov_qt.mov`). Every other input (TS, fragmented
  MP4, HEVC, HE-AAC, …) goes to the fallback. Values derived without a decoder that real files may
  expose: `coded_width`/`coded_height`, `has_b_frames`; please report any difference.
- **Probe for AC-3 and E-AC-3 in Matroska:** byte-identical to ffprobe for H.264 next to AC-3 or plain E-AC-3
  (stereo and 5.1, with and without mixing metadata: `h264_ac3.mkv`, `h264_ac3_51.mkv`, `h264_ac3_51_mix.mkv`,
  `h264_eac3.mkv`, `h264_eac3_51.mkv`). `channels`, `sample_rate` and `bit_rate` come from the sync headers of the packets
  read while probing (AC-3: the table rate; E-AC-3: `8 × frame size × rate / (blocks × 256)`), `initial_padding` is 256,
  `dmix_mode` and the four mix levels print as zeros whatever the bitstream says (the `_mix` files prove it). **Falls back:**
  a stream whose packets disagree, a dependent substream or an unnamed layout, and `ContentEncodings`.
- **Probe for AC-3 and E-AC-3 in MP4:** byte-identical to ffprobe for H.264 next to AC-3 or plain E-AC-3 in a
  progressive MP4 (`h264_ac3.mp4`, `h264_ac3_51.mp4`, `h264_ac3_51_mix.mp4`, `h264_eac3.mp4`, `h264_eac3_51.mp4`).
  `side_data_list` carries `Audio Service Type` from the `bsmod` of the `dac3`/`dec3` box (7 on more than one channel is
  printed as 8, karaoke, as `mov_read_dac3` does), `channel_layout` comes from that box's `acmod` and `lfeon`, `bit_rate`
  from the sync headers of the first eight samples (not the sample sizes), `initial_padding` is 0, and an edit list that
  cuts the decoder delay from inside the first sample keeps the stream's start at the edit's delay. **Falls back:** a file
  whose box is missing or disagrees with the sample entry or the headers, headers that disagree with each other, a
  dependent substream, an unnamed layout, and fragmented files.
- **Probe for Opus audio:** byte-identical to ffprobe for Opus in Matroska and MP4 (`opus_51_f1.{mkv,mp4}`,
  `opus_ambi_f2.{mkv,mp4}`, `h264_opus.mkv`, `h264_opus_delay651.mkv`, `opus_51.mkv`, `opus_noedit.mp4`, and generated variants across families 0, 1, 2 and non-whole-sample delays).
  Unified on `opus_head::parse` for both probe arms and `remux/mkv_audio.rs`. `CodecDelay` nanoseconds are rounded to the nearest 48 kHz sample (`(delay * 48000 + 5e8) / 1e9`).
  Mapping family 1 derives standard speaker layouts (`5.1`, `mono`, `stereo`, `3.0`, `quad`, `5.0`, `6.1`, `7.1`), family 2 derives ambisonic layouts (`ambisonic 1`, `ambisonic 2`, …),
  and MP4 tracks whose edit list begins inside a sample (pre-skip trimming) compute `start_time` and `StreamExtra`.
  **Falls back:** Opus with a channel mapping family other than 0, 1, or 2 (such as family 255), Opus whose timing inherits container file timing (`video_has_duration` / `takes_file`, such as `vp9_opus.webm`), an Opus MP4 without a `dOps` box, or an Opus Matroska track without `CodecDelay` (or delay = 0).
- **Probe for HEVC in MP4:** byte-identical to ffprobe on `hevc_aac_probe.mp4`, `hevc_main10_crop.mp4`,
  `hevc_yuvj420p.mp4` (x265, 8/10 bit, limited/full range, bt709 and bt2020/PQ colour, a cropped picture) and ten more
  generated files (4:2:0/4:2:2/4:4:4, B-frames 0 and 2, no VUI, an interlaced flag). The SPS is read up to the VUI's
  field/frame flags (`crates/sme-media/src/hevc_sps.rs`, ported from `libavcodec/hevc/ps.c`): `coded_width/height`,
  `has_b_frames`, `chroma_location`, aspect ratios, range, colours; `pix_fmt` becomes `yuvj420p` for full-range 4:2:0.
  **Falls back:** monochrome, a bit depth other than 8, 10, 12, RGB matrix coefficients, an SPS with `field_seq` or
  frame/field information unless the container says progressive, several SPS, HEVC in Matroska or TS.
- **Probe for HDR side data in MP4:** byte-identical to ffprobe on `hevc_master_display_clli.mp4` and six
  generated variants in  (DCI-P3 D65, BT.2020, 10-bit Main 10, paired with AAC audio, 25 fps, MOV container).
  Mastering display metadata (`mdcv` / Apple `SmDm`) and Content light level metadata (`clli` / `CoLL`) are parsed from sample entry
  child boxes via `hdr_boxes.rs`, stored in the probe model, and emitted in ffprobe's exact order and JSON format.
  **Falls back:** malformed or truncated HDR metadata boxes, unhandled side data boxes (`clap`, `st3d`, `sv3d`, `amve`),
  non-identity display matrix in `tkhd`, or HDR in Matroska.
- **Probe for Dolby Vision configuration side data in MP4:** byte-identical to ffprobe on `dovi/hevc_dovi.mp4`
  and six generated variants in  across `dvcC`, `dvvC`, `dvwC` boxes, profiles 5 and 8 (8.1, 8.4),
  compression modes (none, limited), 4-byte and full boxes, and combinations with HDR metadata (`mdcv` and `clli`).
  Configuration records are parsed through `dovi_config.rs`, stored in the probe model as `SideData::DoviConfiguration`,
  and serialized with exact field names and ordering in `probe_json.rs`.
  **Falls back:** malformed or truncated `dvcC`/`dvvC`/`dvwC` boxes (< 4 bytes or corrupted headers), unhandled side data
  boxes (`clap`, `st3d`, `sv3d`, `amve`), non-identity display matrix in `tkhd`, or Dolby Vision in Matroska.
- **Probe for PCM in MOV with `chan` layouts:** byte-identical to ffprobe on `chan/stereo.mov`, `chan/surround51.mov`,
  and six generated variants in  (sowt and twos codecs, mono with `chan` tag, stereo with `chan` tag, 5.1 with
  `chan` bitmap 0x3f, and paired with H.264 video). QuickTime `chan` boxes are parsed from sample entry child boxes through `chan.rs`
  to set canonical channel layouts (`stereo`, `5.1`, `mono`), sample size is populated from the sound description, bit rates are
  computed for PCM from sample bytes over duration, and `s16` sample format is emitted.
  **Falls back:** unknown or unhandled audio sample entries (`raw `, `in24`, ...), malformed or truncated `chan` boxes, unsupported
  channel layout tags or descriptions != 0, channel bitmap mismatches with declared channels, or unhandled container shapes.
- **Probe guards found by a sweep (2026-10-26; 0.1.17 served all three wrong):** an H.264/HEVC stream whose first
  video packet FFmpeg's decoder cannot split into NAL units (a sample offset pointing at other data, as in
  `hostile/h264_aac_moov_twice.mp4`, or a first block cut off by the end of the file, `hostile/h264_aac_trunc_half.mkv`)
  falls back, since ffprobe then prints none of the decoder's fields (`h2645_parse.c` `get_nalsize`); Matroska's
  `probe_score` is `matroska_probe`'s (50 when the EBML header's stated length holds no DocType,
  `hostile/h264_aac_ebml_len_zero.mkv`). The sweep over 200 fixtures and 151 generated variants: 0 served and different.
- **Probe for AV1 in MP4:** byte-identical to ffprobe on `av1_aac.mp4`, `av1_main_8bit_420.mp4`,
  `av1_bt709_full.mp4` and `av1_pq_nocolr.mp4` (and on two generated 320x180 files with and without `colr`). As FFmpeg
  does, the profile, level, tier, bit depth, colours and range come from the sequence header in `av1C` (`av1.c`
  `ff_av1_parse_seq_header`), and `mime_codec_string` gets its colour part when the header describes colours
  (`codecstring.c`). **Falls back:** an `av1C` without a sequence header or one that disagrees with it, a `colr` box that
  disagrees with the sequence header, monochrome, RGB (matrix 0), a stated chroma sample position, a colour FFmpeg has
  no name for, and AV1 in Matroska or TS. Before the merge fix the branch served `color_range` "tv" without colours on
  files whose sequence header says otherwise.
- **Probe for VP9 in MP4:** byte-identical to ffprobe on `vp9_profile0_8bit_420.mp4`, `vp9_bt709_full.mp4`, `vp9_pq10.mp4` and five
  generated files (4:4:4, BT.709 with and without `colr`, BT.2020 10-bit, 720p60).
  As FFmpeg's decoder does, `color_space` and `color_range` come from the first sample's key-frame header (`vp9.c`
  `decode_frame_header`, `read_colorspace_details`); ffprobe prints no primaries or transfer for VP9 in MP4. Profile, bit
  depth and subsampling of that header must agree with `vpcC`; the codec string's level is FFmpeg's `get_vp9_level` from
  the size and `avg_frame_rate` (`vpcc.c`), not `vpcC`'s. **Falls back:** a first sample that is not a key frame or
  whose header cannot be read, a header that disagrees with `vpcC`, RGB or a reserved colour space, a `colr` box (not
  measured), profile 1/3 4:4:0, and VP9 in WebM/Matroska. Before the merge fix the branch left out `color_space` on files
  whose bitstream states it.
- **Probe for MP3 in MP4:** byte-identical to ffprobe on `h264_mp3.mp4` (sample rate, channels, bit rate,
  codec details, `mime_codec_string` `"mp4a.40.34"`). The `mp4a` audio sample entry with an `esds` box (`objectTypeIndication`
  0x6B or 0x69) has its first audio frame validated through `mpeg_audio_header::parse`; encoder delay in an edit list
  cuts inside the first sample (`start_pts = 0`, `start_time = 0.000000`), `sample_fmt` is `"fltp"`, and `bits_per_sample` is 0.
  **Falls back:** missing or non-MP3 `esds` box, truncated or mutated first audio frame, and MP3 in Matroska or TS.
- **Probe for FLAC and ALAC in MP4/M4A:** byte-identical to ffprobe on 30 of 50 generated variants (the other 20 fall back; mono to 7.1, 8 to 48 kHz,
  16 and 24 bit, MP4 and M4A, with and without H.264, with tags and with a 0.5 s start offset). The
  `fLaC` entry with a `dfLa` box that holds only the STREAMINFO (`btrt` allowed) and the `alac` entry with its box (`btrt`
  allowed) are answered from the configuration box when it agrees with the entry (rate, channels): `sample_fmt` `s16`/`s32`
  (FLAC) and `s16p`/`s32p` (ALAC), `bits_per_raw_sample` from the box, the decoder's layout by channel count (FLAC `3.0`,
  `quad`, `5.0(side)`, `5.1(side)`, `6.1`, `7.1`; ALAC `3.0`, `4.0`, `5.0`, `5.1`, `6.1(back)`, `7.1(wide)`),
  `extradata_size` 34 and 36, `mime_codec_string` `flac` (none for ALAC), `bits_per_sample` 0. **Falls back:** other
  sample entry boxes (`chan`, `wave`: every QuickTime/MOV ALAC), fragmented files, a rate above 65535 Hz (the entry
  holds another rate than the box), 20 and 32 bit ALAC, FLAC other than 16 and 24 bit, a cookie with zero channels
  (the reference prints no streams), an `alac` box with version or flags set, a `dfLa` that is not exactly version 0
  plus one STREAMINFO block, and any mutated or truncated box. The HLS remux still refuses both codecs.
- **Probe for Fragmented MP4:** byte-identical to ffprobe for fragmented MP4 files (`moov` + `moof`/`traf`/`trun` sample runs) on `frag_duration.mp4`, `frag_keyframe_empty_moov.mp4`, `frag_separate_moof.mp4`, and generated variants (with keyframe empty moov, separate moof, default base moof, audio-only AAC, and 10-frame video). Stream sample tables and totals are reconstructed across all movie fragments via `fragment_samples.rs` (`mvex`/`trex`, `moof`/`tfhd`/`tfdt`/`trun`); stream and format durations, bit rates, and start times match ffprobe's exact formulas; frame rates are derived for constant sample duration and strictly uniform PTS step over at least 10 samples. **Falls back:** variable sample durations, irregular or duplicate PTS timestamps (e.g. `frag_every_frame.mp4` with duplicate B-frame timestamps, `h264_aac_fmp4.mp4`), fewer than 10 samples for video (where FFmpeg guesses from codec VUI), or unhandled codecs.
- **Probe for DTS in Matroska:** byte-identical to ffprobe for a DTS core next to H.264 in Matroska
  (`h264_dts.mkv`, `h264_dts_51.mkv` and generated mono, stereo, quad, 5.0 and 5.1 files at 32/44.1/48 kHz). Only core
  streams without extensions (`EXT_AUDIO` clear, every packet exactly one core frame) and the arrangements measured:
  `mono`, `stereo`, `quad(side)`, `5.0(side)`, `5.1(side)`; DTS-ES, 96/24 and DTS-HD (an extension substream) fall back,
  since FFmpeg names another profile and may drop the bit rate for them.
  `profile` is `"DTS"`, `sample_fmt` is `"fltp"`, `bits_per_sample` is 0, `initial_padding` is 0, and `bit_rate`
  comes from the agreeing core frame sync headers of the packets read while probing (`dts_header::parse`).
  `bits_per_raw_sample` is not printed for audio as ffprobe sets it to 0.
  **Falls back:** a stream whose packets disagree, a truncated or mutated DTS core header, and DTS in MP4 or TS.
- **TrueHD and MLP PCM decoder:** the Rust decoder accepts complete access units and emits signed interleaved
  32-bit PCM. The measured TrueHD cases cover stereo, 5.1 and the 7.1 presentation of an Atmos stream. It decodes the
  first three substreams and skips the fourth. Stereo and 5.1 MLP are also verified against the scalar reference.
  The TrueHD Matroska HLS route uses this decoder for the subset described above.
- **Probe for TrueHD in Matroska:** byte-identical to ffprobe for TrueHD next to H.264 in Matroska
  (`h264_truehd.mkv`, `h264_truehd_51.mkv` and generated mono, stereo, 5.0 and 5.1 files at 48/96 kHz from 16- and 24-bit
  input). The layout is the major sync's presentation, named only for the masks measured: `mono`, `stereo`, `5.0(side)`,
  `5.1(side)` (7.1 and Atmos streams fall back). `sample_fmt` is `"s32"`, `bits_per_sample` is 0, `initial_padding` is 0,
  `bits_per_raw_sample` is 24, and the stream is validated through a major-sync header found in the first block
  within 32 bytes (`mlp_header::parse`); no stream bit rate or profile is printed, matching ffprobe.
  **Falls back:** a first block without a major sync within 32 bytes, a corrupted major sync, and TrueHD in MP4 or TS.
- **Probe for MP3 in Matroska:** byte-identical to ffprobe for MP3 next to H.264 in Matroska (`h264_mp3.mkv`).
  `sample_fmt` is `"fltp"`, `bits_per_sample` is 0, `initial_padding` is 0, `mime_codec_string` is `"mp4a.40.34"`,
  and `bit_rate` comes from the agreeing MPEG audio frame headers of the packets read while probing
  (`mpeg_audio_header::parse`).
  **Falls back:** a stream whose packets disagree, a truncated or non-Layer-3 MPEG audio header, and MP3 in TS.
- **Probe for Vorbis in Matroska/WebM:** byte-identical to ffprobe for Vorbis next to H.264 in Matroska
  (`h264_vorbis.mkv`) across channels 1 to 8 (`mono`, `stereo`, `3.0`, `quad`, `5.0`, `5.1`, `6.1`, `7.1`) and sample
  rates 8000 to 48000 Hz. `sample_fmt` is `"fltp"`, `bits_per_sample` is 0, `initial_padding` is derived from `CodecDelay`,
  `mime_codec_string` is `"vorbis"`, no stream bit rate or profile is printed, and the stream is validated through its
  Xiph-laced identification header in `CodecPrivate` (`vorbis_header::parse`).
  **Falls back:** a mutated or non-matching Vorbis identification header, invalid Xiph lacing, and unsupported video codecs
  (such as VP9 in WebM, until VP9 Matroska probe is served).
- **Probe for AV1 in Matroska/WebM:** byte-identical to ffprobe for AV1 video in Matroska and WebM
  (`av1_aac.mkv`), both alone and next to AAC, Vorbis or MP3 audio across 8-bit and 10-bit (`yuv420p`, `yuv420p10le`).
  `profile`, `level` and pixel format are derived from `av1C` in `CodecPrivate` (`av1_config::parse_av1_config_record`),
  `mime_codec_string` from the sequence header (`av01...`), `has_b_frames` is 0, aspect ratio and colour metadata from
  `video_signal::av1`.
  **Falls back:** corrupted or truncated `av1C`, an `av1C` whose sequence header is missing or disagrees, unsupported
  audio codecs (such as PCM), or Opus audio next to AV1 (which ffprobe answers differently, until T66).
- **Probe for Matroska/WebM with H.264 (VUI with `num_reorder_frames` 0 to 2), AAC-LC and SubRip streams:**
  byte-identical to ffprobe (JSON with streams, format and chapters) on `h264_aac.mkv`, `chapters.mkv`, `tags.mkv`,
  `tags_late.mkv`, `h264_aac_srt.mkv`, `h264_aac_bf_44k.mkv` and 30 generated files (2 to 350 frames, 8/44.1/48 kHz audio,
  B-frames 0 to 3, 10/24/25/30/60 fps, with and without subtitles). Rules reproduced: stream `start_time` from the first
  block (audio plus its codec delay), the file's `start_time`, `probe_score` 100, `initial_padding` from `CodecDelay`, and
  the video stream's `duration`/`duration_ts` and `start_time`, by FFmpeg's rule: an H.264 stream whose start ffprobe's analysis cannot learn — fewer than 8
  pictures at reorder depth 0, fewer than depth + 2 at depth 1 and 2 — takes the file's duration and the file's start
  (the earliest start of the other streams). Such an answer depends on how far the analysis reads, so `sme probe` serves
  it only when the command's `-probesize` (default 5,000,000) and `-analyzeduration` (default 5 s) are more than twice
  what the answer needs (Jellyfin's `-analyzeduration 3000000` passes for ordinary files); checked by
  `scripts/ci/sweep-mkv-duration.py` (355 runs, 0 served answers different). **Subtitle and attachment streams
  (SUB-04):** SubRip, ASS/SSA, PGS, VobSub and DVB subtitle tracks. PGS dimensions come from presentation
  segments and VobSub dimensions from its codec-private `size:` line. The probe also serves
  attachment streams (`filename`, `mimetype`, `title` tags; `codec_name` `ttf`, `otf`, `bin_data` from the MIME type, none
  for other types; the file's start and duration in a 1/90000 time base) are served, equal to ffprobe on `mkv_multi.mkv`,
  `mkv_pgs_ass_font.mkv` and `mkv_subs_variants.mkv`. A subtitle whose first packet lies past the packet that decides the
  video's start is left to ffprobe: its analysis may not have read that far (`subs_late_12s.mkv`: SubRip takes the file's
  start and duration, PGS has no size). **Picture attachments (SUB-05b):** baseline JPEG and supported PNG images are
  listed in file order after the tracks as `attached_pic` video streams, with `filename`, `mimetype`, optional `title`,
  and the file's start and duration in a 1/90000 time base. Each picture is limited to 16 MiB, with up to 64 MiB total
  picture data per probe. **Falls back:** GIF, TIFF, other image MIME types, unsupported JPEG/PNG shapes or limits,
  incomplete attachments, `Tags` aimed at an attachment, WebVTT tracks, an ASS track without a script header, any other codec (VP9, AV1, HEVC,
  MJPEG, DTS, TrueHD, …; Opus and AC-3/E-AC-3 are served beside H.264), an H.264 stream without `num_reorder_frames` or with depth above 2, a block before
  time zero, a video stream with side data (stereo mode, cropping, HDR metadata, projection), a video-only file with so
  few pictures that ffprobe prints no start, and a command whose `-probesize` or `-analyzeduration` is too small for the
  answer (ffprobe then decodes fewer packets and prints other values).
- **Input `-ss` (seek) on the direct-stream command, MP4/MOV input:** `-ss <seconds>` or
  `-ss [[HH:]MM:]SS[.fraction]` placed before `-i`, with `-copyts` as always, and `-start_number`. As FFmpeg does
  (`mov_read_seek`; measured with a sweep of 26 values on a 30 s file and on the 9 s fixture): the video starts at the
  last sync sample whose **presentation** time is not after `-ss`, the audio at its last sample not after that sample's
  **decode** time; packets before `-ss` are kept, so the output starts earlier than `-ss`; `-ss` beyond the end starts
  at the last sync sample. Playlist and packets equal the reference's (CONT-01 rows `hls -ss …`). `-ss` after `-i`,
  two `-ss`, forms with a sign, exponent, unit or more than three clock fields, and any `-ss` on TS input go to the
  fallback (Matroska and WebM `-ss`: see below). A `-start_number` above INT64_MAX − 2^32 goes to the fallback too
  (the reference's segment counter is a signed 64-bit number that overflows past INT64_MAX).
- **Where the input and output may be, for both families:** a local path or a `file:` URL (outputs too: `file:/dir/index.m3u8`,
  and also without a folder, as Stratos's server writes them in the session folder: playlist
  `file:ffmpeg.m3u8`, segments `-hls_segment_filename file:segment-%d.m4s`, which the reference lists in the playlist as
  `file:segment-0.m4s`; 0.1.12 and earlier sent that line to the fallback); or an `http://` URL whose host is a **loopback IP literal**
  (127.0.0.0/8, `::1`; never a name) when the command carries `-protocol_whitelist` naming `http` and `tcp` (Stratos's
  shape: `-protocol_whitelist http,tcp -i http://127.0.0.1:<port>/media/<lease>`). The HTTP input is read with `Range`
  requests (`206` with matching `Content-Range`/`Content-Length`, no redirects, no chunked bodies, timeouts, bounded
  sizes); the container is read from the bytes, so only MP4/MOV (and, for the probe, what the probe serves) is
  answered. A whitelist that does not name the input's protocol, a host that is not loopback, a `404`, a redirect, a
  server that ignores `Range`, or a length that changes mid-run send the command to the fallback (before any
  output is written). So do an `http://` input without a whitelist and two `-protocol_whitelist` options (FFmpeg
  obeys the last; `sme` does not choose). Each request has a 60 s deadline as a whole, and one reader fetches
  at most eight times the resource's length. **Limit:** bytes that change between two requests while the length
  stays the same are not noticed (no `ETag`/`If-Range`); the input is the caller's own loopback lease. Measured: `ffprobe` over HTTP and over `file:` is byte-identical to the reference's; the HLS
  playlist for an HTTP input with `file:` outputs equals the reference's.
  **Since G18 (0.1.35) the subtitle extraction and re-encoding lines take the same loopback HTTP input** (Stratos's
  share-based runs, mail 2026-11-01 13:00): the container is sniffed from the first bytes (EBML → Matroska/WebM, else
  MP4/MOV) and must match what the codec implies (`-c:s copy` → Matroska, `-c:s srt` → MP4), otherwise the fallback.
  Measured (the S28 review's 21 real-shaped inputs over a local Range server): 146
  lines byte-identical to the reference over the same URL, 0 different; the 9 that fall back fall back on the local
  file too (content not proven).
- **Progress and piped stdin on native HLS.** `-progress pipe:1`, `pipe:2`, or a local path (including a `file:` URL)
  writes flushed key=value blocks while packets are processed. The default interval is 0.5 seconds, and a positive
  decimal-seconds `-stats_period` overrides it. The intermediate blocks report the video count, the trailing mapped
  decode time, and speed based on active time. The existing final `progress=end` block follows the final playlist.
  On Linux x86-64 and AArch64, redirected stdin supports `q` to flush the accepted packets and close the playlist,
  `p` to pause before the next packet, and `u` to resume. `-nostdin` disables reading the pipe. A pause pauses the
  progress clock, and closing the input pipe resumes work. Input preparation and reads already in flight finish before
  the mux checks for a command. This scope covers TS and fMP4 HLS output.
- **Stratos's direct-stream command, MP4/MOV input (`HlsCommandFactory`):** `-hide_banner -nostdin -v error -y
  -progress pipe:1 -nostats [-ss <t>] -protocol_whitelist http,tcp -i <input> -map 0:v:0 -map 0:a:<n> -c:v copy -c:a copy
  -map_metadata -1 -map_chapters -1 -copyts -output_ts_offset <s> -max_muxing_queue_size 2048 -f hls -hls_time <s>
  -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4 -hls_fmp4_init_filename <name> -hls_segment_filename
  file:<dir>/%d.m4s -start_number <n> file:<dir>/main.m3u8`, as the family beside Jellyfin's. What differs, all
  measured against the reference: there is no `-avoid_negative_ts disabled`, so the muxer's default moves the earliest
  first timestamp of the mapped streams to zero; there are no `+frag_discont+skip_sidx` movflags, so every track starts
  at its first `dts`, fragments continue where the previous one of the track ended, and every segment starts with a `sidx`
  per track; `-output_ts_offset` (measured with 0, 12.5 and −1 s; any value in seconds the parser reads is run) is added
  to every timestamp and shows in the `sidx` times and the init segment's empty edit, never in `EXTINF`. `-map 0:a:<n>`:
  measured with `n` = 0 and 1 (`stratos-two_audio_mp4_a1`, `hybrid-two_audio_mp4_a1`, a file with two audio tracks); a larger `n` that the file
  does not have goes to the fallback. `-tag:v hvc1` is only run when the input's sample entry already is `hvc1`: the
  `hvc1` case had no golden at the time (later HEVC MP4 goldens added for the Matroska ones); the fallback on
  H.264 is tested. `-map_metadata -1`
  writes `und` as the language. `-c:v:0 copy -c:a:0 copy` and `-codec:v:0 …` are the same as `-c:v copy -c:a copy` (tested
  in both families).
- **The hybrid (Stratos's planned command):** Jellyfin's two settings (`-avoid_negative_ts disabled`,
  `-hls_segment_options movflags=+frag_discont+skip_sidx`) together with `-output_ts_offset`, `-hls_playlist_type event`
  and `-hls_segment_filename file:<dir>/segment-%d.m4s`, for MP4/MOV input. Timestamps are kept (no move to zero), there
  is no `sidx`, and the later segments continue where the previous one of the track ended. Served and equal to the
  reference (playlist, every segment byte for byte) on five goldens `corpus/golden/fixtures-hls/hybrid-*` (offsets 0, 12.5
  and −1, `-ss 4` with `-start_number 2`, three segments, `-map 0:a:1`) and the CONT-01 rows `hybrid …`. One of the two
  settings without the other stays a fallback.
- **`init.mp4` equals the reference's, except the encoder tag, for MP4/MOV/Matroska input:** a source
  without `btrt` gets one at the end of each sample entry (buffer 0, both rates the stream's bit rate); a QuickTime audio
  entry (`mp4a` version 1 with `wave`/`chan`) becomes the plain version-0 entry with its `esds`; a QuickTime video entry's
  vendor/quality words are zeroed; the `esds` `ES_ID` is the output track number. Checked byte for byte on `mov_qt.mov`,
  `h264_aac_fmp4.mp4` and the two-audio MP4 (CONT-01 compares `init.mp4` in every HLS row). **Not equal:** `mjpeg_aac.mov`
  (MJPEG video): its video entry is not rewritten, so its init differs; T41d restricts the remux to H.264 video, so it falls back.
  `stratos …`, goldens `corpus/golden/fixtures-hls/stratos-*`); `init.mp4` differs only in the encoder tag. The
  transcode variant (`-c:v libx264`, …; Jellyfin's libx264 line is served in the GPL build, VID-02b), `-tag:v hvc1` on H.264, and Matroska/WebM input still go to the fallback.
- **Jellyfin's software H.264 transcode to HLS, GPL build only (VID-02b) — the first video transcode `sme` serves.**
  Jellyfin's line with `-codec:v:0 libx264` and its options: `-preset`, `-crf` or `-maxrate`/`-bufsize`,
  `-profile:v high|main|baseline`, `-level`, `-x264opts`, `-sc_threshold`, `-threads`,
  `-force_key_frames expr:gte(t,n_forced*<s>)`, and `-vf` with `setparams=` (BT.709/BT.2020 names), `scale=` (the
  expressions Jellyfin writes: `trunc`, `min`, `max`, `iw`, `ih`, `a`, `ow`, `oh` and the rest of the eval.c subset;
  `-2` and the like keep the aspect) and `format=yuv420p`, each at most once and in that order. The audio is copied or
  goes through the AC-3 line above. The input is MP4, MOV or Matroska with progressive 8-bit 4:2:0
  H.264 and no side data, without `-ss`, with `-avoid_negative_ts disabled` and `+frag_discont+skip_sidx` (Jellyfin's
  shape). libavcodec n8.1.3 decodes (only its H.264 decoder, LGPL, linked statically) and libx264 `0480cb05`
  encodes (jellyfin-ffmpeg's pin). Both are called, never rewritten, and their versions equal the reference's, so the
  encoder tag (`Lavc62.28.103 libx264`) and the encoder's output match. Reproduced in Rust (`video_transcode.rs`):
  decode timing (`best_effort_timestamp`), `setparams`, `vf_scale`'s size expressions, its SAR and chroma location, the
  CFR sync that `-copyts` into HLS selects, `-force_key_frames` on `t`, `av_guess_frame_rate`, the mux timescale, the
  `avc1` entry (`avcC`, `colr`, `pasp`, `btrt` from the CPB properties, a fractional `tkhd` width), and the dts
  interleaving with the 10 s `max_interleave_delta`. The default (LGPL) build has no libx264 and refuses the line
  before it opens anything, so the fallback runs it.
  **Measured against the reference** (12 own variants: 360p, 480p 23.976 MKV, 480p
  29.97, 720p30, MOV main@3.1, 1080p MKV; CRF and VBV; `-threads 0` and `1`; the max-width and box scales of
  Jellyfin, `scale=-2:360`, a pass-through scale; AC-3 5.1 audio). 10 of 12: playlist, `init.mp4` (except `udta`)
  and every segment **byte for byte identical**. The scaled variants are compared with `-cpuflags 0` (libswscale is
  not ported yet: the scale variants equal the reference without SIMD). Two differ in bytes (v05 1080p MKV with VBV
  and `-threads 0`; v11 720p with AC-3 and `-threads 0`), because there **the reference does not repeat itself**:
  two reference runs differ (libx264's frame threads with VBV). There every packet's pts, dts and flags are equal,
  the AC-3 audio is byte-identical, and the video quality matches the reference's own run-to-run spread. v05: PSNR
  40.19 to 40.29 dB and SSIM 0.9893 to 0.9896 (`sme` against the reference, two runs), against 40.21 dB and 0.9894
  (reference against reference). v11: 42.23 to 42.52 dB and 0.9934 to 0.9938, against 42.66 dB and 0.9940. The stated threshold for a non-deterministic case: packets
  equal, PSNR ≥ 38 dB, SSIM ≥ 0.98. **Falls back:** the default build; 4:4:4, 10-bit, interlaced input or input
  with side data; another video codec; a mixed copy (`-codec:v copy` with libx264 options); other filters or filter order; presets,
  profiles and option forms not listed. The decision is made when the input is opened, before any file is written.
  (VID-03 widened the line: `-ss`, Stratos's shape and AAC audio, next entry.)
- **The libx264 line with an input `-ss`, in Stratos's shape, and with AAC audio (VID-03, GPL build).**
  - **Input `-ss`** in both shapes. As in FFmpeg the input is sought to the keyframe before the seek point and the
    pictures before it are decoded and dropped (`trim` on the input's ticks, rounded to nearest). With `-copyts`
    (Jellyfin) the times stay the file's and the cut is at start time + `-ss`, with the VSCFR sync; without it
    (Stratos) every time moves back by start time + `-ss`, the cut is at 0 and the CFR grid starts at 0.
    `-force_key_frames` counts from the first kept picture. Copied audio keeps the packets before the seek point
    (`copy_prior_start`); re-encoded audio is trimmed by `atrim` at the same point.
  - **Stratos's line** (its `HlsCommandFactory`, read from its goldens and mails, not copied): `-map 0:<v> -map 0:<a>`,
    `-vf scale=w=\'min(iw\,W)\':h=\'-2\'` or the box form with `force_original_aspect_ratio=\'decrease\'` and
    `force_divisible_by=\'2\'`, then `format=pix_fmts=\'yuv420p\'`; `-c:v libx264 -preset veryfast -profile:v high
    -force_key_frames expr:gte(t,n_forced*6) -sc_threshold:v 0` with `-crf N` or `-b:v N -maxrate:v N -bufsize:v 2N`;
    no `-copyts`; `-output_ts_offset` equal to the seek; event playlist, `segment-%d.m4s`, the muxer's own fragments.
    The filter text is read in FFmpeg's two escape levels (the graph parser's `av_get_token`, then the filter's
    `key=value` options; `filter_text.rs`), so both Jellyfin's and Stratos's spellings work; `vf_scale`'s
    `force_original_aspect_ratio` (decrease/increase) and `force_divisible_by` are ported.
  - **Audio**: copied, or re-encoded to AC-3 or AAC next to the video, in both shapes. Without
    `-copyts` the decoder sees the shifted times; the MP4 edit-list skip is still found on the file's own time.
  - **The x264 build**: jellyfin-ffmpeg builds x264 with its image's CFLAGS (`-O2 …` after x264's own `-O3
    -ffast-math`), so x264 runs at `-O2`. At `-O3` the pictures of some CRF inputs drifted apart after a few seconds;
    `scripts/native-libs.sh` now builds it the same way (`docs/NATIVE.md`).
  **Measured against the reference** (27 own variants on 8 generated inputs: 360p30,
  480p 23.976 MKV, 480p 29.97, 576p MOV, 720p MP4, 720p MP4 with AC-3 5.1, 1080p MKV, 1920x800 24 MKV; seeks at 0.5 to
  18 s; start numbers 0 to 3; the max-width, max-height and box scales; CRF and bit rate). **Byte for byte
  identical** (playlist, `init.mp4` without `udta`, every segment): Stratos S01, S02, S04 to S08, S10 to S15; Jellyfin
  J01 to J05, J07, J08, J10 to J12. The audio re-encodes that downmix or encode AAC (S11 to S14, J10 to J12) are
  compared with the reference run with `-cpuflags 0`, like every audio line here (its SIMD float paths round
  differently); AC-3 5.1 to 5.1 (S15) is identical to the SIMD reference too. **Not byte-identical, proven by
  packets and quality**: the bit-rate cases (S03, S09, J06, J09: `-b:v` or `-maxrate`/`-bufsize`). S03 and J06 run
  with `-threads 1`, where the reference repeats itself byte for byte (two runs of S03 checked), yet the pictures
  equal the reference's only for the first seconds and then drift. CRF without VBV is byte-identical, so the cause
  is x264's floating-point rate control in a different native build: `-ffast-math` code from GCC 13 (ours) against
  GCC 15.2 (the reference's), or the libm its static build carries. S09 and J09 use `-threads 0`. In all four
  every video packet's pts, dts and flags are equal, and the copied audio is identical. Quality, `sme` against the
  reference (PSNR average / SSIM): S03 47.85 dB / 0.99886 (192 packets), S09 54.42 dB / 0.99927 (600), J06
  47.15 dB / 0.99785 (375; its AC-3 downmix is compared with the SIMD reference), J09 45.14 dB / 0.99651 (50).
  Threshold as in VID-02b: packets equal, PSNR ≥ 38 dB, SSIM ≥ 0.98. VID-02b's 12 variants, run again with this
  x264 build, give the same results as before (10 identical, v05 and v11 non-deterministic in the reference).
  **Still falls back**: the default build; HDR, 10-bit, 4:4:4 or interlaced input, input with side data; other
  encoders; `-copyts` in Stratos's shape or `-output_ts_offset` in Jellyfin's; optional maps (`0:v:0?`); filters
  other than `setparams`, `scale`, `format`.
- **FFmpeg's frame-rate estimate for MP4/MOV, QuickTime AC-3 entries and 600-tick MOVs (VID-04).**
  - **The libx264 line on MP4/MOV whose `stts` durations vary** (23.976 fps at a time scale of 16000, 600 or 90000;
    29.97 and 59.94 at 600): `mov_read_trak` states no `r_frame_rate` there, so FFmpeg estimates it while the header is
    read. `mov_build_index` feeds the first 99 video samples' decode times (from 0, less the largest negative `ctts`)
    to `ff_rfps_add_frame`, and `mov_read_header` calls `ff_rfps_calculate` (`crates/sme-media/src/rfps.rs`, ported
    from `demux.c`). The result feeds `av_guess_frame_rate` and so the x264 time base and the CFR grid. Before VID-04
    these files fell back ("a frame rate the engine does not guess as FFmpeg does"); the most common film shape.
  - **QuickTime sound entries version 1** (`ac-3` with `wave`/`frma`/`dac3`): the muxer writes a version 0 entry with
    the `dac3` and a `btrt` whose rate is the nominal one, as the reference does. Before, such a MOV's copy and libx264
    lines were served with a different `init.mp4`.
  - **Video time scales below 10000** (QuickTime's 600) on the copy lines (HLS and progressive fMP4): `movenc.c`'s
    `mov_init` doubles the time scale until it reaches 10000 (600 to 19200) and the packets, durations and edit start
    are rescaled with it; an input shift is added before, in the input's ticks. Before, the HLS copy of such a MOV was
    served with the input's time scale (different output), and the progressive line with a shift fell back.
  **Measured against the reference** (19 generated inputs, 12 s
  640x360 with B-frames: 23.976, 24, 25, 29.97, 30, 50, 59.94 fps in MP4 and MOV at time scales 600, 16000, 24000 and
  90000, MKV for contrast, two MKV-to-MP4 remuxes, a 24-then-30 fps file). **Byte for byte identical**: 53 of 57
  libx264/copy HLS variants (Jellyfin's libx264, Stratos's libx264 with `-ss 3.3`, Jellyfin's copy) and 51 of 57
  progressive variants (none, `-ss 3.3`, `-ss 3.3 -copyts`). The review files `m51.mp4` and `st.mov` give identical
  results on the libx264 and copy lines. **Still falls back**: an estimate FFmpeg would not reach from the header (it
  then tries again while it analyses packets, and at last takes the codec's rate: not modelled); `avg_frame_rate` and
  the estimate more than 10 % apart (the 24-then-30 file on the libx264 line, as `av_guess_frame_rate`). (MP4s
  remuxed from Matroska whose AAC edit starts between samples fell back here; served since VID-05, next entry.)
- **MP4s remuxed from Matroska and QuickTime edits; the frame-rate estimate in the probe (VID-05).**
  - **An AAC edit list that starts between samples.** FFmpeg's Matroska→MP4 remux writes the AAC encoder delay
    in milliseconds, so its `media_time` lands inside a frame (1008 of 1024 samples at 48 kHz). `mov_fix_index` keeps
    the frame the edit starts in, sets `skip_samples` to the samples before the edit and moves that packet's times
    back by them; `update_initial_timestamps` adds `skip_samples` back to the start time, so the stream starts at the
    edit's delay (`mov.c`, `demux.c`). The probe treated AAC like the frame-aligned edit (1024) only, gave no start
    time ("the input's start time is not known") and every line with a shift or seek fell back. It now handles AAC
    as it handled AC-3, E-AC-3, MP3 and Opus; the packet source already placed the packets as `mov_fix_index` does.
  - **The probe's `r_frame_rate` for MP4/MOV whose `stts` varies** (VID-04's estimate, `rfps.rs`): `mov_read_header`
    makes it, so ffprobe prints it. The probe used to refuse these files ("streams.r_frame_rate"), which covers most
    23.976 MP4s and every MKV→MP4 remux. `tb_unreliable` at header time sees an empty codec context, so the estimate
    runs for time bases of 1/101 s and finer or coarser than 1/5 s, whatever the codec. The decode times start at minus
    `dts_shift` (the most negative `ctts`).
  - **The probe of AC-3 and E-AC-3 in QuickTime sound entries version 1**: the `dac3`/`dec3` is read inside `wave`, as
    `mov_read_wave` does.
  **Measured against the reference** (11 generated inputs, 12 s 640x360 with B-frames: MKV→MP4
  remuxes with AAC at 48 and 44.1 kHz, AC-3, E-AC-3 and Opus at 23.976, 25 and 29.97 fps, three with the audio or
  the video starting 0.25 to 0.5 s late; three QuickTime-like MOVs at 600 ticks with an empty edit in front of the
  video or the audio). **Byte for byte identical**: the probe (`probe.sh`, `-show_format -show_streams -show_chapters`)
  on all 11 and on VID-04's 19 inputs; 77 of 77 HLS variants (Jellyfin's libx264 without and with `-ss 5.2`,
  Stratos's libx264 with `-ss` 0.5, 3.3 and 7.1, Jellyfin's copy without and with `-ss 4`); 55 of 55 progressive
  variants (none, `-ss` 0.5, 3.3, 7.1, 7.1 with `-copyts`). VID-04's MKV→MP4 remuxes now serve on all their lines.
  **Still falls back**: edit lists with a second media edit, an empty edit after the media edit, or a rate other
  than 1.
- **When `sme` serves a command it prints nothing on stderr** (FFmpeg prints its stats line there unless `-nostats`); `-progress` is the supported way
  to follow a served run.

## `SME_REPORT` reasons for a fallback or failed run

`reason` is a short code. For a command line that does not parse (`parse`) it also says where parsing stopped, by option
name only, never a value, path or URL: `parse: unknown option -foo`, `parse: missing value for -i`,
`parse: stream specifier on -hls_time`, `parse: unknown program`. An unsupported option or value is named the same way,
by the option only (`unsupported_option: -vf`, `unsupported_value: -hls_segment_type`). The options Stratos's background jobs send
(`-progress`, `-protocol_whitelist`, `-ar`, `-t`, `-quality`, `-vf`, `-output_ts_offset`, `-frames`) are in the option
table. Unsupported uses fall back with a family reason (`unsupported_input`, `unsupported_option`). A mid-run hand-over in `hls-direct` keeps its own fallback line with reason `mid-run hand-over`.

When `sme` starts serving a run and it ends with an error without falling back (`CLI-06`, decision E-17), it writes
`mode: failed` (never `mode: served`) with one of these fixed reason codes (no paths, values or URLs):
`stdout_write` (`probe` stdout write or flush error), `write_failed` (`hls-direct`, `progressive-mp4`, `subtitle-srt`,
`subtitle-extract`, `subtitle-encode` output write error), `progress_write` (`hls-direct` `-progress` file error),
`playlist_failed` (`hls-direct` playlist write error), `malformed`, `unsupported`, `read_failed`, `build_failed`,
`invalid_run`, or `remux_failed` (`hls-direct` and `progressive-mp4` container/source, fragment-build or run-state
errors).
- **Matroska colour and HDR in the probe, H.264 and HEVC.** The `Colour` element's matrix, primaries, transfer,
  range and chroma siting (`mkv_parse_video_color`), `MasteringMetadata` (as exact fractions, `17/25`, `53/200`: `av_d2q`
  of the file's floats), `MaxCLL` and `MaxFALL` (the content light level is printed first, then the mastering display).
  Where container and bitstream disagree the container wins, as ffprobe's `parameters_from_context` (demux.c:2588) decides:
  the range if the container sets one, primaries, transfer and matrix together if it sets any (an unset one stays unknown),
  the chroma location if both sitings are stated; otherwise the decoder's values (VUI) are printed. Full-range 8-bit video is
  `yuvj420p`/`yuvj422p`/`yuvj444p` (H.264 from the VUI's range, else the container's; HEVC 4:2:0 from the VUI). **HEVC in
  Matroska is probed as a whole now** (it had no probe arm), start and duration decided with `sps_max_num_reorder_pics` as
  for H.264. Left to ffprobe: a colour number ffprobe cannot name (or above 255), 4:4:4 H.264 with RGB matrix coefficients
  (`gbrp`), a second `Colour` element, any `BlockAdditionMapping` (Dolby Vision `dvcC`/`dvvC`, type 0), a malformed
  `MasteringMetadata` (float of another size than 4 or 8), HEVC with Opus. Measured on 47 generated variants (43 served, 4 left to
  ffprobe on purpose) and a sweep of 98 Matroska/WebM files plus the fixtures, 13 goldens `corpus/golden/fixtures-ffprobe/colour_*`.
- **Full-range video in MP4/MOV: `yuvj*` pixel formats.** 8-bit full-range H.264 prints `yuvj420p`, `yuvj422p` or
  `yuvj444p` (the range of the VUI when it has a video signal type, else the `colr` range, as the decoder's `get_pixel_format`
  reads it); HEVC 4:2:0 from the VUI only (as before); 10-bit stays `yuv420p10le`. The printed `color_range` keeps the container-wins
  the rule below. H.264 4:4:4 with RGB matrix coefficients (`gbrp`) falls back. Same helper as Matroska
  (`video_signal::decoder_pix_fmt`). Measured on 17 MP4/MOV variants and a sweep of 348 files; goldens `corpus/golden/fixtures-ffprobe/range_*`.
- **HEVC SPS as ffprobe reads it.** A corrupted HEVC SPS that ffprobe refuses goes to the fallback: an overread
  at the end of the SPS, an image size `av_image_check_size` refuses, a CTB alignment or conformance window that does not fit,
  or a `vps_id` that names no decoded VPS (part 1; the 50 measured vectors in `crates/sme-media/tests/fixtures/hevc_sps/measured.tsv`, test
  `acal4_part1_refuses_the_fifty_measured_vectors_ffprobe_refuses`). The NAL units of an `hvcC` are taken by their own
  header, not by the array's type byte, as `ff_hevc_decode_extradata` does (part 2; fixtures
  `mp4/hevc_hvc1_hvcc_*.mp4` with goldens). Valid SPSs are unchanged.
- **H.264 `avcC` records as ffprobe reads them.** `sps_of_avcc` now reads a record the way
  `ff_h264_decode_extradata` does, so a damaged record whose SPS ffprobe does not show goes to the fallback: a version byte
  that is not 1; a record cut inside its parameter sets, or with an SPS or PPS entry that runs past its end; a PPS list
  in which FFmpeg reads no PPS (none, a NAL of another type, a PPS that names an SPS that is not there, flexible macroblock
  ordering, an offset out of range); an SPS refused in all three attempts; a picture `av_image_check_size` refuses. The NAL is
  split as `ff_h2645_packet_split` splits it: `00 00 02` ends it only after an escape, and without an escape the reader goes
  on into the bytes that follow in the record. Kept where ffprobe keeps: picture-order offsets of any length
  (`get_se_golomb_long`), scaling lists as `get_se_golomb` reads them; a sample aspect ratio without a denominator gets 1.
  **Measured against the reference** (jellyfin-ffmpeg 8.1.3-2, each input put into `h264_ac3_seek.mp4`): of the 1,598
  distinct inputs of 1,637 disputed cases, 418 were as ffprobe before and 1,598 are now; of 14,058 further inputs
  (every cut and byte mask of the 34 real records, a sample of flipped SPS) 13,681 before and 13,989 now, none worse. The 69
  left are not decided by the record: a changed NAL length size (68) and a PPS whose own id changed (1) are served, and
  ffprobe prints `profile=unknown` because the stream's packets no longer fit. The 34 real records and every golden are
  unchanged (tests `crates/sme-media/tests/hycal2_vectors.rs`).
- **HEVC `hvcC` NAL extraction as ffprobe decides it (PROBE-09).** `hevc_sps.rs` now shares `extract_nal` and
  `nal_size_bits` (`crates/sme-media/src/nal_split.rs`, ported from `ff_h2645_extract_rbsp` and `get_bit_length` in
  `libavcodec/h2645_parse.c:37-150`, `348-376`) with `h264_sps.rs`, replacing the old `extract_rbsp` and `hevc_rbsp_bits`:
  `00 00 02` ends a VPS or SPS NAL only after an emulation-prevention byte (`00 00 03`), and an uncopied NAL (one with
  neither `00 00 03` nor `00 00 01`) is borrowed in place from the `hvcC` record so FFmpeg's bit reader reads into the
  following record bytes before the end-of-SPS `get_bits_left < 0` check. **Measured against the reference**
  (jellyfin-ffmpeg 8.1.3-2, each input patched into `hevc_yuvj420p.mp4`): across 32 `hvcC` records (16 distinct fixture and
  corpus records plus their 16 unescaped counterparts), 78,371 prefix cuts, 391,695 byte-masked records, and 640,000
  bit-flipped SPS records, up to 200 disputed inputs per class were judged with `ffprobe` (`6/6` in `real`, `6/6` in
  `cuts`, `200/200` in `bytes`, `200/200` in `flips`, none worse). Every HEVC probe golden is unchanged
  (tests `crates/sme-media/tests/hevc_sps.rs`).
- **MP3 files in the probe.** `.mp3` input (and loopback HTTP input whose bytes are MPEG audio) with the
  shape `libavformat/mp3dec.c` reads from a header alone: optional ID3v2.3/2.4 tags, then a Layer 3 frame carrying a **Xing
  or Info tag** (the LAME/FFmpeg writers' default), then ordinary frames. Served: `probe_score` (`mp3_read_probe` and the
  growing probe window, 25 for the shortest files and 51 from seven frames), duration, `start_pts` and the encoder delay
  (`LAME`, `Lavf`, `Lavc` tags), the stream `bit_rate` (the first frame for Info/CBR, `size · 8 · rate / samples` for a Xing
  VBR tag), the format `bit_rate` from the file size, the `encoder` stream tag only when the Info tag's CRC-16 holds, format
  tags from ID3v2 text and `COMM` frames in all four encodings (key conversions, `TCON` genre numbers, first value wins) or from a
  trailing ID3v1 tag when ID3v2 gave none. Times are printed as ffprobe's `%f` of a double (a time exactly half a microsecond
  long rounds as the double does: 16 kHz files print `0.069062`; the rule applies to every container now, `TimeValue::ffprobe_seconds`).
  **Falls back (with the reason in `SME_REPORT`):** no Xing/Info tag, a VBRI tag, a file longer than the size the tag
  states (concatenated or trailing data), junk before the first frame, Layer 1 and 2, ReplayGain in the Info tag or in ID3v2,
  pictures (`APIC`), lyrics, `PRIV`, `GEOB`, chapters, ID3v2.2, unsynchronised or extended-header tags, frame flags, a date
  FFmpeg merges (`TYER`, `TDAT`, `TIME`), two frames with one key, an ID3v1 field that is not UTF-8, an ID3v2 tag that
  fills more than the first probe window. Measured byte for byte against the reference ffprobe on 12 fixtures (11 served, 1 falls back) and 78 generated files
  (`gen.sh`, `mutate.py`, `compare.sh`; 58 served and identical, 20 left to ffprobe, none different).
- **Ogg files in the probe.** `.ogg`, `.oga`, `.ogv`, `.spx` and `.opus` input whose only logical
  stream is Vorbis, Opus (family 0 or 1 with a named layout), Ogg FLAC (`\x7fFLAC` framing, 16-bit `s16` or 24-bit `s32`,
  1–8 channels with `libavcodec/flac.c` layouts, `mime_codec_string` `"flac"`, `extradata_size` 34), Ogg Speex (`sample_fmt`
  `flt`, `bits_per_sample` 0, no `channel_layout`, `extradata_size` 80, optional stream `bit_rate` when positive,
  `speexdec.c` extradata checks), or Ogg Theora (`theora_header.rs` + `vp3.c` setup Huffman/quant validation, `extradata_size`
  6 + three Xiph headers, `chroma_location` `center`, `level` -99, `has_b_frames` 0, reduced frame rate in `5..101` fps).
  Comments are kept as stream tags (`VENDOR` string as `encoder` for Vorbis/Opus/Speex and format tags or vendor for Ogg FLAC
  per FFmpeg), and duration is the last granule in the final 65307 bytes (bad-CRC pages skipped) minus `start == 0`.
  **Falls back (reason in `SME_REPORT`):** legacy `fLaC` Ogg FLAC, Ogg FLAC depths other than 16/24 or unread metadata blocks,
  Speex extradata `speexdec.c` refuses (such as `frames_per_packet == 0`), Theora outside versions `3.1..3.4`, invalid `vp3.c`
  setup tables, or frame rate outside `5..101` fps (`tb_unreliable`), any second logical stream (such as Theora + Vorbis),
  **chained Ogg files** (a second or chained serial in the last pages: FFmpeg replaces streams only across matching codecs and
  mixes the first chain's time base with the tail chain's granule or omits duration past 65307 bytes), wrong checksums in the
  headers or first media page, media data sharing a page with headers, headers over 1 MiB, comments FFmpeg acts on, keys
  that merge, a start other than zero, or more than 8 Vorbis/FLAC channels. Measured byte for byte against reference ffprobe 8.1.3-2 on **73 files** (46 generated TAIL-07 variants across Ogg FLAC 12/12
  served, Ogg Speex 9/13 served + 4 fallbacks, Ogg Theora 9/11 served + 2 fallbacks, chained Ogg 10/10 fallbacks; plus 27
  committed Ogg fixtures in `crates/sme-media/tests/fixtures/ogg/`, 26 served + 1 chained fallback): **56 served and identical,
  17 left to ffprobe with a reason, 0 different** (alongside the original 105-file measurement, 88 served
  and identical, 17 fallbacks, 0 different); test `crates/sme-cli/tests/probe_ogg.rs`, fuzz target `ogg_probe`.
- **FLV files in the JSON probe.** Legacy `.flv` inputs with progressive H.264, AAC-LC, or constant-rate MP3. The probe
  takes codec parameters from the media tags, reads duration and rates from `onMetaData`, and uses the last timestamped tag
  when the script has no duration. The shared analysis applies FLV's 90-second limit for incomplete streams and the caller's
  `-analyzeduration` and `-probesize` when supplied. The file walk is bounded to 64 MiB and the AMF reader bounds script size,
  item count, and nesting. Truncated tags, invalid keyframe indexes, enhanced variants, codec changes, and analysis that
  stops before recording the needed fields delegate. Fuzz targets `flv_tag` and `flv_amf`.
- **Concat script input for transport recordings.** On Unix, `-f concat` accepts a named local `.concat` or `.ffconcat`
  script containing `file` and optional `duration` lines. A positive decimal duration in seconds sets the next file's
  start, and a duration on every entry supplies the script's total duration. The default `-safe 1` applies FFmpeg's
  portable relative-name rule after token decoding. `-safe 0` also allows literal local absolute paths and names with spaces. The
  native route opens only the named script and its supported transport entries. Plain local paths must have no `.` or `..`
  components. The JSON probe uses the first complete H.264 and 48 kHz AC-3 transport recording. The same tracks can be
  copied to TS HLS. Other protocols, directives, stream layouts, overlapping remux timestamps, and seeks delegate. The
  script is bounded to 256 KiB and 128 entries. Remux preflight retains up to 128 MiB of sample data and 262,144 packets.
- **IVF files in the probe.** `.ivf` input (and loopback HTTP input starting `DKIF`): VP8, VP9 and AV1 whose header frame count is the
  number of frames in the file (nothing after the last frame), whose timestamps run 0, 1, 2, ... and whose frame rate (the reduced time base's
  reciprocal, `r_frame_rate`) is 5 or more (slower ones make ffprobe set an average frame rate too). Fields as `ivf_read_header` and the first frame give them:
  `duration_ts` and `nb_frames` the header's count, `start_time` 0, `avg_frame_rate` 0/0, `probe_score` 98, the time base reduced. **VP8**
  (`vp8_frame_header.rs`): profile as a number, `yuv420p`, level -99, `progressive`, the header's size (which the key frame must state), codec string `vp8`.
  **VP9** (`vp9_header.rs`): `Profile N`, the pixel format of the key frame's depth and subsampling, `color_range`, `color_space` as `video_signal::vp9`
  gives them, level -99, the codec string `vp09.PP.LL.BB` with the level from the size (`vpcc::vp9_level`). **AV1**: the sequence header OBU of the first
  temporal unit (`av1_config.rs`, now also its maximum frame size and the first operating point's idc): profile and level, pixel format, colours
  (`video_signal::av1`), `1:1` sample aspect ratio, the codec string, `extradata_size` the OBU's length. **Falls back (reason in `SME_REPORT`):** another
  fourcc, a header count or size that disagrees with the file (the VP8 key frame, the VP9 frame or the AV1 sequence header states the size), other
  timestamps, a first frame that is not a key frame, VP9 in 4:4:0 or RGB, an AV1 stream with scalability layers, a slow time base, bytes after the last frame.
  Measured byte for byte on 318 files (69 generated, 180 patched, cut or extended, 20 time bases, the 49 committed fixtures): 151 served and identical, 167 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/ivf/`, test
  `crates/sme-cli/tests/probe_ivf.rs`, fuzz target `ivf_probe`.
- **TTA files in the probe.** `.tta` input (and loopback HTTP input starting `TTA1`): version 1 headers (`tta_header.rs`) with the header
  CRC and the seek table CRC right (ffprobe checks both and refuses the file otherwise), the whole seek table and every frame inside the file. Fields as
  `tta_read_header` and the TTA decoder make them: `duration_ts` the total sample count, `start_time` 0, `extradata_size` 22, `sample_fmt` by
  `(bits + 7) / 8` (`u8`, `s16`, `s32`), `bits_per_raw_sample` the stated bits, the layout by channel count from the decoder (2 `stereo`, 3 `2.1`,
  4 `quad`, 6 `5.1`, 7 `6.1(back)`, 8 `7.1(wide-side)`; 1, 5 and 9 to 16 none), no stream bit rate, `probe_score` 80, `format_long_name`
  `TTA (True Audio)`. Tags: the APEv2 tag at the end (`apetag::read_tail_tags`, shared with WavPack). **Falls back (reason in `SME_REPORT`):** version 2
  (encrypted) and others, a wrong header or table CRC, more than 16 channels, a rate over 8388607 Hz, a depth the decoder refuses (over 24 bits),
  a cut table or frames that run past the end of the file, an ID3v1 tag, an APE tag FFmpeg refuses or with a cover or an empty or non-UTF-8 value.
  Measured byte for byte on 155 files (30 generated, 67 patched, cut or tagged, the 58 committed fixtures): 111 served and identical, 44 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/tta/`, test
  `crates/sme-cli/tests/probe_tta.rs`, fuzz target `tta_probe`.
- **CRI ADX files in the probe.** `.adx` input with the magic `0x8000` and the `(c)CRI` string at the header offset
  (`adx_header.rs`, `adx_probe.rs`, `adx_probe::is_adx` in `detect`): one or two channels, `adpcm_adx` (`CodecId::AdpcmAdx`, long name
  `SEGA CRI ADX ADPCM`), no `channel_layout` (ffprobe prints none), `bits_per_sample` 0, `extradata_size` the header size (36), `sample_fmt`
  `s16p`, a start time of 0. The stream has 32 samples per packet: the duration is the packet count (`ceil(audio / (18 * channels))`) times
  32 samples; the bit rate is the header port's. **Falls back (reason in `SME_REPORT`):** an audio size that is not a whole number of packets
  (cut or extended by one byte; a stereo file's one trailing channel block is served, as the reference counts it), more than two channels.
  Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1): 17 variants, 14 served
  and identical, 3 left to ffprobe, none different (the reference's ADX encoder refuses three channels, so no three-channel file was made); fixtures
  `crates/sme-media/tests/fixtures/adx/h288_*`, test `crates/sme-cli/tests/probe_adx.rs`, fuzz target `adx_probe`.
- **Raw AC-3 and E-AC-3 files in the probe (TS-01), the first format through the stream analysis core.** `.ac3`, `.eac3`
  and `.ec3` input that starts with seven AC-3 or E-AC-3 frames in a row, each passing its CRC (`ac3_raw_probe::is_raw_ac3` in
  `detect`, the reference's score 51). The probe runs `avformat_find_stream_info`'s loop (`crates/sme-media/src/analysis/`):
  one audio stream, time base 1/90000, start 0, packets without timestamps, so it stops after 50 frames (`max_ts_probe`) or
  at the end of a shorter file; the duration comes from the bit rate (file size × 8 / bit rate, `estimate_timings_from_bit_rate`)
  and the format bit rate from file size and duration (`update_stream_timings`). `ac3`/`eac3`, `fltp`, `ac-3`/`ec-3`, the
  layout from the first frame. **Falls back (reason in `SME_REPORT`):** fewer than seven frames or anything before the first
  sync word (the reference scores those lower), a bit rate, rate, layout or codec that changes within the 50 analysed frames
  (or in the next header; E-AC-3 at 44.1 kHz, whose frame sizes vary, is such a case), E-AC-3 dependent or extra substreams,
  layouts without an ffprobe name. Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-2): 22 variants (rates 32/44.1/48 kHz, mono to 5.1, 0.5 s to 30 s, a cut last frame, trailing
  bytes, two-frame files), 18 served and identical (10 AC-3, 8 E-AC-3), 4 left to ffprobe, none different; 13 fixtures in
  `crates/sme-cli/tests/probe_raw_ac3.rs`; fuzz targets `analysis_loop` and `ac3_raw_probe`. Bytes read (strace on the input):
  18,131 / 39,635 / 25,299 against the reference's 65,536 / 196,608 / 98,304 on 20 s, 30 s and 10 s files.
- **Raw ADTS AAC-LC and DTS core files in the probe (TS-02).** `.aac` and `.dts` use the shared stream-analysis loop,
  which reads up to 50 header-delimited packets and estimates duration from file size and stream bit rate. ADTS uses
  the parser's signed integer running mean, a 1/28224000 time base, and no start time. Canonical big-endian constant-rate
  DTS core uses the core header bit rate, a 1/90000 time base, and a zero start. Both model score 51. Leading ID3v2,
  ADTS with an ID3v1 or APE footer, parameter changes during analysis, unrecognized AAC layouts or profiles, unmodeled
  DTS layouts or encodings including DTS-HD, and cuts that disrupt analysis fall back. The measured ADTS tail cut
  after analysis served using the shortened file size. Against jellyfin-ffmpeg 8.1.3-2, 14
  ADTS inputs in two JSON forms gave 18 identical and 10 matching fallbacks. Fourteen DTS inputs in the two forms gave
  16 identical and 12 matching fallbacks. Both families had 0 differences, with generated files over 30 s.
- **Xilam DERF files in the probe.** `DERF` at 0 and a channel count of 1 or 2 at 4 (`derf_header.rs`, `derf_probe.rs`,
  `derf_header::probe_score` in `detect`): `derf_dpcm` (`CodecId::DerfDpcm`, long name `DPCM Xilam DERF`), `s16`, `bits_per_sample` 8,
  `channel_layout` `mono` or `stereo`, 22050 Hz, `bit_rate` 22050 times 8 times the channels, no start time (ffprobe prints none). The reader
  sets the duration itself: the declared data size divided by the channel count, in ticks of `1/22050` (the file size does not count, so cut
  and extended files keep the declared duration). **Falls back (reason in `SME_REPORT`):** a data size of zero (ffprobe prints no duration),
  a channel count other than 1 or 2. The reference has no DERF muxer and no DERF encoder, so the files are hand-built;
  measured byte for byte against the reference: 10 files, 8 served and identical, 2 left to ffprobe, none different; fixtures
  `crates/sme-media/tests/fixtures/derf/`, test `crates/sme-cli/tests/probe_derf.rs`, fuzz target `derf_probe`.
- **Konami PS2 SVAG files in the probe.** `Svag` at 0 (`svag_header.rs`, `svag_probe.rs`, `svag_header::probe_score` in
  `detect`): one or two channels, `adpcm_psx` (`CodecId::AdpcmPsx`, long name `ADPCM Playstation`), `s16p`, `bits_per_sample` 0, no
  `channel_layout` and no stream bit rate (ffprobe prints neither), no start time. The reader sets the duration itself: the declared data size
  over 16 bytes per channel (integer division), times 28 samples, in ticks of `1/rate` (the file size does not count, so cut and extended files
  keep the declared duration). **Falls back (reason in `SME_REPORT`):** more than two channels (the reference's layouts for 3 to 8 channels
  are not measured here), a data size under one block per channel, and the three shapes the reference refuses (channel count 9, block align 0,
  sample rate 0). The reference has no SVAG muxer and no SVAG encoder, so the files are hand-built; measured byte for
  byte against the reference: 15 files, 9 served and identical, 6 left to ffprobe, none different; fixtures
  `crates/sme-media/tests/fixtures/svag/`, test `crates/sme-cli/tests/probe_svag.rs`, fuzz target `svag_probe`.
- **Sierra SOL files in the probe.** The magic `0x0B8D`, `0x0C0D` or `0x0C8D` and `SOL\0` at 2 (`sol_header.rs`,
  `sol_probe.rs`, `sol_header::probe_score` in `detect`): `pcm_u8` or `pcm_s16le` (the type byte without the DPCM bit), mono or stereo as the
  header says (the magic `0x0B8D` is always mono), `bits_per_sample` 8 or 16, `sample_fmt` `u8` or `s16`, `channel_layout` `mono` or `stereo`,
  the header's rate, the bit rate `rate * channels * bits`, no start time. The duration is the data bytes after the header (after the padding
  byte for the two other magics) over the frame size, rounded to the nearest whole frame (halves up; a partial frame counts its fraction). **Falls back (reason in `SME_REPORT`):** the `sol_dpcm`
  codec (type bit 1): the reference prints no duration or bit rate for it, so it is not served here. The reference has no SOL muxer and no SOL
  encoder, so the files are hand-built: every magic with every PCM type byte (3 x 4), a rate variant, a cut and an
  extended file; measured byte for byte against the reference: 28 files, 15 served and identical, 13 left to ffprobe (DPCM), none
  different; fixtures `crates/sme-media/tests/fixtures/sol/`, test `crates/sme-cli/tests/probe_sol.rs`, fuzz target `sol_probe`.
- **NIST SPHERE files in the probe.** `NIST_1A` and a newline at 0 (`nist_header.rs`, `nist_probe.rs`, `nist_header::probe_score`
  in `detect`, score 100): PCM at 8, 16, 24 or 32 bits (`pcm_s8`, `pcm_s16le`/`be`, `pcm_s24le`/`be`, `pcm_s32le`/`be`), `pcm_alaw` and `pcm_mulaw`,
  any channel count, the header's rate (1 Hz and 384 kHz measured). `sample_fmt` `u8`, `s16` or `s32`; `bits_per_raw_sample` only for 24 and 32 bits;
  `channel_layout` `unknown` (no field); the bit rate `rate * channels * bits`; `format_name` `nistsphere`, no start time. The duration is the data
  bytes after the header over the block align, rounded to the nearest whole frame (halves up). The other header keys are format tags, in file order
  (the reference's `av_dict_set` with `AV_DICT_APPEND`: a repeated key, a quoted value, a line that is not three tokens, a token over 31 bytes
  fall back). **Falls back (reason in `SME_REPORT`):** a `sample_count` key (the reference takes the duration from it), no data after the header,
  a sample size the codec does not take (`sample_sig_bits` 12 with 16-bit samples), a rate of zero, a header the reader refuses (a size outside
  1 MiB, no `end_head`, channel count 0). The reference has no NIST muxer, so the files are hand-built (run by `gen.sh`):
  37 variants (every remainder for 2, 3, 4 and 6 bytes per frame, 8 to 32 bits, A-law, μ-law, big-endian, rates 1 and 384 kHz, six channels,
  files of 1.1 and 2 MB, a header size of 4 GiB, a cut header, the metadata cases); measured byte for byte 
  against the reference: 37 identical, 0 different, 26 served and 11 left to ffprobe; fixtures
  `crates/sme-media/tests/fixtures/nist/`, goldens `corpus/golden/fixtures-ffprobe/*.nist.json`, test `crates/sme-cli/tests/probe_nist.rs`, fuzz target `nist_probe`.
- **Ensoniq Paris EPAF files in the probe.** `.paf`/`.fap` input with `fap ` (little-endian) or ` paf`
  (big-endian) at 0 (`epaf_header.rs`, `epaf_probe.rs`, `epaf_header::probe_score` in `detect`, score 75): PCM at 8 or 16 bits
  (`pcm_s8`, `pcm_s16le`, `pcm_s16be`), any channel count (1 to 512), the header's rate (1 Hz and 384 kHz measured). `sample_fmt`
  `s16` or `u8`; `channel_layout` unset; the bit rate `rate * channels * bits`; `format_name` `epaf`, format long name
  `Ensoniq Paris Audio File`, no start time. The duration is the data bytes after the 2048-byte header over the block align,
  rounded to the nearest whole frame (halves up). **Falls back (reason in `SME_REPORT`):** no data after the header, a duration
  under a microsecond, codec 1 (24-bit Paris PCM, unsupported), a rate of zero, and headers the reader refuses. The reference has no
  EPAF muxer (`ffmpeg -hide_banner -muxers | grep -i epaf` prints nothing), so the files are hand-built (run by `gen.sh`): 36 variants (8-bit and 16-bit PCM, both byte orders, .paf and .fap extensions, rates 1 Hz and 384 kHz, 6 channels,
  partial frames with remainders for 1, 2, 4 and 12-byte frames, a file of 2.2 MB, no data, cut headers, invalid zero word and byte order,
  codecs 1 and 7, rate 0, channels 0 and 513); measured byte for byte against the reference: 36 identical,
  0 different, 23 served and 13 left to ffprobe; fixtures `crates/sme-media/tests/fixtures/epaf/`,
  goldens `corpus/golden/fixtures-ffprobe/*.epaf.json`, test `crates/sme-cli/tests/probe_epaf.rs`, fuzz target `epaf_probe`.
- **PVF files in the probe.** `PVF1\n` at 0 (`pvf_header.rs`, `pvf_probe.rs`, `pvf_header::probe_score`
  in `detect`, score 100): big-endian signed PCM at 8, 16, 24 or 32 bits (`pcm_s8`, `pcm_s16be`, `pcm_s24be`, `pcm_s32be`),
  mono, stereo or multi-channel up to 512, any rate > 0 (1 Hz and 384 kHz measured). `sample_fmt` `u8`, `s16` or `s32`;
  `bits_per_raw_sample` only for 24 and 32 bits; `channel_layout` `unknown` (no field); the bit rate `rate * channels * bits`;
  `format_name` `pvf`, no start time. The duration is the data bytes after the header line over the block align, rounded to the nearest
  whole frame (halves up). **Falls back (reason in `SME_REPORT`):** no data after the header, non-standard sample sizes (12, 20, 64-bit),
  a rate of zero, a duration under a microsecond, a header line without three numbers or exceeding the scan buffer. The reference has no
  PVF muxer, so the files are hand-built (run by `gen.sh`): 36 variants (every remainder for 2, 3, 4 and 12 bytes
  per frame, 8 to 32 bits, rates 1 Hz and 384 kHz, 6 channels, file of 2.1 MB, CRLF/CR terminators, cut headers, invalid magic);
  measured byte for byte against the reference: 36 identical, 0 different, 24 served and 12 left to ffprobe; fixtures `crates/sme-media/tests/fixtures/pvf/`, goldens `corpus/golden/fixtures-ffprobe/*.pvf.json`,
  test `crates/sme-cli/tests/probe_pvf.rs`, fuzz target `pvf_probe`.
- **Sony PS3 MSF files in the probe.** `MSF\0` at 0 (`msf_header.rs`, `msf_probe.rs`, `msf_header::probe_score`
  in `detect`, score 66 or 20): 16-bit PCM (`pcm_s16be`, `pcm_s16le`), PSX ADPCM (`adpcm_psx`), ATRAC3 (`atrac3`, codecs 4, 5, 6 with
  14 bytes extradata), or MP3 (`mp3`, codec 7), mono, stereo or multi-channel up to 512 (ATRAC3 up to 31), any sample rate > 0.
  `sample_fmt` `s16`, `s16p` or `fltp`; `bits_per_sample` 16 for PCM, 0 for the others; `channel_layout` `None` (unset) for PCM, ADPCM
  and ATRAC3, `stereo`/`mono` for MP3; stream bit rate for PCM and MP3, absent for ADPCM and ATRAC3; `format_name` `msf`, no start time.
  Duration is computed from the header's size field (PCM `size / (2 * channels)`, ADPCM `(size / (16 * channels)) * 28`, ATRAC3
  `framecount * 1024`, MP3 576 or 1152 ticks); format duration held in microseconds. **Falls back (reason in `SME_REPORT`):**
  ATRAC3 joint stereo (codec 4) with fewer than 2 channels, MP3 without a valid audio frame or with rate/channel mismatch, unknown codecs,
  a rate or channels of zero, header < 20 bytes. The reference has no MSF muxer, so the files are hand-built (run by `gen.sh`): 40 variants (PCM BE/LE, ADPCM PSX, ATRAC3 codecs 4/5/6, MP3 stereo/mono, half-microsecond rounding, size 0, small sizes,
  short 20-byte files, huge size headers, rates up to 192 kHz and 3 MHz, invalid joint stereo, unknown codecs, bad channels/rate);
  measured byte for byte against the reference: 40 identical, 0 different, 30 served and 10 left to ffprobe; fixtures `crates/sme-media/tests/fixtures/msf/`, goldens `corpus/golden/fixtures-ffprobe/*.msf.json`,
  test `crates/sme-cli/tests/probe_msf.rs`, fuzz target `msf_probe`.
- **DSD Stream File (DSF) files in the probe.** `DSD ` at 0 (`dsf_header.rs`, `dsf_probe.rs`, `dsf_header::probe`
  in `detect`): DSD least-significant-bit-first planar (`dsd_lsbf_planar`, format 1) or most-significant-bit-first planar
  (`dsd_msbf_planar`, format 8), 1 to 6 channels (`mono`, `stereo`, `3.0`, `quad`, `4.0`, `5.0`, `5.1`), sample rates matching standard
  DSD multipliers (e.g. 2822400, 5644800, etc.), `sample_fmt` `fltp`, `bits_per_sample` 8, `codec_tag` 0; format name `dsf`, format long name
  `DSD Stream File (DSF)`, no start time. Duration is estimated from file size minus 92 bytes header and bit rate (`channels * 8 * sample_rate`),
  format duration held in microseconds. **Falls back (reason in `SME_REPORT`):** files with 0 data bytes (<= 92 bytes), non-zero ID3 metadata
  tag offset with content, cut headers (< 92 bytes), chunk size mismatches, invalid channel count (< 1 or > 6), invalid channel type (< 1 or > 7),
  sample rate 0, or unsupported bit order. The reference has no DSF muxer, so the files are hand-built (run by `gen.sh`):
  47 variants (LSBF/MSBF, mono to 5.1 surround layouts, various sample rates and block sizes, empty data, cut headers, non-empty ID3 tags,
  empty ID3 tags, out-of-bounds ID3 offsets, corrupted headers, invalid channel counts, half-microsecond rounding); measured byte for byte  against the reference: 47 identical, 0 different, 32 served and 15 left to ffprobe;
  fixtures `crates/sme-media/tests/fixtures/dsf/`, goldens `corpus/golden/fixtures-ffprobe/*.dsf.json`, test `crates/sme-cli/tests/probe_dsf.rs`,
  fuzz target `dsf_probe`.
- **Microsoft xWMA files in the probe.** `RIFF` and `XWMA` at 8 (`xwma_header.rs`, `xwma_probe.rs`,
  `xwma_header::probe_score` in `detect`): WMA version 2 (`wmav2`, `Windows Media Audio 2`) or WMA Professional (`wmapro`,
  `Windows Media Audio 9 Professional`), `sample_fmt` `fltp`, `bits_per_sample` 0, `codec_tag` the format tag, no channel layout,
  format name `xwma`, format long name `Microsoft xWMA`, no start time. The duration is the last `dpds` entry or else the data size
  and the bit rate; the format duration is held in microseconds. **Served only:** 16-bit files with 1 or 2 channels (WMA v2, rates
  8000 to 48000 Hz) or 1, 2, 3, 6 or 8 channels (WMA Pro, rates 22050 to 192000 Hz), a non-zero block align, a byte rate other than
  0 or 0xFFFFFFFF and no codec extradata in the file. **Falls back (reason in `SME_REPORT`):** other codecs, bit counts, rates and
  channel counts, a `dpds` chunk that is empty, repeated or not a multiple of four, cut headers, and a file with no duration. The
  reference has no xWMA muxer, so the files are hand-built (30 variants and a
  sweep of 1215 sample-rate, block-align and channel combinations): measured byte for byte against the
  reference: 30 variants and 1215 sweep files, 0 different; fixtures
  `crates/sme-media/tests/fixtures/xwma/`, goldens `corpus/golden/fixtures-ffprobe/*.xwma.json`, test
  `crates/sme-cli/tests/probe_xwma.rs`, fuzz target `xwma_probe`.
- **QCP files in the probe.** `RIFF` and `QLCMfmt ` at 8 (`qcp_header.rs`, `qcp_probe.rs`, `qcp_header::probe_score`
  in `detect`, read past the 12-byte head): QCELP (13k), EVRC, SMV and 4GV, mono (`channel_layout` `mono`), sample rate as in the header,
  `bit_rate` as in the header, `time_base` 1/90000. The demuxer sets no duration: ffprobe estimates it from the file size less the 170-byte
  header and the bit rate (`av_rescale`, rounded to nearest), and the format bit rate from the file size. No start time. `sample_fmt` `flt`
  for QCELP and EVRC, none for SMV and 4GV. Format name `qcp`, long name `QCP`. The rate map is kept as unsigned bytes (the reader's
  `int16` takes `avio_r8`, so 0xFF is 255; fixed in the reader). **Falls back (reason in `SME_REPORT`):** a zero sample rate (ffprobe
  prints the decoder's 8000 Hz), a file shorter than the header, an unknown codec GUID, and a bad magic. A zero bit rate is served: the reference
  prints no duration and no bit rate for it (`bit_rate_unstated_is_exact` lists the four QCP codecs). The reference has no QCP muxer, so the files are hand-built (36 variants, 640 codec, rate, bit rate and packet size combinations): measured byte for byte against the reference:
  36 variants: 28 served, 8 left to ffprobe, 0 different; 640 sweep files: 640 served and identical; fixtures
  `crates/sme-media/tests/fixtures/qcp/`, goldens `corpus/golden/fixtures-ffprobe/*.qcp.json`, test `crates/sme-cli/tests/probe_qcp.rs`,
  fuzz target `qcp_probe`.
- **Musepack SV7 files in the probe.** `MP+` and version 0x07 or 0x17 at 0 (`mpc_header.rs`, `mpc_probe.rs`,
  `mpc_header::probe` in `detect`): stereo (`channel_layout` `stereo`), `musepack7`, long name `Musepack SV7`, `sample_fmt` `s16p`,
  `bits_per_sample` 0, `extradata_size` 16, the rate from the extradata (44100, 48000, 37800, 32000 Hz), `time_base` 1152/rate reduced,
  duration `duration_ts` = the declared frame count (`st->duration = fcount`), no stream bit rate, start time 0. Format name `mpc`, long name
  `Musepack`, format bit rate from the file size. The frame data is not read: the duration does not depend on it (declared counts above and
  below the data give the declared count). **Falls back (reason in `SME_REPORT`):** a frame count of zero or above 2^18 (the reference's
  seek-table allocation fails near 2^28), an APE footer or an ID3v1 tag at the end, a version other than 0x07 and 0x17, and a file shorter
  than the 24-byte header. The reference has no Musepack muxer, so the files are hand-built (24 variants, 160 rate, version, count and declared-count combinations): measured byte for byte against the reference:
  24 variants: 15 served, 9 left to ffprobe, 0 different; 160 sweep files: 160 served, 0 different; fixtures
  `crates/sme-media/tests/fixtures/mpc_probe/`, goldens `corpus/golden/fixtures-ffprobe/sv7_*.mpc.json`, test
  `crates/sme-cli/tests/probe_mpc.rs`, fuzz target `mpc_probe`.
- **Musepack SV8 files in the probe.** `MPCK` at 0 and a complete `SH` packet near the start (`mpc8_header.rs`,
  `mpc8_probe.rs`, `mpc8_header::probe` in `detect`, read past the 12-byte head): one or two channels, the rate from the high bits of the
  first extradata byte (44100, 48000, 37800, 32000 Hz), `musepack8`, long name `Musepack SV8`, `sample_fmt` `s16p`, `bits_per_sample` 0,
  `extradata_size` 2, `time_base` `1152 << 2 * shift` over the rate, reduced. Duration `duration_ts` = `samples / frame size` (integer
  division, the reader's `st->duration`); no stream bit rate; start time 0. Format name `mpc8`, long name `Musepack SV8`, format bit rate
  from the file size. Packets are not read. **Falls back (reason in `SME_REPORT`):** a file with fewer samples than one frame (duration 0),
  more than two channels, an APE footer, an SH header the port refuses (version other than 8, rate index 4 to 7), a missing `SH` or bad
  magic. The reference has no Musepack muxer, so the files are hand-built (24 variants,
  384 rate, shift, channel and sample-count combinations): measured byte for byte against the reference: 24 variants: 16 served, 8 left
  to ffprobe, 0 different; 384 sweep files: 288 served, 96 left to ffprobe, 0 different; fixtures
  `crates/sme-media/tests/fixtures/mpc8_probe/`, goldens `corpus/golden/fixtures-ffprobe/sv8_*.mpc.json`, test
  `crates/sme-cli/tests/probe_mpc8.rs`, fuzz target `mpc8_probe`.
- **Monkey's Audio (APE) files in the probe.** `MAC ` at 0 (`ape_header.rs`, `ape_probe.rs`, detected by the
  magic in `detect`): one or two channels, `ape` (`Monkey's Audio`), `codec_tag` `APE `, `sample_fmt` `u8p`, `s16p` or `s32p` for 8, 16 or 24
  bits, `bits_per_raw_sample` the coded bits, `bits_per_sample` 0, `extradata_size` 6, `nb_frames` the frame count, `time_base` 1/rate,
  duration `duration_ts` = the total samples from the frame count and the final frame (`ape_read_header`), no stream bit rate, start time 0.
  Format name `ape`, long name `Monkey's Audio`, format bit rate from the file size. The frame data is not read. **Falls back (reason in
  `SME_REPORT`):** an APE tag at the end, versions the port refuses (below 3800 or above 3990), a zero frame count, zero samples, channel
  counts above two, a rate of 0, and a header or seek table the port cannot read. The reference has no APE muxer, so the files are
  hand-built (24 variants, 900 compression, sample size, channel, rate, frame and
  version combinations): measured byte for byte against the reference: 24 variants: 17 served, 7 left to ffprobe, 0 different; 900
  sweep files: 900 served, 0 different; fixtures `crates/sme-media/tests/fixtures/ape_probe/`, goldens
  `corpus/golden/fixtures-ffprobe/*_3990_*.ape.json` and the others, test `crates/sme-cli/tests/probe_ape.rs`, fuzz target `ape_probe`.
- **TAK files in the probe.** `tBaK` at 0 (`tak_header.rs`, `tak_probe.rs`, `tak_header::probe_score` in `detect`):
  `tak` (`TAK (Tom's lossless Audio Kompressor)`), `sample_fmt` `u8p`, `s16p` or `s32p` for 8, 16 or 24 bits, `bits_per_raw_sample` the
  bits, `bits_per_sample` 0, the channels from the mask (named layouts only, e.g. `5.1`, `stereo`), `codec_tag` 0, `extradata_size` the
  STREAMINFO payload, `time_base` 1/rate, duration `duration_ts` = the samples in the STREAMINFO, no stream bit rate, start time 0. Format
  name `tak`, long name `raw TAK`, probe score 50, format bit rate from the file size. Frames are not read. **Falls back (reason in
  `SME_REPORT`):** a file without the tag (raw TAK), no STREAMINFO, bits other than 8, 16 or 24, an APE tag, a LAST_FRAME block, a block
  with a bad CRC, zero samples, and a channel mask that the probe's static layout names cannot hold (the reference prints a description,
  e.g. `2 channels (TBC+TBR)`). The reference has no TAK encoder: the files are the port's own fixtures (`crates/sme-media/tests/fixtures/tak/`,
  41 files with reference output from the B1 work): measured byte for byte against the reference: 27 served and identical, 14 fallback
  refusals, 0 different; goldens `corpus/golden/fixtures-ffprobe/tak_*.tak.json`, test `crates/sme-cli/tests/probe_tak.rs`,
  fuzz target `tak_probe`.
- **NTT TwinVQ (VQF) files in the probe.** `TWIN` at 0 (`vqf_header.rs`, `vqf_probe.rs`, `vqf_header::probe_score`
  in `detect`, read past the 12-byte head): one or two channels, `twinvq`, long name `VQF TwinVQ`, `sample_fmt` `fltp`, `bits_per_sample` 0,
  `channel_layout` `mono` or `stereo`, `extradata_size` 12, `time_base` as the reader's `block_size / sample_rate` reduced (e.g. 256/11025),
  bit rate kbit/s times 1000, start time 0. The reader sets no duration: ffprobe estimates it from the bytes after the `DATA` tag and the bit
  rate in time-base ticks (`av_rescale`, rounded to nearest). Format name `vqf`, long name `Nippon Telegraph and Telephone Corporation (NTT)
  TwinVQ`; the tags follow `vqf_metadata_conv` (`NAME` becomes `title`, ...) and `DSIZ` is the `size` tag. **Falls back (reason in
  `SME_REPORT`):** more than two channels (the reference's decoder refuses), a header the port refuses (rate flag outside 8 to 44, bit rate
  per channel outside 8 to 48, unlisted modes, no `COMM`), and a file with no frames after the header. The reference has no VQF muxer, so
  the files are hand-built (30 variants, 324 rate, channel, bit rate, length and cut
  combinations): measured byte for byte against the reference: 30 variants: 21 served, 9 left to ffprobe, 0 different; 324 sweep
  files: 281 served, 43 left to ffprobe, 0 different; fixtures `crates/sme-media/tests/fixtures/vqf/`, goldens
  `corpus/golden/fixtures-ffprobe/*.vqf.json`, test `crates/sme-cli/tests/probe_vqf.rs`, fuzz target `vqf_probe`.
- **Yamaha SMAF files in the probe.** `.mmf` input with `MMMD` and `CNTI` at 8 (`mmf_header.rs`, `mmf_probe.rs`,
  `mmf_header::probe_score` in `detect`): the five rates (4000 to 44100 Hz), mono or stereo, `adpcm_yamaha` (`CodecId::AdpcmYamaha`,
  long name `ADPCM Yamaha`), `s16`, `bits_per_sample` 4, `channel_layout` `mono` or `stereo`, no start time (ffprobe prints none). The
  reader sets no duration: ffprobe estimates it from the file size, so the duration is the bytes after the `Awa` body start times two
  samples per byte (cut and extended files follow the file size). The bit rate is the rate times four. **Falls back (reason in
  `SME_REPORT`):** a file with no data after the header, a header over 64 KiB, a MIDI-like track. Measured byte for byte with the
  reference (jellyfin-ffmpeg 8.1.3-1): 16 files, 15 served and identical, 1 left to ffprobe
  (header only), none different; fixtures `crates/sme-media/tests/fixtures/mmf/`, test `crates/sme-cli/tests/probe_mmf.rs`, fuzz target
  `mmf_probe`.
- **CRYO APC files in the probe.** `CRYO_APC` at 0 (`apc_header.rs`, `apc_probe.rs`, `apc_header::probe_score`
  in `detect`): mono or stereo (the flag word non-zero), `adpcm_ima_apc` (`CodecId::AdpcmImaApc`, long name `ADPCM IMA CRYO APC`), `s16`,
  `bits_per_sample` 4, `extradata_size` 8, `channel_layout` `mono` or `stereo`, no start time (ffprobe prints none), time base `1/90000`.
  The reader sets no duration: ffprobe estimates it from the file size, so the duration is the bytes after the 32-byte header times 8 over
  the bit rate, in ticks of `1/90000` rounded to the nearest. **Falls back (reason in `SME_REPORT`):** a file with no audio after the
  header, a sample rate of zero or below. The reference has no APC muxer and no APC encoder, so the files are hand-built; measured byte for byte against the reference: 13 files, 12 served and identical, 1 left to ffprobe
  (no audio), none different; fixtures `crates/sme-media/tests/fixtures/apc/`, test `crates/sme-cli/tests/probe_apc.rs`, fuzz target `apc_probe`.
- **Maxis XA files in the probe.** `.xa` input with `XA\0\0`, `XAI\0` or `XAJ\0` at 0 (`xa_header.rs`, `xa_probe.rs`,
  `detect` by tag): 1 or 2 channels at 1 to 192000 Hz, bits per sample 4 to 32, `adpcm_ea_maxis_xa` (`CodecId::AdpcmEaMaxisXa`,
  long name `ADPCM Electronic Arts Maxis CDROM XA`), `s16`, `bits_per_sample` 0 (compressed ADPCM), no channel layout, format `start_time`
  `0.000000` and stream `start_pts` 0. The reader sets the duration from the data bytes after the 24-byte header and the bit rate
  (`15 * channels * 8 * rate / 28`) using `av_rescale(data_bytes, 8 * rate, bit_rate)`, in microseconds rounded half-up. **Falls back
  (reason in `SME_REPORT`):** no audio after the header, channels outside 1 or 2 (the reference decoder refuses >2 channels), rate above
  192000 or 0, bits outside 4 to 32, truncated header, duration under a microsecond. The reference has no XA muxer, so files are
  hand-built; measured byte for byte against the reference: 32 variants, 16 served
  and identical, 16 left to ffprobe, 0 different; fixtures `crates/sme-media/tests/fixtures/xa/`, goldens
  `corpus/golden/fixtures-ffprobe/xa_*.xa.json`, test `crates/sme-cli/tests/probe_xa.rs`, fuzz target `xa_probe`.
- **GameCube RSD files in the probe.** `.rsd` input with `RSD` and version 2 to 6 at 0 (`rsd_header.rs`, `rsd_probe.rs`,
  `detect` by `rsd_header::probe_score`): 1 to 256 channels, `pcm_s16le`, `pcm_s16be`, `adpcm_thp`, `adpcm_thp_le`, `adpcm_psx`, `adpcm_ima_rad`,
  and `adpcm_ima_wav` (`CodecId::{PcmS16le, PcmS16be, AdpcmThp, AdpcmThpLe, AdpcmPsx, AdpcmImaRad, AdpcmImaWav}`), `bits_per_sample` 16 (PCM), 4 (IMA WAV),
  0 (ADPCM), extradata `32 * channels` (THP) or 32 (THP LE), no channel layout, format `start_time` omitted. The duration is computed from data bytes
  after the header data offset: PCM `data_bytes / (2 * channels)`, THP `(data_bytes / (8 * channels)) * 14`, THP_LE `(data_bytes * 14) / (8 * channels)`,
  PSX `(data_bytes / (16 * channels)) * 28`, IMA RAD `(data_bytes / (20 * channels)) * 32`, IMA WAV `(data_bytes / (36 * channels)) * 65`, format
  duration in microseconds rounded half-up. **Falls back (reason in `SME_REPORT`):** `xma2` (decoder fails on open in reference ffprobe), `ogg`
  (unsupported in reference), files shorter than the data offset, data size exceeding `INT_MAX`, channel count 0 or rate 0, and invalid tags. The reference
  has no RSD muxer (`ffmpeg -hide_banner -muxers | grep -i rsd` prints nothing), so files are hand-built; measured byte for byte
   against the reference: 41 variants, 30 served and identical, 11 left to ffprobe, 0 different; fixtures
  `crates/sme-media/tests/fixtures/rsd/`, goldens `corpus/golden/fixtures-ffprobe/*.rsd.json`, test `crates/sme-cli/tests/probe_rsd.rs`, fuzz target `rsd_probe`.
- **LEGO Racers ALP files in the probe.** `.tun` and `.pcm` input with the magic `ALP ` and the `ADPCM` name
  (`alp_header.rs`, `alp_probe.rs`, `detect` by the magic): one or two channels at 1 to 44100 Hz, `adpcm_ima_alp` (new
  `CodecId::AdpcmImaAlp`, long name as ffprobe), `channel_layout` `mono` or `stereo`, `bits_per_sample` 4, `sample_fmt` `s16`, no start
  time (ffprobe prints none for ALP, on the stream or the format). The reader sets no duration: the stream's duration is the audio size
  times 2 over the channels, in samples at `1/rate`. **Falls back (reason in `SME_REPORT`):** a file with no audio after the header, a rate
  above 44100 or 0, more than two channels. Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1,): 16 variants, 15 served and identical, 1 left to ffprobe (header only), none different (the reference muxer
  refuses 48 kHz, so no such file was made); fixtures `crates/sme-media/tests/fixtures/alp/h289_*`, test `crates/sme-cli/tests/probe_alp.rs`,
  fuzz target `alp_probe`.
- **codec2 files in the probe.** `.c2` input with the magic `C0 DE C2`, major version 0 and minor version 8 or later
  (`codec2_header.rs`, `codec2_probe.rs`, `codec2_header::probe_score` in `detect`): every mode 0 to 8, `codec2` (`CodecId::Codec2`, long name
  `codec2 (very low bitrate speech codec)`), mono, 8000 Hz, `sample_fmt` `s16`, `bits_per_sample` 0, `extradata_size` 4, no start time (ffprobe
  prints none). The duration is the audio bytes times the mode's frame size over its block align, rounded to the nearest sample (a partial last
  frame counts its fraction); the bit rate is the header port's. **Falls back (reason in `SME_REPORT`):** a file with no audio after the header,
  a major version other than 0, a minor version below 8 (ffprobe then names it by the `.c2` extension only). The reference has the codec2 muxer
  but no codec2 encoder, so the files are hand-built; measured byte for byte against the reference: 24 files,
  21 served and identical, 3 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/codec2/`, test
  `crates/sme-cli/tests/probe_codec2.rs`, fuzz target `codec2_probe`.
- **Ubisoft APM files in the probe.** `.apm` input with the tag `0x2000` and the `vs12` and `DATA` words (`apm_header.rs`,
  `apm_probe.rs`): one or two channels, `adpcm_ima_apm` (new `CodecId::AdpcmImaApm`, long name as ffprobe), `channel_layout` `mono` or `stereo`,
  `bits_per_sample` 4, `extradata_size` 28 (the decoder state), a start time of 0. The duration is the header port's `data_size * 2 / channels`.
  The format long name is `Ubisoft Rayman 2 APM`. **Falls back (reason in `SME_REPORT`):** a stored data size that is not exactly the rest of the
  file after the 100-byte header (cut or extended by one byte), more than two channels. Measured byte for byte against the reference (jellyfin-ffmpeg
  8.1.3-1): 12 files, 10 served and identical, 2 left to ffprobe, none different; fixtures
  `crates/sme-media/tests/fixtures/apm/h284_*`, test `crates/sme-cli/tests/probe_apm.rs`, fuzz target `apm_probe`.
- **Westwood AUD files in the probe.** `.aud` input with no signature at 0: the header fields and the chunk signature `0x0000DEAF` at 16
  (`wsaud_header.rs`, `wsaud_probe.rs`): codec `adpcm_ima_ws` (new `CodecId::AdpcmImaWs`, long name as ffprobe), one or two channels, `channel_layout`
  `mono` or `stereo`, `bits_per_sample` 4, `codec_tag` 0, no start time (as WAV). The duration is measured on the reference: the sum of the chunk
  uncompressed sizes over two, plus 16 samples per chunk, over the channel count (integer division). The format long name is `Westwood Studios audio`.
  **Falls back (reason in `SME_REPORT`):** SND1 (not measured), a file whose chunks do not end exactly at its end (cut, or a trailing byte), a chunk
  without the signature, more than 2^20 chunks. Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1, `-f wsaud` muxer,): 12 files, 10 served and identical, 2 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/wsaud/h283_*`,
  test `crates/sme-cli/tests/probe_wsaud.rs`, fuzz target `wsaud_probe`.
- **Creative Voice files in the probe.** `.voc` input with the `Creative Voice File` magic (`voc_header.rs`, `voc_probe.rs`):
  a first audio block of type 1, 8 (then 1) or 9, continuation blocks (type 2), the terminator exactly at the end; PCM `pcm_u8`, `pcm_s16le`,
  `pcm_alaw`, `pcm_mulaw` (existing `CodecId`s), 1 or 2 channels, `bits_per_sample` as the codec, `codec_tag` 0, no channel layout, a start time of 0.
  The duration is ffprobe's bit-rate estimate: `round((file size - 26) * 8 * rate / bit_rate)` with `bit_rate = rate * channels * bits` (VOC sets
  no duration; measured on the reference). **Falls back (reason in `SME_REPORT`):** ADPCM and other block types, a missing
  terminator, bytes after the terminator, a block that runs past the end, more than 2^20 blocks. Measured byte for byte against the reference
  (jellyfin-ffmpeg 8.1.3-1): 15 files, 12 served and identical (one of them one block only), 3 left to
  ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/voc/h277b_*`, test `crates/sme-cli/tests/probe_voc.rs`, fuzz target `voc_probe`.
- **IRCAM files in the probe.** `.sf` and `.ircam` input with the IRCAM magic in either byte order (`ircam_header.rs`,
  `ircam_probe.rs`): PCM (`pcm_s8`, `pcm_s16le/be`, `pcm_s24le/be`, `pcm_s32le/be`, `pcm_f32le/be`, `pcm_f64le/be`, `pcm_alaw`, `pcm_mulaw`), `codec_tag` 0,
  `bits_per_raw_sample` for 24 and 32-bit integer only, no start time (as WAV). The duration is the data size over the block align.
  **Falls back (reason in `SME_REPORT`):** sample data that is not a whole number of blocks (extended by one byte), other codecs, a header the probe
  does not detect. Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1): 19 files,
  18 served and identical (including 4 big-endian copies made by hand and one cut by two bytes), 1 left to ffprobe, none different; fixtures
  `crates/sme-media/tests/fixtures/ircam/h279_*`, test `crates/sme-cli/tests/probe_ircam.rs`, fuzz target `ircam_probe`.
- **KVAG files in the probe.** `.vag` input with the `KVAG` magic (`kvag_header.rs`, `kvag_probe.rs`): one or two channels,
  `adpcm_ima_ssi` (new `CodecId::AdpcmImaSsi`, long name as ffprobe), `channel_layout` `mono` or `stereo`, `codec_tag` 0, `bits_per_sample` 4, a start
  time of 0. The duration is the header port's `data_size * 2 / channels`. **Falls back (reason in `SME_REPORT`):** a stored data size that is not
  exactly the rest of the file (cut or extended by one byte). Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1,): 12 files, 10 served and identical, 2 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/kvag/h280_*`,
  test `crates/sme-cli/tests/probe_kvag.rs`, fuzz target `kvag_probe`.
- **AST files in the probe.** `.ast` input with the `STRM` magic (`ast_header.rs`, `ast_probe.rs`): codec tag 1, 16-bit planar
  big-endian PCM (new `CodecId::PcmS16bePlanar`, `pcm_s16be_planar`, `s16p`), 1 to 8 channels, `channel_layout` `stereo` or `4.0` (none for the
  others), the header's sample count as the duration, a start time of 0. **Falls back (reason in `SME_REPORT`):** the ADPCM tag (0) and other tags or
  depths. Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1): 14 files, 13 served
  and identical (including a cut and an extended file: ffprobe takes the duration from the header, not the file size), 1 left to ffprobe, none
  different; fixtures `crates/sme-media/tests/fixtures/ast/h282_*`, test `crates/sme-cli/tests/probe_ast.rs`, fuzz target `ast_probe`.
- **Sun AU files in the probe.** `.au` and `.snd` input with the `.snd` magic (`au_header.rs`, `au_probe.rs`): the PCM
  encodings 1 (µ-law), 2 (8-bit), 3 (16-bit), 4 (24-bit), 5 (32-bit), 6 (32-bit float), 7 (64-bit float) and 27 (A-law); `codec_tag` is the
  encoding number, `bits_per_raw_sample` only for 24 and 32-bit; the annotation's `title`, `artist`, `album`, `track` and `genre` become format
  tags. **Falls back (reason in `SME_REPORT`):** the ADPCM encodings (23 to 26 and `726 `), an unknown data size (`0xFFFFFFFF`), a data size that
  does not end at the end of the file (cut or trailing bytes), a size that is not a whole number of blocks, a negative size, an annotation over 64 KiB.
  Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1): 20 files, 15 served and
  identical, 5 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/au/`, test `crates/sme-cli/tests/probe_au.rs`, fuzz target `au_probe`.
- **Sony Wave64 files in the probe.** `.w64` input (and loopback HTTP input starting with the `riff` GUID): the `fmt ` chunk of
  PCM (`pcm_u8`, `pcm_s16le`, `pcm_s24le`, `pcm_s32le`, `pcm_f32le`, `pcm_f64le` through `wav_probe::pcm`), its channel layout from the extensible mask,
  `codec_tag` the sub-format's tag for an extensible `fmt ` (1 for PCM), `bits_per_raw_sample` for 24 and 32-bit integer only, no start time (as WAV).
  The sample count is the data size over the block align, rounded to the nearest block (measured on the reference, both a partial block up and down).
  **Falls back (reason in `SME_REPORT`):** A-law and µ-law, any `fact` chunk (the float files), a `summarylist` chunk (its text tags are not read),
  a data chunk that does not end at the end of the file, extra format bytes, a block align or depth FFmpeg treats specially, a header over 64 KiB.
  Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1): 24 files, 17 served and identical,
  7 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/w64/`, test `crates/sme-cli/tests/probe_w64.rs`, fuzz target `w64_probe`.
- **SoX native files in the probe.** `.sox` input with the `.SoX` or `XoS.` magic (`sox_header.rs`, `sox_probe.rs`): 32-bit
  PCM in either byte order (`pcm_s32le`, `pcm_s32be`, the muxer's two codecs), `bits_per_raw_sample` 32, `codec_tag` 0, the comment as the `comment`
  format tag (UTF-8 only), no start time (as WAV). The duration is the data size over the block align, the header's sample count is not used.
  **Falls back (reason in `SME_REPORT`):** sample data that is not a whole number of 8-byte blocks (cut or extended by one byte), a comment that is not
  UTF-8, other codecs, a header over 64 KiB. Measured byte for byte against the reference (jellyfin-ffmpeg 8.1.3-1):
  14 files, 11 served and identical (one extended by a whole block), 3 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/sox/h278_*`,
  test `crates/sme-cli/tests/probe_sox.rs`, fuzz target `sox_probe`.
- **WavPack files in the probe.** `.wv` input (and loopback HTTP input starting `wvpk`): the first block with samples gives the
  stream (`wv_read_block_header` in `wavpack_header.rs`): the rate from the flags' table or the rate sub-block (id 0x27) for custom rates, the
  depth from the flags (8, 16, 24 or 32 bits, `bits_per_raw_sample`), mono or stereo from the flags and the channel mask from the channel
  sub-block (id 0xD) of a multichannel file (the layout is that of `channel_layout::named`); sample format as the decoder sets it (`fltp` for
  float, `s16p` up to 16 bits, `s32p` above); duration the total sample count of the header, `start_time` 0, `extradata_size` 2, no stream bit
  rate, `probe_score` 100. Tags: the APEv2 tag at the end (`apetag.rs`, wired here for the first time; text items in file order, a repeated key
  replaces the first), none if there is no tag. **Falls back (reason in `SME_REPORT`):** DSD, an unknown or zero total, a version outside
  0x402 to 0x410, a block header FFmpeg refuses, a block that runs past the end of the file, a multichannel file cut inside its first frame (its final block is not in the
  file: the decoder never gets a whole frame and ffprobe prints no sample format), a first block whose sub-blocks do not fit its
  flags (the decoder would refuse it and ffprobe print no sample format), a mask that names no layout, an ID3v1 tag (FFmpeg reads it when
  there is no APE tag), an APE tag FFmpeg refuses or with a binary item (cover art becomes a stream) or an empty or non-UTF-8 value.
  **Only the first block is checked:** a later block that disagrees with the first (FFmpeg then fails the packet) is not seen. Measured byte
  for byte on 135 files (50 generated, 54 patched, cut or tagged (14 of them cut multichannel copies, plus 22 more cut copies of 5.1 and 7.1 files), the 32 committed fixtures):
  88 served and identical, 47 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/wavpack/`, test
  `crates/sme-cli/tests/probe_wavpack.rs`, fuzz target `wavpack_probe`.
- **WAV files with PCM and RIFF INFO tags in the probe.** `.wav` input (and loopback HTTP input starting `RIFF....WAVE`):
  one `fmt ` with 8, 16, 24 or 32-bit integer PCM or 32 or 64-bit float (plain or extensible), one `data` inside the file, and `LIST INFO` lists
  before or after the data; chunks FFmpeg skips (`JUNK`, `fact`, `PEAK`, unknown ones, other `LIST` types) are skipped. Fields as `wavdec.c` and
  `riffdec.c` make them: `bit_rate` of the stream is the format's byte rate times 8, the duration `data size * 8 / (channels * codec bits)`,
  `channel_layout` only from an extensible mask that counts the stream's channels and names a layout, `bits_per_raw_sample` for 24 and 32-bit
  integer; `probe_score` 99; **no `start_time`** (stream and format print none; the model gained `Container::has_start_time`). INFO codes
  become `artist`, `comment`, `copyright`, `date`, `genre`, `language`, `title`, `album`, `track`, `encoder`, `timecode`, `encoded_by`
  (`riff/info.rs`, a port of `ff_read_riff_info` and `ff_riff_info_conv`), other codes keep their four letters; two codes for one key both stay
  unless they say the same. **Falls back (reason in `SME_REPORT`):** RIFX, RF64 and BW64 (no `WAVE` form detected), every codec but the six
  PCM ones, a second `fmt `, `bext`, `cue `, `ID3 `, `XMA2` and `SMV0` chunks, an INFO list with an empty value, a value that is not UTF-8
  or a sub-chunk that runs past the list, a `data` chunk without a size or running past the end of the file, a block alignment other than
  the sample size, extra bytes in `fmt `, a mask FFmpeg only lists (`N channels (...)`), 16-bit data with IEC 61937 sync words in its first 8 KiB.
  Measured byte for byte on 98 files (41 generated, 32 patched or cut, the committed fixtures): 75 served and identical,
  23 left to ffprobe, none different. Fixtures `crates/sme-media/tests/fixtures/riff/wav_*.wav`, test `crates/sme-cli/tests/probe_wav.rs`.
- **Indexed AVI files in the JSON probe.** One MPEG-4 Part 2, progressive Annex B H.264 with macroblock-aligned dimensions, or baseline MJPEG video stream and
  one PCM signed 16-bit little-endian, MP3, or AC-3 audio stream, together or separately. The `hdrl` list gives stream timing,
  `idx1` or the OpenDML `indx` and `ix##` chunks give packet positions and the index-derived bitrate, and `LIST INFO` maps
  `ISFT` to `software`. The stream analysis shares the reference's container duration and bitrate estimates. The header is read
  within 1 MiB, the first packet of each stream within 1 MiB, and the index within 262,144 entries and 64 RIFF segments.
  **Falls back (reason in `SME_REPORT`):** incomplete indexes, unsupported stream types or codec parameters, RIFF lists outside
  the indexed layout, and probes with insufficient analysis limits. Audio-only PCM delegates when the log level includes the
  reference's duration-estimation warning. Fuzz target `avi_probe`.
- **CAF files in the probe.** `.caf` input (and loopback HTTP input starting `caff`): the `desc` chunk (`caf_header::probe` detects
  the file), linear PCM (8-bit signed, 16, 24, 32-bit integer, 32 and 64-bit float, either byte order; the codec by `ff_mov_get_lpcm_codec_id`),
  A-law, mu-law or ALAC. The `chan` chunk gives the layout (the MOV reader `mp4/chan.rs`, so custom layouts print as `8 channels (...)`); an ALAC
  stream takes the decoder's layout for its channel count (as in MP4) and its depth, rate and channels from the `kuki` cookie, which must agree
  with the `desc`. PCM: frames are the data size over the packet size, `bit_rate` the rate times the packet bytes over its frames, the stream
  ends at the end of the file. ALAC: the frames of the `pakt` table minus priming and remainder (`initial_padding` is the priming), `nb_frames`
  valid + priming + remainder, `bit_rate` `rate * 8 * (data size / frames)` when that is above zero; the table may come before or after the data.
  Tags come from the `info` chunk (a key under 32 bytes, a value under 1024; an empty key is skipped, a repeated key replaces). `start_time` 0,
  `codec_tag` the `desc` format (`lpcm`, `alac`, `alaw`, `ulaw`), `probe_score` 100. **Falls back (reason in `SME_REPORT`):** AAC, Opus, MP3 and
  every other codec, no `chan` chunk, `chan` descriptions or a channel count that disagrees with the `desc`, a data chunk of unknown size or
  past the end of the file, PCM with bytes after its data (ffprobe counts them as samples), PCM that is not whole packets or has variable
  packets, ALAC with constant packet bytes, without a `kuki` or `pakt`, or with a cookie that disagrees with the `desc`, an `info` chunk with a
  long key or value or text that is not UTF-8. Measured byte for byte on 192 files (50 generated, 103 patched, cut or extended, the 39 committed
  fixtures): 120 served and identical, 72 left to ffprobe, none different; fixtures
  `crates/sme-media/tests/fixtures/caf/`, test `crates/sme-cli/tests/probe_caf.rs`, fuzz target `caf_probe`.
- **AIFF and AIFC files in the probe.** `.aiff`, `.aif` and `.aifc` input (and loopback HTTP input starting `FORM....AIFF` or
  `AIFC`): one `COMM` and one `SSND` after it, PCM as `aiff_header.rs` names it (`pcm_u8` (`raw `), `pcm_s8`, `pcm_s16be`, `pcm_s16le`
  (`sowt`), `pcm_s24be` (`in24`), `pcm_s32be` (`in32`), `pcm_f32be`, `pcm_f64be`, A-law, mu-law; AIFC `NONE` and `twos` too). Fields as
  `aiff_read_header` makes them: `duration_ts` and `nb_frames` the `COMM` frame count, `bit_rate` the rate times the codec's block size,
  `start_time` 0, `codec_tag` the AIFC compression type (0 for AIFF), `bits_per_raw_sample` for 24 and 32-bit integer, `probe_score` 100,
  tags `title` (`NAME`), `author` (`AUTH`), `copyright` (`(c) `) and `comment` (`ANNO`) before or after the sound, a repeated chunk replacing
  the first, and the layout of a `CHAN` chunk (bitmap or layout tag, before or after `COMM`: the MOV reader `mp4/chan.rs`) when it names
  the stream's channel count. **Falls back (reason in `SME_REPORT`):** compressed AIFC codecs (`ima4`, `MAC3`, ...) and unknown ones, an
  `ID3 `, `wave` or `APCM` chunk, `FVER` other than AIFC 1, a second `COMM`, `SSND` or `CHAN`, a `COMM` after the sound data, an empty or
  non-UTF-8 text chunk, a `CHAN` layout that FFmpeg only lists (`8 channels (...)`), no frames, a sound chunk that runs past the end of
  the file. **`apetag.rs` is wired by the WavPack probe card (S17):** no AIFF, MP3 or FLAC reader of FFmpeg reads APE tags. Measured byte
  for byte on 125 files (39 generated, 54 patched, cut or extended, the committed fixtures): 95 served and identical, 30 left to ffprobe, none different; fixtures `crates/sme-media/tests/fixtures/aiff/`, test
  `crates/sme-cli/tests/probe_aiff.rs`, fuzz target `aiff_probe`.
- **FLAC decoding and HLS audio source (AUD-08a).** The scalar FLAC decoder reconstructs signed PCM from fixed,
  LPC, constant and verbatim subframes, Rice partitions, wasted bits, and stereo decorrelation. It checks both frame
  checksums. Jellyfin’s fMP4 HLS transcode to AC-3 or AAC serves supported FLAC packets in MP4 and Matroska with video
  copy, and native FLAC on the unmapped `-vn -acodec ac3|aac` line. The transcode accepts 16- and 24-bit input in
  supported layouts. It can preserve the input rate or convert it to an encoder rate. The video-copy AC-3 path
  produces 48 kHz output from FLAC. With 2-second video keyframes, the FLAC comparison covers HLS targets of 1, 3 and 6 seconds, including `-ss 6`. Encoder output
  and copied video are interleaved by decode time across FLAC blocks. Native FLAC seeks and unsupported
  downmixes use the configured FFmpeg. The generated cases compare scalar PCM and HLS.
- **FLAC files in the probe.** `.flac` input (and loopback HTTP input starting `fLaC`): `STREAMINFO` with a sample count,
  16 or 24 bits (`s16`, `s32` with `bits_per_raw_sample`), 1 to 8 channels (the layout from a valid
  `WAVEFORMATEXTENSIBLE_CHANNEL_MASK`, which then leaves the tags, else the default for the count), one `VORBIS_COMMENT` block
  (format tags in file order, `ALBUMARTIST`/`TRACKNUMBER`/`DISCNUMBER`/`DESCRIPTION` renamed, repeated keys joined with `;`),
  any `SEEKTABLE`/`PADDING`/`APPLICATION` blocks, `probe_score` 100, duration from the sample count, format `bit_rate` from the file size.
  ffprobe prints no stream `start_time` when its parser never emits a packet, so only files with room for two frames of the stated
  maximum frame size are served. **Falls back:** pictures (attached-picture stream), cue sheets (chapters), a second comment block,
  `CHAPTERxxx`, `METADATA_BLOCK_PICTURE`, ReplayGain and `R128_` comments, a channel mask that names no layout of the stream's count,
  an ID3v2 tag in front, no sample count, a STREAMINFO ffprobe scores below 100, other bit depths, a first frame not right after the
  metadata. Measured byte for byte against the reference ffprobe on 5 fixtures and 74 generated or hand-made files
  (53 served and identical, 26 left to ffprobe, 0 different)).
- **MPEG-4 Part 2 and MJPEG in MP4/MOV probes.** An `mp4v` entry is MPEG-4 Part 2 when its `esds` object
  type is 0x20 and Motion JPEG when it is 0x6C (`jpeg`/`mjpa` entries are MJPEG as before). **MJPEG:** the first sample's Start Of
  Frame gives `profile` (`Baseline`/`Sequential`/`Progressive`), `pix_fmt` (`yuvj420p`/`422p`/`444p`), `bits_per_raw_sample`, the
  coded size, `level` -99, `color_range` `pc`, `color_space` `bt470bg`, `chroma_location` `center`, `field_order` `progressive`; a
  JFIF density is the codec's sample aspect ratio, the container's `pasp` wins. **MPEG-4 Part 2:** the visual object sequence gives
  `profile` and `level`, the VOL `sample_aspect_ratio` (the container's wins), `has_b_frames` (`!low_delay`), `quarter_sample`;
  `pix_fmt` `yuv420p`, `chroma_location` `left`, no range or colours, `mime_codec_string` `mp4v.20`, `divx_packed` `false`. A `colr`,
  `pasp` or progressive `fiel` box wins as for H.264. **Falls back (reason in `SME_REPORT`):** MJPEG that is gray, limited range
  (`CS=ITU601`), Adobe, RGB, 10-bit, not baseline/extended/progressive, whose frame size differs from the entry's (the decoder works
  out an interlaced frame from the heights), with an interlaced `fiel` box or a chroma location; MPEG-4 without a visual object
  sequence, studio, static sprites, N-bit, not rectangular, a VOL size different from the entry's, a VOL that states no `low_delay`
  unless the object type implies it, a "low delay" stream with composition offsets (B-frames the decoder finds only in the pictures),
  a `DivX` marker in the extradata or the first sample (later frames' user data are not read), any other codec behind `mp4v`
  (MPEG-1/2) and fragmented files (`r_frame_rate`, as for every codec).
  Measured byte for byte on 47 generated files and the two MJPEG fixtures (45 served and
  identical, 4 left to ffprobe (`mpeg2_mp4`, `mj_yuv420p_unofficial`, two fragmented), none different); fixtures `crates/sme-media/tests/fixtures/mp4v/`, test
  `crates/sme-cli/tests/probe_mp4v.rs`.
- **Channel layouts of PCM in QuickTime files.** The `chan` box (also inside `wave`) now serves every layout whose
  name FFmpeg's table holds: a bitmap below 0x40000 whose mask is a named native layout (`4.0`, `5.0`, `5.1`, `6.0(front)`, `6.1`,
  `7.1`, `7.1(wide)`, `7.1(wide-side)`, `hexagonal`, `octagonal`, ...), and a layout tag (`mov_ch_layout_map`, all 82 tags in
  `mp4/chan_tags.rs`, generated from `mov_chan.c` by a script) whose channels come in the native order, which
  `av_channel_layout_retype` turns into the native layout (5.1(side) = MPEG 5.1 A, quad = Quadraphonic, stereo and mono tags). **custom layouts.** A tag whose channels are not in the native order (or include an
  ambisonic channel, ids 1024 and up) is served with the text ffprobe prints for the custom layout, `N channels (FC+FL+FR)` or
  `4 channels (AMBI0+AMBI3+AMBI1+AMBI2)` (`mp4/chan_tags.rs` holds the text per tag, generated by a script), and so
  is a native order of a mask FFmpeg only lists (`2 channels (FC+LFE)`). **Falls back:** the two TMH tags (16 and 21 channels, some of
  them `AV_CHAN_NONE`), a tag the table does not hold or a channel count different from the entry's, a bitmap of 0x40000 and above or a
  bitmap that names no layout, channel descriptions. Measured byte for byte on 124 files (25 generated layouts and bit depths, 87 tags
  patched into 3 to 8 channel MOVs with a script, the committed fixtures): all 124 served and identical, none
  different. Fixtures `crates/sme-media/tests/fixtures/chan/`, test
  `crates/sme-cli/tests/probe_chan_mov.rs`.
- **More PCM in QuickTime/MP4 probes.** `raw ` (`pcm_u8`), `in24`, `in32`, `fl32` (QuickTime's big-endian
  tags, turned little-endian by a `wave`/`enda` box as `mov_read_enda` does; the ones the muxer writes are little-endian) join
  `sowt`/`twos`: `sample_fmt` `u8`/`s16`/`s32`/`flt`, `bits_per_sample` the codec's (the entry states 16 in the version 1 description of
  `in24`/`fl32`), `bits_per_raw_sample` 24 and 32 for the integer formats, bit rate from the sample sizes, `vendor_id` and `handler_name`
  tags as before. `sowt`/`twos`/`raw ` with a stated depth other than their own (FFmpeg re-types them: 8, 24, 32 bits) fall back, as do
  `lpcm` (version 2), 64-bit float, a-law, mu-law and signed 8-bit. **Fix found by the variants:** the stream duration is
  `min(mdhd duration, edit length)` (`mov_fix_index`: `st->duration = FFMIN(...)`); an `elst` rounded up to the movie time scale (301 ms for
  300.05 ms at 11025 Hz) made the served 16-bit PCM duration too long. Measured byte for byte on 89 generated files (
  every PCM codec the MOV muxer takes, 1–8 channels, 8–192 kHz, with video, fragmented, MP4): 77 served and identical, 12 left to ffprobe,
  0 different. `ddts`, `clap` and `hdr_boxes` shapes are unchanged.
- **AAC channel layouts in Matroska and MP4 probes.** The layout of an AAC stream is the one its
  `AudioSpecificConfig` channel configuration names (1 `mono`, 2 `stereo`, 3 `3.0`, 4 `4.0`, 5 `5.0`, 6 `5.1`, 7 `7.1`), not the default
  for the channel count. The count's default was served before and differed from ffprobe for 3 channels (`2.1` instead of `3.0`) and for
  configuration 0, where the layout sits in a program config element (quad, 5.0(side), 5.1(side), 6.1, 2.1): those streams now fall back.
  Found by a layout grid (ten codecs × eleven layouts in Matroska, six codecs × eleven layouts in MP4); on 181
  files 125 are served and identical, 56 fall back, 0 differ. The other codecs' layouts are unchanged (AC-3/E-AC-3 acmod, Vorbis, Opus,
  DTS, TrueHD, FLAC measured subsets); `dovi_config` block additions stay falling back as before.
- **FLAC and 16-bit PCM in Matroska probes.** FLAC: a `CodecPrivate` of `fLaC` and one STREAMINFO (as `ffmpeg` writes it)
  agreeing with the track, 16 or 24 bits (`s16`, `s32` with `bits_per_raw_sample`), `extradata_size` 34, and the FLAC specification's layouts
  that the decoder names without a channel mask (3 `3.0`, 4 `quad`, 5 `5.0(side)`, 6 `5.1(side)`, 7 `6.1`, 8 `7.1`); a private block with
  more metadata (a comment holding the channel mask, as `mkvmerge` and the muxer write for the other layouts) falls back. PCM: `A_PCM/INT/LIT`
  and `/BIG` at 16 bits, bit rate rate × channels × 16, **no channel layout** (ffprobe prints none for PCM in Matroska). **Fix:** PCM
  tracks of another bit depth were named `pcm_s16le` (a 24-bit track printed the wrong codec, rate and format); they are now unnamed and
  fall back. Measured on 76 files: 70 served and identical, 6 left to ffprobe, 0 different.
- **`lpcm` (sound description version 2) and `clap` in the MP4/MOV probe.** `lpcm` entries map depth and flags to the
  PCM codec as `ff_mov_get_lpcm_codec_id` does (`mp4/lpcm.rs`): `pcm_u8`, `s16`, `s24`, `s32`, `f32`, `f64`, both byte orders, the
  packed and alignment bits ignored; unsigned 16–32 bits, signed 8 and 64 bits stay unnamed and fall back. A video `clap` box becomes the
  `Frame Cropping` side data with `crop_top`, `crop_bottom`, `crop_left`, `crop_right` (`mp4/clap.rs`, right/bottom as
  `size - 1 - trunc(boundary)`); a full-frame, zero, negative or oversized aperture adds nothing, as in FFmpeg. **Falls back:** a `clap` box of another
  size, two of them, one beside HDR side data (their order is not measured), and an aperture whose boundary lies outside the frame (FFmpeg
  wraps the crop around 32 bits). Measured byte for byte against the reference ffprobe on 119 files made by a script (the PCM
  entries rewritten onto reference-made data, 26 `clap` boxes on a reference-made H.264 MOV): 117 served and identical, 2 left to ffprobe, 0 different.
- **External text subtitle → SubRip** on Jellyfin's line (`SubtitleEncoder.ConvertTextSubtitleToSrtInternal`):
  `-y [-sub_charenc <charset>] -i <file> -c:s srt <out>.srt`, one local input and one local `.srt` output (global options
  `-hide_banner`, `-nostdin`, `-nostats`, `-v`/`-loglevel` as for the remux; `-y` is required). The input format is read from
  the bytes, for the extensions `srt`, `vtt`, `smi`/`sami`, `lrc`, `pjs`, `sub` (MicroDVD, SubViewer 1 or 2, MPSub), `txt` (MPL2),
  `stl` (Spruce STL, since SUB-03a) and `jss` (JACOsub, since SUB-03a).
  **Served only when the output is the reference's, byte for byte, for plain text:** lines of valid UTF-8 without `<`, `>`, `{`,
  `}`, `\`, `&`, control characters or a space or tab at either end of a line. Everything else goes to the fallback: markup
  (`<i>`), ASS override blocks, entities, edge spaces (the reference trims them), `.ass`/`.ssa` input, a file the reference would read as another format (or tie on, such as
  headerless STL or headerless timed JACOsub vs VPlayer at `100`, or detect with score `<= 25`, such as `FORMAT=25` MPSub without `FORMAT=TIME`), a cue with a
  negative duration, an SRT timing line with coordinates, a MicroDVD `{DEFAULT}` style, a leading UTF-8 BOM / standalone CR /
  non-millisecond shift in MPSub, `\r` / leading UTF-8 BOM / `\D` / `\T` / `\C` / `\F` / tab-only separators / unsorted negative durations in JACOsub, a last cue without an end (which the
  reference writes as a wrapped 32-bit duration), and every file the readers report a warning for. Measured against the reference
  on `crates/sme-media/tests/fixtures/to_srt/` (SUB-03a; each file run plain and with
  `-sub_charenc UTF-8`): SRT 19, WebVTT 17, SAMI 14, MicroDVD 11, LRC 14, SubViewer 2 14, SubViewer 1 12, PJS 11, MPL2 9,
  STL 13, MPSub 15, JACOsub 15 files served and identical, 0 different, the rest left to the reference. VPlayer and AQTitle are written and compared
  too but serve nothing yet: their last cue has no end, which the reference writes as a wrapped 32-bit duration.
- **Bitmap subtitle tracks (SUB-04).** The probe serves supported PGS, DVB and VobSub tracks in Matroska, PGS in
  Blu-ray `.m2ts`, DVB in MPEG-TS, and VobSub in unfragmented MP4 with `mp4s`/ESDS DVD-subtitle configuration.
  The Matroska copy line also serves PGS `-map 0:N -an -vn -c:s copy -flush_packets 1 <out>.sup`, with optional
  `-f sup` and multiple outputs. It writes one SUP record per PGS segment with 90 kHz timestamps. Unsupported framing,
  timings, or sizes and VobSub `.idx`/`.sub` output requests use the configured FFmpeg.
- **Text subtitle charset conversion (SUB-02).** For SubRip input, supported plain cues can use Windows-1250 through
  Windows-1258, ISO-8859-1 through ISO-8859-16 except unassigned part 12, UTF-8, or explicit UTF-16/LE/BE.
  SubRip recognizes either UTF-16 BOM before decoder-side conversion. Undefined code-page bytes, malformed UTF-16,
  UTF-16 line starts affected by the FFmpeg reader’s lookahead, Windows-1255 and Windows-1258 combining sequences,
  and non-UTF-8 input or charset options in other formats delegate to FFmpeg. The Unicode mappings are checked the Unicode mappings against iconv and the files against
  jellyfin-ffmpeg 8.1.3-2.
- **Embedded text subtitle extraction** on Jellyfin's line (`SubtitleEncoder.ExtractAllExtractableSubtitlesInternal`):
  `-y -i <file>` and, per track, `-map 0:N -an -vn -c:s copy|srt -flush_packets 1 <out>.srt|.ass` (several tracks in one command;
  `-flush_packets 1` is the only value served). **Matroska/WebM input, `-c:s copy`:** `S_TEXT/UTF8` to `.srt` (the `srt` muxer
  writes the packets as they are, with the index and times) and `S_TEXT/ASS` to `.ass` (the `ass` muxer: the header from the
  track's private data with its line ends normalised, the events in ReadOrder with centisecond times, hours capped at 9, `Marked=`
  for a header without `[V4+ Styles]`, what follows the `[Events]` format line written last). **MP4/MOV input, `-c:s srt`:**
  `mov_text` tracks whose samples are plain text and whose sample entry has the default text style (size 16, white, `Arial`) to
  `.srt`; styled samples and other styles fall back. **Falls back:** VobSub and DVB extraction, `S_TEXT/SSA`,
  `S_TEXT/WEBVTT`, other codecs, `-f matroska`, other `-flush_packets` values, a time scale other than a millisecond, duplicate
  ReadOrder numbers, a track with `ContentEncodings`, a missing `-y`, an output folder that is not there, an output named for
  another codec than the track's. Nothing is written unless every track of the command is one the engine writes exactly. Measured
  against the reference on `crates/sme-media/tests/fixtures/extract_subs/`: 25 Matroska tracks
  (SubRip, ASS, SRT stored as ASS, an SSA header; two multi-track files also in one command) and 11 `mov_text`
  tracks byte-identical, 2 `mov_text` tracks left to the reference, 0 different.
- **MP3 and FLAC audio copy** on the direct-stream commands (Jellyfin's and Stratos's lines), Matroska/WebM
  (`A_MPEG/L3`, `A_FLAC`) and MP4/MOV input. As the reference writes them (`init.mp4` byte for byte except `udta`, segments
  by bytes): MP3 as `mp4a` with an `esds` of object type `0x6B` (`0x69` for MPEG-2 rates, measured at 22.05 and 24 kHz) without
  decoder-specific data and the stream's bit rate in `esds` and `btrt`; FLAC as `fLaC` (sample size: STREAMINFO's bits per sample, 16 or 24) with a `dfLa` box holding STREAMINFO as
  the last metadata block, and a `btrt`. Packet durations: MP3 gets its frame's samples from the header for every packet (also
  the last block of a Matroska file, whatever `BlockDuration` says; an MP4 packet is not shortened by the edit list any more);
  FLAC gets each packet's block size from its frame header and, as the reference does, no fixed frame length for the
  timestamps. **Falls back:** `-ss` on FLAC in an MP4 below 16 kHz (8 kHz FLAC differs in the playlist; MP3 and the higher FLAC rates are identical with `-ss`), a FLAC sample rate
  above 65535 Hz (96 kHz), a FLAC private data that is not `fLaC` plus STREAMINFO first, MP3 frames of different lengths, MP3 frames of different
  bit rates within the first 10 MB of the mapped streams (VBR in Matroska: the reference writes the mean over the frames
  its stream analysis read, which `sme` does not reproduce; a later change is served), a rate that differs from the frame header's. Measured against the reference on 36 generated 14 s files, four runs each (MP3: 44.1, 48, 32,
  22.05, 16, 24, 11.025, 8 kHz mono/stereo; FLAC: 8 to 96 kHz, mono, stereo, 5.1; both containers; Jellyfin's line plain,
  with `-ss 3` and `-ss 7.5`, and Stratos's line): 0 different where `sme` serves; 11.025 and 8 kHz MP3 in Matroska are refused
  by the reference itself. Committed: 20 small cases in `corpus/golden/fixtures-hls-audio-copy/` (`crates/sme-cli/tests/audio_copy.rs`).
- **VP9 video copy in WebM/Matroska** on the direct-stream commands (Jellyfin's and Stratos's lines, `-ss`
  included), with the audio the remux serves (Opus measured). As the reference writes the entry (`init.mp4` byte for byte
  except `udta`, playlist and segments by bytes): `vp09` with a `vpcC` (version 1, profile, level from the picture size alone
  (`ff_isom_write_vpcc` gets no frame rate), bit depth, chroma subsampling, range, colour primaries and transfer unspecified,
  the colour space of the key frame), a `fiel` (progressive) and a `pasp`. Everything comes from the header of the first
  key frame in the file, which is all the reference's decoder knows when it copies. The packet times follow the H.264 rules
  with no reorder depth (VP9 hides its reordering inside the frames). **Falls back:** a track with its own colour
  information (an `Colour` element that disagrees with the key frame's range, a primaries/transfer/matrix set), 4:4:0,
  a track size that differs from the key frame's, a first packet that is not a readable key frame, VP9 in MP4 (not routed
  here), and everything the other bullets list. Measured against the reference on 34 generated 14 s WebM/Matroska files
  (profiles 0 to 3: 4:2:0, 4:2:2, 4:4:4, 8 and 10 bit; keyframe intervals 25 and 50; 96x64 to 320x180; 24 to 30 fps; Opus
  mono, stereo, 5.1; Jellyfin's line plain, with `-ss 3` and `-ss 7.5`, and Stratos's line): 0 different. Committed: 14 small
  cases in `corpus/golden/fixtures-hls-vp9/` (`crates/sme-cli/tests/vp9_copy.rs`).
- **Embedded text subtitle re-encoding** on Stratos's line: `-y -i <file> -map 0:N -c:s webvtt|subrip|ass -f webvtt|srt|ass <out>`
  (the output name is free, Stratos writes `.part`; codec and muxer must be one of the three pairs; no `-an -vn`, no
  `-flush_packets`). Inputs: Matroska/WebM `S_TEXT/UTF8`, `S_TEXT/ASS`, `D_WEBVTT/SUBTITLES` and MP4/MOV `mov_text` (default
  style). **Served only for plain text** (no markup, entities, `{}`, `<>`, `&`, edge spaces or empty lines; `\N` ends a line in ASS
  text): WebVTT as `WEBVTT`, then per cue a blank line, `mm:ss.mmm --> mm:ss.mmm` (hours in front once there are any) and the text;
  SubRip as the `srt` muxer; ASS with the reference's default header (Lavc62.28.103) or, for an ASS track, the track's own header
  (the `-c:s copy` path). ASS tracks to WebVTT need a style without bold/italic/underline/strike-out; to SubRip a style that is
  the reference's default (Arial 16, white, bottom centre), because the reference prints `<font size>`, `<b>`, `{\an8}` for others.
  `S_TEXT/WEBVTT` is refused by the reference itself, so it falls back. Anything else (tags, empty SubRip text, a WebVTT block
  with settings or identifier, a styled `mov_text`) falls back before the output exists. Measured against the reference
  (jellyfin-ffmpeg 8.1.3-1) on `crates/sme-media/tests/fixtures/reencode_subs/`:
  282 file/format pairs, 198 served byte-identical, 84 to the fallback, 0 different; per input and format 11 to 26 files each.
  **Since Stratos's fallback shapes 1 and 2:** inputs of any size (the line refused every file over
  64 MiB, so every film fell back; the limit is now on the track's bytes held, 64 MiB), and **one to 64 outputs in one run**, the file's clusters read once for all of them (Stratos 14:45: real films give 23 to 27; each output used to re-read the film, which over HTTP ran out of the reader's fetch budget)
  (Stratos's one-pass extraction writes two to four: `-map 0:2 -c:s webvtt -f webvtt <a> -map 0:3 -c:s webvtt -f webvtt <b> …`);
  every track is made before any file is written, so one track left to the fallback leaves no file behind. Measured
 (91 MiB Matroska files with SubRip and ASS tracks, over loopback HTTP and as local files): 10 runs,
  12 identical (8 single-track; 2, 4, 27 and 64 outputs over HTTP), 0 different; the build before M1 left all 8 single-track
  runs to the fallback.
- **Line ends inside SubRip cues (Stratos 2026-11-02, 0.1.36/0.1.37 fell back on a film whose cues carry CRLF).** In the
  re-encoding above, a `S_TEXT/UTF8` block may have `\r\n`, a lone `\r` or a mix inside the cue text, as mkvmerge keeps the
  file's own line ends. The reference's SubRip decoder drops every `\r` (a `\r\n` is one line break, a lone `\r` joins the text
  around it), ends the text at the first blank line and cuts the line breaks at the end (`ff_htmlmarkup_to_ass`, ported in
  `subrip_block_text`); the result then goes through the plain-text checks as before. Measured against the reference
  (9 generated files x 3 formats in `reencode_subs/mkv_son01.*`): 15 file/format pairs served byte-identical
  (CRLF, CR alone, mixed, trailing line ends, a blank line inside a cue), 12 left to the fallback (spaces at the edge of a line,
  markup next to a CR, a cue that is empty after the cut), 0 different. The extraction (`-c:s copy`, the CR is kept as it is in the
  file) and the external `.srt` conversion (the file's CR/CRLF/LF forms, 8 files) were already byte-identical to the reference
  for all of these variants.
  **Since SUB-01a (WebVTT outputs on SubRip, ASS/SSA, and WebVTT inputs):** `-c:s webvtt -f webvtt` on Matroska/WebM
  `S_TEXT/UTF8`, `D_WEBVTT/{SUBTITLES,CAPTIONS,DESCRIPTIONS,METADATA}`, and `S_TEXT/{ASS,SSA}` (plus `srt_cues_to_webvtt` and
  `webvtt_cues_to_webvtt` for standalone cue slices) now follows FFmpeg's decoder -> `ff_ass_split_dialog` -> `webvtt_encode_frame`
  pipeline (`srtdec.c` + `htmlsubtitles.c`, `matroskadec.c` + `webvttdec.c`, `assdec.c` + `ass_split.c`, `webvttenc.c`). It keeps
  HTML/WebVTT `<i>`/`<b>`/`<u>` markup, entities (`&amp;`, `&lt;`, `&gt;`, `&nbsp;`, `&lrm;`, `&rlm;`), prefix-matched WebVTT tags,
  ASS style flags (`Bold`/`Italic`/`Underline`, including `700`/`-1`) and `\i`/`\b`/`\u`/`\r`/`\N` overrides, and line-end
  spaces/tabs, while trimming leading ASCII spaces per `ff_ass_split_dialog` and dropping WebVTT identifiers and settings as the
  reference encoder does. **Falls back (with 0 diff):** MP4 `mov_text` markup/entities (`3` `mp4_movtext.*` fixtures; `mov_text` is
  outside SUB-01a), unmodelled SubRip font colours (`random`, `bikeshed`, `@alpha`) or cues over the 64 MiB buffer limit, empty
  packets/bodies, raw `\r`/`\n` inside `S_TEXT/ASS` packets, NUL bytes or invalid UTF-8, `S_TEXT/WEBVTT`, >100 h timestamps, and
  all remaining styled SubRip (`SUB-01b`) and ASS (`SUB-01c`) outputs. Measured against `jellyfin-ffmpeg 8.1.3-2`: on the `103`
  `reencode_subs/` fixtures (`309` pairs), WebVTT served rose from `71/103` to `100/103` (`213 -> 242` of `309` total, `67`
  fallback, `0` diff: `mkv_ass` 16->26/26, `mkv_ass16` 16->26/26, `mkv_srt` 11->15/15, `mkv_vtt` 11->12/12, `mkv_son01` 5->9/9,
  `mp4_movtext` 12/15); on `13` generated edge MKVs, `8` served byte-identical (`0` diff) and `5` failed
  closed (`<font color=bikeshed>`, empty `D_WEBVTT` body, empty `S_TEXT/UTF8` packet, raw CR/LF in ASS packet, invalid UTF-8).

- **WebVTT extraction diagnostics (SUB-08).** An unsupported track reports the zero-based output index and the first
  feature that prevented conversion. The command falls back before writing any outputs. The WebVTT encoder accepts an
  ASS header with a trailing NUL and plain MP4 text with HandBrake-style tx3g text boxes and font sizes.
  Interior NULs, per-sample style records, and unsupported SubRip font colour markup have specific fallback reasons.

- **Since SUB-01b (SubRip outputs on SubRip, ASS/SSA, and WebVTT inputs):** `-c:s subrip -f srt` on Matroska/WebM
  `S_TEXT/UTF8`, `D_WEBVTT/{SUBTITLES,CAPTIONS,DESCRIPTIONS,METADATA}`, and `S_TEXT/{ASS,SSA}` (plus `srt_cues_to_srt`,
  `webvtt_cues_to_srt`, and `ass::{parse_srt_styles, subrip_text, ass_to_srt_cues}`) now follows FFmpeg's decoder ->
  `ff_ass_split_dialog` / `ff_ass_split` -> `srt_encode_frame` / `srt_write_packet` pipeline (`srtenc.c`, `ass_split.c`,
  `htmlsubtitles.c`, `webvttdec.c`, `srtdec.c`, `libavformat/srtenc.c`). It emits `<font face/size/color>`, `<b>`/`<i>`/`<u>`/`<s>`,
  and `{\anN}` from `[V4+ Styles]`, SSA `[V4 Styles]` (`convert_alignment`), and inline `\b`/`\i`/`\u`/`\s`/`\fn`/`\fs`/`\c`/`\1c`..`\4c`/`\a`/`\an`/`\r[Style]`/`\N`/`\n`
  with FFmpeg's 64-entry open-tag stack (`TAG_STACK_SIZE`) and empty cue payloads from non-empty decoded packets. **Falls back
  (with 0 diff):** MP4 `mov_text` markup/entities (`3` `mp4_movtext.*` fixtures across each target; `mov_text` is outside `SUB-01b`),
  remaining styled ASS-target pairs (`4` `mkv_son01.ass`, `4` `mkv_srt.ass`, `1` `mkv_vtt.ass` -> `SUB-01c`), unclosed `{\...`
  override blocks, invalid/short `Style:` rows, unmodelled SubRip font colours (`bikeshed`), >64 MiB buffers, empty packets/bodies,
  raw `\r`/`\n` in `S_TEXT/ASS`, NUL/invalid UTF-8, `S_TEXT/WEBVTT`, and >100 h timestamps. Measured against `jellyfin-ffmpeg 8.1.3-2`:
  on `reencode_subs/` (`309` pairs), SubRip served rose from `51/103` to `100/103` (`242 -> 291` of `309` total, `18` fallback,
  `0` diff: `mkv_ass.srt` 1->26/26, `mkv_ass16.srt` 11->26/26, `mkv_son01.srt` 5->9/9, `mkv_srt.srt` 11->15/15, `mkv_vtt.srt`
  11->12/12, `mp4_movtext.srt` 12/15); all `11/11` review-generated MKVs, plus generated `S_TEXT/SSA`,
  `D_WEBVTT/CAPTIONS`, >64-tag stack overflow, and lowercase `&h` / `-1` color MKVs served byte-identical (`0` diff), while
  `<font color=bikeshed>`, unclosed `{\b1`, short `Style:` line, raw `\n` in ASS packet, and invalid UTF-8 failed closed.
- **Since SUB-01c (ASS/SSA outputs on SubRip, ASS/SSA, and WebVTT inputs):** `-c:s ass -f ass` on Matroska/WebM
  `S_TEXT/UTF8`, `D_WEBVTT/{SUBTITLES,CAPTIONS,DESCRIPTIONS,METADATA}`, and `S_TEXT/{ASS,SSA}` now follows FFmpeg's
  decoder -> `ff_ass_get_dialog` -> `ass_encode_init` / `ass_encode_frame` -> `libavformat/assenc.c` pipeline
  (`srtdec.c` + `htmlsubtitles.c`, `matroskadec.c` + `webvttdec.c`, `assdec.c`, `ass.c`, `assenc.c`, `libavformat/assenc.c`).
  It emits FFmpeg's default ASS header (`ff_ass_subtitle_header_default`) for SubRip and WebVTT tracks (preserving
  override tags `{\i1}`/`{\b1}`/`{\u1}`/`{\s1}`/`{\c&H..&}`/`{\fs..}`/`{\fn..}`/`{\anN}`, entities, WebVTT `{`/`\`
  escapes and edge spaces, and empty dialogue payloads from non-empty decoded packets) and preserves custom headers,
  styles, `[Fonts]` trailers, and SSA `Marked=` mode on `S_TEXT/{ASS,SSA}` tracks, while enforcing `ass_encode_frame`'s
  `1 MiB` event buffer limit (`subtitle_out_max_size`) and `uint32_t` millisecond duration range. **Falls back (with 0 diff):**
  MP4 `mov_text` markup/entities (`3` `mp4_movtext.*` fixtures across each target; `9` pairs total), events reaching `1 MiB`,
  unmodelled SubRip font colours (`random`, `bikeshed`, `@alpha`), empty packets/bodies, NUL bytes or invalid UTF-8,
  `S_TEXT/WEBVTT`, and negative or `> u32::MAX` ms durations. Measured against `jellyfin-ffmpeg 8.1.3-2`: on
  `reencode_subs/` (`309` pairs), ASS served rose from `91/103` to `100/103` (`291 -> 300` of `309` total, `9` fallback,
  `0` diff: `mkv_ass.ass` 26/26, `mkv_ass16.ass` 26/26, `mkv_son01.ass` 5->9/9, `mkv_srt.ass` 11->15/15,
  `mkv_vtt.ass` 11->12/12, `mp4_movtext.ass` 12/15); on `10` generated variants, `6` served
  byte-identical (nested `<font>`/colours/markup, 9.7 KiB long line, WebVTT entities & edge spaces, `D_WEBVTT/CAPTIONS`,
  custom-style ASS with `[Fonts]` trailer, `S_TEXT/SSA` v4) and `4` failed closed (`>1 MiB` event, `<font color="bikeshed">`,
  `<font color="#ff0000@0.5">`, invalid UTF-8), `0` diff.
- **Attachments (`-dump_attachment:IDX`, SUB-05):** Jellyfin's explicit attachment extraction lines
  (`(-dump_attachment:IDX <path>)+ -i <file> [-t 0 -f null null]`, with optional `-y`/`-n`, `-hide_banner`, `-nostdin`,
  `-nostats`, `-v`/`-loglevel`, and `-protocol_whitelist` for loopback HTTP; family `attachment-dump`,
  `crates/sme-cli/src/attachment_mode.rs`, `crates/sme-media/src/matroska/attachments.rs`). Output file names come
  exclusively from the command line, never from the media file (`security.md`); `FileData` bytes are streamed in 64 KiB
  chunks without loading the whole file. Matches FFmpeg's exit code (`0` with `-t 0 -f null null` on files with A/V
  streams, `1` without `-t 0 -f null null` as Jellyfin expects for `.mks`). **Falls back (with 0 diff):**
  `-dump_attachment:t ""` (file names from media metadata), incomplete/duplicate/empty attachment entries, picture
  attachments (`image/gif`, `image/jpeg`, `image/png`, `image/tiff`), attachments larger
  than `MAX_ATTACHMENT_BYTES` (`32 MiB`), non-attachment or out-of-range stream indices, `-t 0 -f null null` on a file
  with no video/audio track, existing destination files when `-y` is not given, and any unknown option. Measured against
  `jellyfin-ffmpeg 8.1.3-2` (12 variants): `6` served byte-identical (TTF font, OTF font,
  3-attachment multi-dump, font after ASS subtitle track, `.mks` without `-t 0 -f null null` with exit 1, 256 KiB
  chunked font) and `6` failed closed (`33 MiB` over limit, PNG picture, 0-byte attachment, video stream index `0`,
  `-dump_attachment:t ""`, existing file without `-y`), `0` diff.
- **AV1 video copy** on the direct-stream commands (Jellyfin's and Stratos's lines, `-ss` included), from
  Matroska/WebM (`V_AV1`) and MP4 (`av01`; the MOV muxer refuses AV1) with the audio the remux serves (AAC and Opus measured).
  As the reference writes it (`init.mp4` byte for byte except `udta`, playlist and segments by bytes): `av01` with the file's
  `av1C` record as it is (`ff_isom_write_av1c` writes a version-1 record unchanged; it must hold the sequence header OBU and
  agree with it), `fiel` (progressive), `pasp` and, for MP4 input, the `btrt` the demuxer's bit rate gives; the `ftyp` gets the
  `av01` brand before `mp41`. No reorder at packet level (`stated` depth 0, as VP9). **Falls back:** a sequence header with
  a colour description other than unspecified (the reference adds a `colr`; measured: HDR/BT.709 files fell back), a track size
  that differs from the sequence header's maximum, a first packet that starts with a temporal delimiter OBU (the reference's
  muxer drops those OBUs; later packets are not checked), and the progressive MP4 command (not measured). Measured against the
  reference (jellyfin-ffmpeg 8.1.3-1) on the 8 sample files plus 6 generated ones (8/10-bit, 24-30 fps,
  GOP 15-50, mono/stereo, odd size 98x66): Jellyfin's line, with `-ss 1` and Stratos's line on each,
  42 runs, 42 byte-identical, 0 different; 6 more files with HDR, BT.709 and full-range colour: 12 identical, 6 fallback,
  0 different. Goldens `corpus/golden/fixtures-hls-av1/` (17 cases, `crates/sme-cli/tests/av1_copy.rs`).
- **`-n` instead of `-y`** on every family that takes `-y`: the direct-stream HLS remux (Jellyfin's, Stratos's and the hybrid
  shapes), the progressive MP4, the SubRip conversion, the extraction and the re-encoding. Exactly one of `-y` and `-n` is served
  (neither: FFmpeg asks; both: the last wins in FFmpeg, not reproduced; both go to the fallback). **HLS:** the muxer opens
  its own files, so `-n` overwrites an existing playlist, init segment or segment exactly as `-y` does (measured on each of
  the three), and `sme` serves it the same. **Plain-file outputs (progressive MP4, subtitles):** with no output present `-n`
  writes what `-y` writes; if any output already exists the command goes to the fallback before anything is written, because
  the reference prints `File '<out>' already exists. Exiting.` and `Error opening output file <out>.` (exit status 0 in
  8.1.3-1) and, in a multi-output command, leaves the outputs it had already opened before the existing one behind empty;
  the fallback reproduces all that. Measured against the reference (jellyfin-ffmpeg 8.1.3-1) on 9 command
  shapes, each with no output (sme serves, files equal the `-y` run and the reference's) and with outputs present (folder, exit
  status and message equal): 18 checks, 18 identical, 0 different.
- **Video resize of raw YUV4MPEG2 (VID-01, VID-01b) — falls back again; the scaler is kept, C only, not served.**
  `-y|-n ... -i <file>.y4m -vf scale=W:H ...` was the first video transcode `sme` served (0.1.40, with the arithmetic of
  the reference's x86 SIMD build). The rule is that only C is ported, never assembly or SIMD, so VID-01b reworked
  `sme_media::video::scale` to libswscale's **C path** (`initFilter` without tap alignment, `hScale8To15_c`,
  `yuv2planeX_8_c` on every row, `yuv2plane1_8_c` for one tap) and took the serving out (`route::decide_y4m`,
  `video_mode.rs`): **every y4m `-vf scale` command goes to the fallback**, pending a speed decision (the C path is slower
  than the reference's SIMD; `scripts/corpus/bench_video_scale.sh` measures it, the full 4K/8K run is for an idle
  machine). What stays and is tested in `sme-media`: the scaler (unit tests, `tests/video_scale.rs` goldens, a proptest, the
  fuzz target `y4m_scale`) and the y4m header code, byte-identical to the reference run with **`-cpuflags 0`** (the C
  path; its default SIMD build gives other bytes, the vertical pass rounds differently). **Measured**
  (`scripts/corpus/compare_video_scale.sh`, 59 variants on `testsrc2`, `mandelbrot`, `geq` noise and a high-frequency
  pattern, 1x1 to 1920x1080 inputs, 1x1 to 3840x2160 outputs: down- and up-scaling, odd sizes, one side unchanged, 1-pixel
  edges): **52 byte-identical, 0 different, 7 refused** (ratios such as 320x240 to 1x1 whose filter needs 256 taps or more,
  which the reference scales in two steps, not ported). Goldens `corpus/golden/fixtures-video-scale/` (14 pairs, made
  with `-cpuflags 0`).
