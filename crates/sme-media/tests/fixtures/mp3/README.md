<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# MPEG audio fixtures

`mp3_mono_22050.mp3` (1,272 bytes) was generated with the pinned Jellyfin FFmpeg 8.1.3 tool:

```sh
tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg -nostdin -y -v error -fflags +bitexact -flags:a +bitexact \
  -f lavfi -i sine=frequency=440:sample_rate=22050:duration=0.2 -ac 1 -c:a libmp3lame -b:a 32k -f mp3 \
  crates/sme-media/tests/fixtures/mp3/mp3_mono_22050.mp3
```

FFprobe 8.1.3-Jellyfin reports 22,050 Hz, mono, 32,000 bit/s; the first packet starts at byte 227 and is 104
bytes. The parser test compares these fields with the MPEG header and also checks the existing `mp3_stereo.mp3`
fixture (44,100 Hz, stereo, 64,000 bit/s, first packet at byte 253, 208 bytes). The packet offsets matter because
ID3 tag bytes can contain false MPEG sync patterns.

`id3v2_4_footer.mp3` (810 bytes) is an ID3v2.4 tag with the footer flag (0x10) and a 10-byte footer
after the tag size, followed by a short MP3 with no tag. Made by `python3 -I make.py <reference ffmpeg>
<output>` (the audio comes from the reference build's `ffmpeg`, lavfi sine, `libmp3lame`, `-id3v2_version 0`). Its
ffprobe golden is `corpus/golden/fixtures-ffprobe/id3v2_4_footer.mp3.json`.
