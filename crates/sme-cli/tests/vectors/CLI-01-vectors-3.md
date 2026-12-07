<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# CLI-01 · Argument test vectors 3: transcode and hardware

20 command lines for transcodes, hardware pipelines and tone mapping in Jellyfin's forms. **Every vector is `fallback`**:
the first slice (E-06) covers probing and direct-stream remux only, so nothing here is parsed by `sme` in the slice;
each line goes unchanged to the configured FFmpeg (E-03). A line counts as a test only for the routing decision: the
parser must recognise the family and hand it over, not interpret the filter graph.

Sources: [MENG-R1-R1.3.md §7 (software HLS transcode), §8 (hardware: VA-API, QSV, NVENC, VideoToolbox, AMF, RKMPP, V4L2), §9
(tone mapping), §10 (subtitle burn-in)](../../docs/spikes/MENG-R1-R1.3.md) and E-06 in [DECISIONS.md](../DECISIONS.md).
Placeholders: `<in.mkv>` input, `<hash>` job hash, `<dir>` transcode folder. Lines are shortened to the arguments that
select the family; Jellyfin's full command also has the common HLS arguments of the base HLS line.

| # | Command line (family arguments) | Family | Expected route | Reason / source |
|---|---|---|---|---|
| T01 | `ffmpeg -nostdin -i <in.mkv> -map 0:v:0 -map 0:a:0 -codec:v:0 libx264 -preset veryfast -b:v 4000k -maxrate 4000k -bufsize 8000k -force_key_frames:0 "expr:gte(t,n_forced*6)" -sc_threshold:v:0 0 -codec:a:0 aac -ac 2 -ab 128000 -f hls -hls_time 6 -hls_segment_type fmp4 -y <dir>/<hash>.m3u8` | software H.264 HLS transcode (family 5) | fallback | R1.3 §7: libx264 software encode; the slice remuxes only |
| T02 | `ffmpeg -nostdin -i <in.mkv> -map 0:v:0 -map 0:a:0 -codec:v:0 libx265 -preset medium -crf 23 -codec:a:0 copy -f hls -hls_time 6 -hls_segment_type fmp4 -y <dir>/<hash>.m3u8` | software HEVC transcode (family 5) | fallback | R1.3 §7 `libx265` |
| T03 | `ffmpeg -nostdin -i <in.mkv> -map 0:v:0 -map 0:a:0 -codec:v:0 libsvtav1 -preset 10 -b:v 3000k -bufsize 6000k -svtav1-params:0 rc=1:tune=0:film-grain=0:enable-overlays=1:enable-tf=0 -codec:a:0 copy -f hls -y <dir>/<hash>.m3u8` | software AV1 transcode (family 5) | fallback | R1.3 §7, `libsvtav1` with the params of `EH:2409-2413` |
| T04 | `ffmpeg -nostdin -init_hw_device vaapi=va:/dev/dri/renderD128,driver=iHD -hwaccel vaapi -hwaccel_output_format vaapi -noautorotate -hwaccel_flags +allow_profile_mismatch -i <in.mkv> -map 0:v:0 -map 0:a:0 -codec:v:0 h264_vaapi -b:v 4000k -codec:a:0 copy -f hls -y <dir>/<hash>.m3u8` | VA-API decode and encode (family 6, Intel iHD) | fallback | R1.3 §8.1, device and decoder arguments `DHC`, `EH:1038-1111` |
| T05 | `ffmpeg -nostdin -init_hw_device vaapi=va:/dev/dri/renderD128 -filter_hw_device va -hwaccel vaapi -hwaccel_output_format vaapi -i <in.mkv> -vf "scale_vaapi=w=1280:h=720:format=nv12" -codec:v:0 h264_vaapi -y <dir>/out.mp4` | VA-API scale (family 6) | fallback | R1.3 §8.1 chain `scale_vaapi=…:format=nv12` |
| T06 | `ffmpeg -nostdin -init_hw_device vaapi=va:/dev/dri/renderD128 -filter_hw_device va -hwaccel vaapi -hwaccel_output_format vaapi -i <in.mkv> -vf "deinterlace_vaapi,scale_vaapi=w=1920:h=1080:format=nv12" -codec:v:0 hevc_vaapi -y <dir>/out.mp4` | VA-API deinterlace and scale (family 6) | fallback | R1.3 §8.1 chain (`deinterlace_vaapi`) |
| T07 | `ffmpeg -nostdin -init_hw_device qsv=qs@va -filter_hw_device qs -hwaccel qsv -hwaccel_output_format qsv -i <in.mkv> -vf "vpp_qsv=w=1280:h=720:format=nv12" -codec:v:0 h264_qsv -preset veryfast -b:v 4000k -y <dir>/out.mp4` | QSV via VA-API device (family 6, Intel) | fallback | R1.3 §8.2 (`EH:1726-1892` encoder, `vpp_qsv` chain) |
| T08 | `ffmpeg -nostdin -hwaccel cuda -hwaccel_output_format cuda -i <in.mkv> -codec:v:0 h264_nvenc -preset p4 -b:v 4000k -y <dir>/out.mp4` | NVENC with CUDA decode (family 6, NVIDIA) | fallback | R1.3 §8.3 |
| T09 | `ffmpeg -nostdin -i <in.mkv> -codec:v:0 hevc_videotoolbox -prio_speed 1 -b:v 4000k -force_key_frames:0 "expr:gte(t,n_forced*6)" -y <dir>/out.mp4` | VideoToolbox encode (family 6, macOS) | fallback | R1.3 §8.4 (`EH:5829-6010`) |
| T10 | `ffmpeg -nostdin -i <in.mkv> -codec:v:0 h264_amf -quality balanced -rc cbr -b:v 4000k -maxrate 4000k -bufsize 8000k -y <dir>/out.mp4` | AMF encode (family 6, Windows) | fallback | R1.3 §8.5 |
| T11 | `ffmpeg -nostdin -i <in.mkv> -codec:v:0 h264_v4l2m2m -b:v 4000k -y <dir>/out.mp4` | V4L2 M2M encode (family 6, Pi class) | fallback | R1.3 §8.7 (software chain with `format=yuv420p`) |
| T12 | `ffmpeg -nostdin -init_hw_device vaapi=va:/dev/dri/renderD128 -filter_hw_device va -i <in.mkv> -vf "tonemap_vaapi=format=nv12:p=bt709:t=bt709:m=bt709:tonemap=bt2390:peak=100:desat=0" -codec:v:0 hevc_vaapi -y <dir>/out.mp4` | HDR tone mapping, VA-API (family 7) | fallback | R1.3 §9; `tonemapx` P0053 for the software path |
| T13 | `ffmpeg -nostdin -i <in.mkv> -vf "tonemapx=tonemap=hable:desat=0:peak=100:t=bt709:m=bt709:p=bt709:format=yuv420p" -codec:v:0 libx264 -y <dir>/out.mp4` | HDR to SDR, software (family 7, `tonemapx`) | fallback | R1.3 §9: the `tonemapx` filter is a jellyfin-ffmpeg patch (P0053) |
| T14 | `ffmpeg -nostdin -i <in.mkv> -vf "tonemap_opencl=format=nv12:p=bt709:t=bt709:m=bt709:tonemap=bt2390:peak=100:desat=0" -codec:v:0 h264_vaapi -y <dir>/out.mp4` | OpenCL tone mapping (family 7) | fallback | R1.3 §9, OpenCL filter and `-init_hw_device opencl` |
| T15 | `ffmpeg -nostdin -i <in.mkv> -i <in.ass> -filter_complex "[0:v][1:s]overlay" -map "[out]" -codec:v:0 libx264 -y <dir>/out.mp4` | subtitle burn-in, software (family 8) | fallback | R1.3 §10: overlay of a subtitle stream |
| T16 | `ffmpeg -nostdin -i <in.mkv> -vf "subtitles=f='<in.ass>':charenc=UTF-8:alpha=1" -codec:v:0 libx264 -y <dir>/out.mp4` | text subtitle burn-in via `subtitles` (family 8) | fallback | R1.3 §10 (`EH:1943-2005`), `subtitles=f=` with a path |
| T17 | `ffmpeg -nostdin -i <in.mkv> -init_hw_device vaapi=va:/dev/dri/renderD128 -filter_hw_device va -hwaccel vaapi -hwaccel_output_format vaapi -filter_complex "[0:v]hwupload,overlay_vaapi=eof_action=pass:repeatlast=0[v]" -map "[v]" -codec:v:0 h264_vaapi -y <dir>/out.mp4` | graphical subtitle overlay on VA-API (family 8/6) | fallback | R1.3 §8.1 subtitles on hardware (`overlay_vaapi`) |
| T18 | `ffmpeg -nostdin -i <in.mkv> -map 0:v:0 -codec:v:0 libx264 -preset veryfast -b:v 2000k -vf "scale=w=640:h=360" -codec:a:0 aac -ac 2 -af "volume=2" -y <dir>/out.mp4` | software transcode with an audio filter (family 5 and 12) | fallback | R1.3 §7 and §14 (`volume=2` default boost) |
| T19 | `ffmpeg -nostdin -i <in.mkv> -map 0:v:0 -map 0:a:0 -codec:v:0 h264_qsv -low_power 1 -async_depth 1 -b:v 4000k -codec:a:0 copy -y <dir>/out.mp4` | QSV encode with the i915 workaround option (family 6) | fallback | R1.3 §8.2, `-async_depth 1` (jellyfin-ffmpeg-only note) |
| T20 | `ffmpeg -nostdin -init_hw_device rkmpp=rk -filter_hw_device rk -hwaccel rkmpp -i <in.mkv> -codec:v:0 h264_rkmpp -b:v 4000k -y <dir>/out.mp4` | RKMPP decode and encode (family 6, Rockchip) | fallback | R1.3 §8.6 |

## Counts

- `handled`: 0
- `fallback`: 20

## Uncertain

- The lines are shortened to the family arguments; they are not Jellyfin's exact output for any one job (not run).
- Option values (`4000k`, `preset`, `peak=100`) are examples.
- T12 and T14 use filter names and options as R1.3 §9 lists them; the exact option names of `tonemap_vaapi` are not checked here.
- T13's `tonemapx` filter exists only in the jellyfin-ffmpeg build (P0053), so it is a fallback case by construction.
