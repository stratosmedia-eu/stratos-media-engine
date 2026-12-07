<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# ID3v2 text-frame fixtures

Generated with the pinned `tools/reference/jellyfin-ffmpeg-8.1.3-1/ffmpeg` using:

```sh
ffmpeg -hide_banner -loglevel error -f lavfi -i sine=frequency=1000:sample_rate=44100 -t 0.15 -c:a libmp3lame -b:a 64k -id3v2_version 3 -metadata title='Sample title' -metadata artist='Sample artist' -metadata album='Sample album' -metadata genre='Rock' -metadata comment='Sample comment' -metadata custom_key='custom value' -y v23.mp3
ffmpeg -hide_banner -loglevel error -f lavfi -i sine=frequency=1000:sample_rate=44100 -t 0.15 -c:a libmp3lame -b:a 64k -id3v2_version 4 -metadata title='Sample title' -metadata artist='Sample artist' -metadata album='Sample album' -metadata genre='(17)' -metadata comment='Sample comment' -metadata custom_key='custom value' -y v24.mp3
```

Reference `ffprobe -v error -show_entries format_tags -of json <file>` reports title `Sample title`, artist `Sample artist`, album `Sample album`, genre `Rock`, comment `Sample comment`, custom_key `custom value`, encoder `Lavf62.12.103` for both. Each file is 1,873 bytes.
