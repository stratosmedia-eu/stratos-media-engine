<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# Keyframe probe goldens (CLI-07)

The reference ffprobe's output (jellyfin-ffmpeg 8.1.3-2) for Jellyfin's keyframe probe line (V13) on committed fixtures
of `crates/sme-media/tests/fixtures/`, one file per fixture, named `<fixture>.csv`:

```bash
ffprobe -fflags +genpts -v error -skip_frame nokey -show_entries format=duration -show_entries stream=duration \
  -show_entries packet=pts_time,flags -select_streams v -of csv <fixture>
```

`crates/sme-cli/tests/keyframe_probe.rs` checks that `sme` prints exactly these bytes.
