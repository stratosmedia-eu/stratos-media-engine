The reference's (jellyfin-ffmpeg 8.1.3-1) stdout for the direct-stream command with `-progress pipe:1`, run in an empty
folder on `crates/sme-media/tests/fixtures/<name>`:

    ffmpeg -hide_banner -nostdin -v error -y -progress pipe:1 -nostats -i <name> -map 0:v:0 -map 0:a:0 -c:v:0 copy \
      -c:a:0 copy -copyts -avoid_negative_ts disabled -f hls -hls_time 6 -hls_segment_type fmp4 \
      -hls_fmp4_init_filename init.mp4 -hls_segment_filename seg%d.mp4 \
      -hls_segment_options movflags=+frag_discont+skip_sidx -hls_playlist_type vod -hls_list_size 0 index.m3u8

One block, `progress=end`. A 30 s, 750-frame file (not committed) gave the same block with `frame=750`: `frame=` counts the
video packets; the HLS muxer reports no size, rate or output time (`N/A`, 0). Stderr is empty with `-v error -nostats`.
