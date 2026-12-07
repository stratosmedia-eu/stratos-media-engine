<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Program-stream fixtures

Generated with `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg`:

```sh
ffmpeg -hide_banner -loglevel error -f lavfi -i testsrc2=size=64x64:rate=25 -f lavfi -i sine=frequency=1000:sample_rate=48000 -t 0.2 -c:v mpeg2video -c:a ac3 -b:a 96k -f vob -y test.vob
ffmpeg -hide_banner -loglevel error -f lavfi -i testsrc2=size=64x64:rate=25 -f lavfi -i sine=frequency=1000:sample_rate=44100 -t 0.2 -c:v mpeg1video -c:a mp2 -b:a 96k -f mpeg -y test.mpg
```

Reference `ffprobe -v error -show_entries stream=index,id,codec_name -show_entries packet=stream_index,pts,dts -show_packets -of compact <file>` reports: VOB video `0x1e0` mpeg2video PTS/DTS 48600/45000, audio `0x80` ac3 48120/48120; MPEG video `0x1e0` mpeg1video 48600/45000, audio `0x1c0` mp2 47618/47618. Video codec requires payload probing, which is outside this header-only module. Each file is 14,336 bytes.
