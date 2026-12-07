<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Subtitle files and the reference's SubRip output
Hand-written and generated text subtitle files (`<format>/<name>.<ext>`), made by a script; every file is small
(under 64 KiB) and owned by this project. For each the reference (jellyfin-ffmpeg 8.1.3-1) was run as Jellyfin runs it,
`ffmpeg -y -i <file> -c:s srt <out>.srt`, and again with `-sub_charenc UTF-8`:

- `<name>.expected` / `<name>.expected_utf8`: the output file, byte for byte;
- `<name>.refused` / `<name>.refused_utf8`: the reference failed (an unreadable file, no events), so the engine must not serve it.

`tests/to_srt.rs` converts every file with `sme_media::subtitles::to_srt`: what is served must equal the expected file; what is
not proven (markup, entities, edge spaces, odd timings, a last cue without an end) is left to the reference. `microdvd/` and
`sami/` are copies of earlier fixtures with the new answers. The files in this folder are byte-exact (line ends
included), hence the `binary` attribute in `.gitattributes`.
