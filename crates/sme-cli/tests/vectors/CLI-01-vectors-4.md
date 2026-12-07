<!-- SPDX-License-Identifier: LGPL-2.1-or-later -->
<!-- Copyright (c) Stratos Contributors. See LICENSE in the project root. -->

# CLI-01 · Argument test vectors 4: edge cases

20 edge cases for the `sme` argument parser (CLI-01): quoting, stream specifiers, `-map` forms, boolean `-no` options,
time offsets, paths, and unknown or broken arguments. Each vector gives the **argument list** as the program receives it
(after the shell has removed its quotes), since `sme` takes an argument list and never a shell string (security.md).

**Expected result** is one of:
- `parse-ok`: the argument is in the subset of CLI-01 (CLI-R2 §8 grammar) and becomes a typed value;
- `fallback`: the argument is outside the subset or is malformed; the whole command goes unchanged to the configured
  FFmpeg (E-03), which produces its own result, exit code included (CLI-R2 §7.3). SME never invents an error for
  syntax it does not know.

Sources: [CLI-R2.md §3 (stream specifiers), §4 (`-map`), §5 (delimiters and quoting), §6 (`-no` options), §7 (unknown
options and exit codes), §8 (grammar scope)](../../docs/spikes/CLI-R2.md), and E-03 in [DECISIONS.md](../DECISIONS.md).

| # | Argument list | Expected | Reason / source |
|---|---|---|---|
| E01 | `-i in.mkv -map 0:v:0 -c:v copy -f null -` | parse-ok | Stream type and index (CLI-R2 §3.1, §8 `StreamType ":" StreamIndex`); `-f` (§8) |
| E02 | `-i in.mkv -map 0:a:0? -c:a copy out.mkv` | parse-ok | Trailing `?` (optional map, CLI-R2 §4.1 item 3) |
| E03 | `-i in.mkv -map 0 -map -0:s -c copy out.mkv` | parse-ok | Negative map (`-map -0:s`, Jellyfin's own form, CLI-R2 §4.1 item 1) |
| E04 | `-i in.mkv -filter_complex [0:v]scale=640:360[v] -map [v] out.mp4` | parse-ok | Filtergraph link label (CLI-R2 §4.1 item 2); the shell needs quotes, the list does not |
| E05 | `-i in.mkv -map 0:3 -c copy out.mkv` | parse-ok | Plain stream index with no type (CLI-R2 §3.1, §8 `StreamIndex`) |
| E06 | `-i in.mkv -map 0:m:language:eng -c copy out.mkv` | parse-ok | Metadata specifier `m:key:value` (CLI-R2 §3.1 and §3.2, `a:m:language:eng`) |
| E07 | `-i in.mkv -map 0:disp:default -c copy out.mkv` | fallback | `disp:` specifier is not in the CLI-01 subset (CLI-R2 §8 `StreamSpec`) |
| E08 | `-i in.mkv -map 0:g:0 -c copy out.mkv` | fallback | Stream-group specifier `g:` is not in the subset (CLI-R2 §3.1) |
| E09 | `-codec:a:0 aac -b:a:0 128k -ac 2` | parse-ok | Per-stream option with index (`StreamOption` with `StreamSpec`, §8) |
| E10 | `-codec:s:0 copy` | parse-ok | Subtitle stream type with index (`StreamType` `s`, §8) |
| E11 | `-filter_complex [0:v]scale=1280:720,format=yuv420p[v]` | parse-ok | FilterGraph is an opaque string to the parser (§8 `FilterGraph`); its content is not interpreted |
| E12 | `-vf subtitles=f='/data/a b.ass':charenc=UTF-8` | parse-ok | Quoted filter argument inside a FilterGraph (§8 `FilterArgs` with `QuotedString`); the path has a space |
| E13 | `-hls_segment_options movflags=+frag_discont+skip_sidx` | parse-ok | ParamList value (§8 `GeneralOutputOption`); the `+` flags are opaque |
| E14 | `-ss 00:00:02.500 -i in.mkv` | parse-ok | Time offset as an input option (§8 `InputOption`, `TimeOffset`) |
| E15 | `-nostdin -i in.mkv out.mkv` | parse-ok | Boolean `-no` prefix (CLI-R2 §6, §8 `BooleanNoOption`) |
| E16 | `-i "/media/Films/A B/in.mkv" -c copy out.mkv` | parse-ok | Path with spaces: one list element; the shell gives one argument, no quoting inside the list |
| E17 | `-i in.mkv -c copy -unknown_option 1 out.mkv` | fallback | Unrecognised option (CLI-R2 §7.1); FFmpeg exits with 8 (§7.3), so the fallback reproduces that |
| E18 | `-i in.mkv -c copy out.mkv -c` | fallback | Option with no value at the end (CLI-R2 §7.3: missing argument, FFmpeg exit 234) |
| E19 | `-i in.mkv -map 0:v:0?x -c copy out.mkv` | fallback | "Trailing garbage after stream specifier" (CLI-R2 §4.1 item 3): FFmpeg reports it |
| E20 | `-i - -c copy -f mpegts -` | fallback | Standard input as input (`-i -`) is not in the slice (CLI-R2 §8 uses stdin only for `-stdin` and `q`) |

## Counts

- `parse-ok`: 14 (E01–E06, E09–E16)
- `fallback`: 6 (E07, E08, E17–E20)

Each `fallback` line goes to the configured FFmpeg unchanged; a `parse-ok` line is a typed value and its route is decided
by the family (CLI-01-vectors-1 to -3).

## Uncertain

- E11 and E12: the parser treats FilterGraph as opaque; whether SME must check filter names is for CLI-01 to decide (the
  `parse-ok` here means "tokenised", not "valid").
- E07 and E08 are `fallback` by the subset in CLI-R2 §8; a later card may add the specifiers.
- E20 (stdin input) and E17 (unknown options) depend on the E-03 rule for stdin; a later card may move E20.
- Nothing was run: the expected results come from the grammar in CLI-R2 §8 and §7, not from a run of `sme` (none exists).
