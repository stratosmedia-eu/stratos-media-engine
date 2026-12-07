<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Golden HLS playlists as JSON

Every golden playlist (`corpus/golden/hls*/**/*.m3u8`, 17 files) parsed into its tags and attributes. File names are
`<folder>__<item>.json`, for example `hls__h264_aac_mp4.json` (the `hls-seek` and `hls-transcode` folders have their own
item names). Each file has `tags` (in order, with the line number and the raw line; `EXT-X-MAP` and the attributes of
other tags as a dict; `EXTINF` as duration and title), `uris` (segment lines, with the line of their `EXTINF`), and
`errors` (empty for all 17: every file starts with `#EXTM3U`).

Used by the tests on playlists. The parser is a small reader for these files (not committed).
