#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
#
# CONT-01: run `sme` and the reference FFmpeg build on the tiny fixtures and compare the results.
# Usage: scripts/ci/compare-sme.sh [REPO_ROOT] [REFERENCE_DIR]
#   REPO_ROOT      the SME checkout to build and read the fixtures from (default: the checkout this script is in)
#   REFERENCE_DIR  folder with the reference `ffmpeg` and `ffprobe` (default: $SME_REFERENCE_DIR, else the
#                  main checkout's tools/reference/jellyfin-ffmpeg-8.1.3-2)
# Writes target/compare-sme/<UTC time>-<pid>/report.md (git-ignored) and exits 1 when any row fails, 2 when the
# reference tools are missing or the build fails. scripts/check-all.sh skips this check when the reference is missing.
set -euo pipefail

# The last `-progress` block of a run (lines after the last `progress=continue`), without `speed=` and, when asked, the
# `out_time*` and `fps=` lines.
last_progress_block() {
    awk -v drop_time="${1:-}" '
        /^progress=continue$/ { n = 0; next }
        /^speed=/ { next }
        drop_time != "" && /^(out_time|fps=)/ { next }
        { lines[n++] = $0 }
        END { for (i = 0; i < n; i++) print lines[i] }'
}

SCRIPT_DIR="$(cd "$(dirname "${BASH_SOURCE[0]}")" && pwd)"
REPO_ROOT="$(cd "${1:-$SCRIPT_DIR/../..}" && pwd)"
REFERENCE_DIR="${2:-${SME_REFERENCE_DIR:-$REPO_ROOT/tools/reference/jellyfin-ffmpeg-8.1.3-2}}"
FFMPEG="$REFERENCE_DIR/ffmpeg"
FFPROBE="$REFERENCE_DIR/ffprobe"
FIXTURES="$REPO_ROOT/crates/sme-media/tests/fixtures"
GOLDEN_HLS="$REPO_ROOT/corpus/golden/fixtures-hls"

for tool in "$FFMPEG" "$FFPROBE"; do
    if [ ! -x "$tool" ]; then
        echo "error: reference tool not found or not executable: $tool" >&2
        exit 2
    fi
done

# 1. Build sme (release, locked)
if ! (cd "$REPO_ROOT" && cargo build --release --locked -q -p sme-cli); then
    echo "error: cargo build of sme-cli failed" >&2
    exit 2
fi
SME="$REPO_ROOT/target/release/sme"

RUN_ID="$(date -u +%Y%m%dT%H%M%SZ)-$$"
OUT="$REPO_ROOT/target/compare-sme/$RUN_ID"
mkdir -p "$OUT"
ROWS="$OUT/rows.tsv"
: > "$ROWS"

# Runs a command, writes its stdout and stderr to files, prints its exit code. Never aborts the script.
run_capture() {
    local stdout="$1" stderr="$2"
    shift 2
    local rc=0
    "$@" > "$stdout" 2> "$stderr" || rc=$?
    echo "$rc"
}

# Prints "served", "fallback" or "unknown" from the last line of an SME_REPORT file (written by sme once T27 lands).
served_mode() {
    if [ ! -s "$1" ]; then
        echo unknown
        return
    fi
    tail -n 1 "$1" | python3 -I -c 'import json, sys
try:
    print(json.loads(sys.stdin.read()).get("mode") or "unknown")
except ValueError:
    print("unknown")' || echo unknown
}

# compare MODE SME_FILE REF_FILE: prints "same", or the first difference, and exits 1 when they differ.
#   json  field by field (every leaf value by its path, in document order)
#   text  line by line
compare() {
    python3 -I - "$1" "$2" "$3" <<'PY'
import json
import sys

mode, first, second = sys.argv[1:4]


def read(path):
    with open(path, encoding="utf-8", errors="replace") as handle:
        return handle.read()


def leaves(value, path, out):
    if isinstance(value, dict) and value:
        for key, item in value.items():
            leaves(item, f"{path}.{key}" if path else key, out)
    elif isinstance(value, list) and value:
        for index, item in enumerate(value):
            leaves(item, f"{path}[{index}]", out)
    else:
        out.append((path or "$", json.dumps(value, sort_keys=True)))
    return out


def short(text):
    return text if len(text) <= 160 else text[:157] + "..."


if mode == "json":
    try:
        sme_leaves = leaves(json.loads(read(first)), "", [])
        ref_leaves = leaves(json.loads(read(second)), "", [])
    except ValueError as error:
        print(f"not JSON: {error}")
        sys.exit(1)
    sme_map, ref_map = dict(sme_leaves), dict(ref_leaves)
    for path, value in sme_leaves:
        if path not in ref_map:
            print(f"{path}: only in sme")
            sys.exit(1)
        if ref_map[path] != value:
            print(f"{path}: sme={short(value)} ref={short(ref_map[path])}")
            sys.exit(1)
    for path, _ in ref_leaves:
        if path not in sme_map:
            print(f"{path}: only in ref")
            sys.exit(1)
    print("same")
else:
    sme_lines, ref_lines = read(first).splitlines(), read(second).splitlines()
    for number, (sme_line, ref_line) in enumerate(zip(sme_lines, ref_lines), 1):
        if sme_line != ref_line:
            print(f"line {number}: sme={short(sme_line)!r} ref={short(ref_line)!r}")
            sys.exit(1)
    if len(sme_lines) != len(ref_lines):
        print(f"line count: sme={len(sme_lines)} ref={len(ref_lines)}")
        sys.exit(1)
    print("same")
PY
}

# The verdict of one check: VERDICT is pass or fail, DETAIL is one line.
VERDICT=""
DETAIL=""
set_result() {
    VERDICT="$1"
    DETAIL="$2"
}

# check_probe SME_EXIT REF_EXIT SME_JSON REF_JSON: byte for byte first; field by field when the bytes differ.
check_probe() {
    if [ "$1" != "$2" ]; then
        set_result fail "exit code: sme=$1 ref=$2"
        return
    fi
    if cmp -s "$3" "$4"; then
        set_result pass "byte-identical"
        return
    fi
    local msg
    if msg=$(compare json "$3" "$4"); then
        set_result pass "fields equal, bytes differ"
    else
        set_result fail "$msg"
    fi
}

# (PLAYLIST names the playlist file, index.m3u8 unless set; segments are *.mp4 or *.m4s.)
# check_hls SME_EXIT REF_EXIT SME_DIR REF_DIR SCRATCH: playlist as text, segments by ffprobe packets.
check_hls() {
    if [ "$1" != "$2" ]; then
        set_result fail "exit code: sme=$1 ref=$2"
        return
    fi
    if [ ! -f "$3/${PLAYLIST:-index.m3u8}" ] || [ ! -f "$4/${PLAYLIST:-index.m3u8}" ]; then
        set_result fail "${PLAYLIST:-index.m3u8} missing (sme: $([ -f "$3/${PLAYLIST:-index.m3u8}" ] && echo yes || echo no), ref: $([ -f "$4/${PLAYLIST:-index.m3u8}" ] && echo yes || echo no))"
        return
    fi
    local msg
    if ! msg=$(compare text "$3/${PLAYLIST:-index.m3u8}" "$4/${PLAYLIST:-index.m3u8}"); then
        set_result fail "playlist $msg"
        return
    fi
    if ! diff <(cd "$3" && ls -1) <(cd "$4" && ls -1) > /dev/null; then
        set_result fail "file list differs: sme=[$(cd "$3" && ls -1 | tr '\n' ' ')] ref=[$(cd "$4" && ls -1 | tr '\n' ' ')]"
        return
    fi
    # init.mp4 byte for byte, except the encoder tag the reference writes in moov/udta
    if [ -f "$3/init.mp4" ] && [ -f "$4/init.mp4" ] && ! python3 -I - "$3/init.mp4" "$4/init.mp4" <<'PY'
import sys

def strip(data):
    out, i = b"", 0
    while i < len(data):
        size = int.from_bytes(data[i:i + 4], "big")
        box = data[i:i + size]
        if data[i + 4:i + 8] == b"moov":
            kept, j = b"", 8
            while j < len(box):
                inner = int.from_bytes(box[j:j + 4], "big")
                if box[j + 4:j + 8] != b"udta":
                    kept += box[j:j + inner]
                j += max(inner, 8)
            box = (len(kept) + 8).to_bytes(4, "big") + b"moov" + kept
        out += box
        i += max(size, 8)
    return out

sys.exit(0 if strip(open(sys.argv[1], "rb").read()) == strip(open(sys.argv[2], "rb").read()) else 1)
PY
    then
        set_result fail "init.mp4 differs from the reference (beyond the encoder tag)"
        return
    fi
    local name sme_rc ref_rc count=0
    while IFS= read -r name; do
        case "$name" in
            *.mp4 | *.m4s) ;;
            *) continue ;;
        esac
        # A media segment has no moov box, so it is probed behind the init segment (as the golden packets.json is)
        sme_input="$3/$name"
        ref_input="$4/$name"
        if [ "$name" != init.mp4 ]; then
            cat "$3/init.mp4" "$3/$name" > "$5/sme-$name"
            cat "$4/init.mp4" "$4/$name" > "$5/ref-$name"
            sme_input="$5/sme-$name"
            ref_input="$5/ref-$name"
        fi
        sme_rc=$(run_capture "$5/packets-sme-$name.json" "$5/packets-sme-$name.err" \
            "$FFPROBE" -v error -show_packets -show_entries packet=stream_index,pts,dts,duration,size,flags \
            -of json "$sme_input")
        ref_rc=$(run_capture "$5/packets-ref-$name.json" "$5/packets-ref-$name.err" \
            "$FFPROBE" -v error -show_packets -show_entries packet=stream_index,pts,dts,duration,size,flags \
            -of json "$ref_input")
        if [ "$sme_rc" != "$ref_rc" ] || [ "$sme_rc" != 0 ]; then
            set_result fail "ffprobe $name: exit sme=$sme_rc ref=$ref_rc"
            return
        fi
        if ! msg=$(compare json "$5/packets-sme-$name.json" "$5/packets-ref-$name.json"); then
            set_result fail "packets $name: $msg"
            return
        fi
        count=$((count + 1))
    done < <(cd "$4" && ls -1)
    set_result pass "playlist equal, $count mp4 files, packets equal"
}

# 2. Fixtures: every tiny media file at the top of the fixtures folder
fail_count=0
pass_count=0
skip_count=0
for fixture in "$FIXTURES"/*.{mp4,mkv,mov,ts,webm}; do
    [ -f "$fixture" ] || continue
    name="$(basename "$fixture")"
    dir="$OUT/runs/$name"
    mkdir -p "$dir"

    # 2a. Probe: sme probe vs ffprobe, same arguments
    probe_args=(-v quiet -print_format json -show_format -show_streams "$fixture")
    sme_rc=$(run_capture "$dir/probe.sme.json" "$dir/probe.sme.err" \
        env SME_FFMPEG_PATH="$FFMPEG" SME_FFPROBE_PATH="$FFPROBE" SME_REPORT="$dir/probe.report" \
        "$SME" probe "${probe_args[@]}")
    ref_rc=$(run_capture "$dir/probe.ref.json" "$dir/probe.ref.err" "$FFPROBE" "${probe_args[@]}")
    check_probe "$sme_rc" "$ref_rc" "$dir/probe.sme.json" "$dir/probe.ref.json"
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "probe" "$(served_mode "$dir/probe.report")" "$VERDICT" "$DETAIL" >> "$ROWS"

    # 2b. Direct-stream HLS: only fixtures with a golden folder in corpus/golden/fixtures-hls/
    # (folder = file name with dots as underscores, or the file stem: h264_aac.mp4 -> h264_aac_mp4, h264_aac_fmp4.mp4 -> h264_aac_fmp4;
    # or, for the HEVC fixtures only, hevc_aac_mkv_jellyfin and jellyfin-hevc10_aac_mkv, and h264_aac_bf_44k_copy.mp4: jellyfin-<file name with dots as underscores>)
    golden=""
    for candidate in "${name//./_}" "${name%.*}" "${name//./_}_jellyfin" "$(printf %s "${name//./_}" | sed "s/^hevc/jellyfin-hevc/")" "jellyfin-${name//./_}"; do
        if [ -d "$GOLDEN_HLS/$candidate" ]; then
            golden="$candidate"
            break
        fi
    done
    if [ -z "$golden" ]; then
        set_result skipped "no HLS golden folder for this fixture"
        printf '%s\t%s\t%s\t%s\t%s\n' "$name" "hls" "unknown" "$VERDICT" "$DETAIL" >> "$ROWS"
        skip_count=$((skip_count + 1))
        continue
    fi
    hls_args=(-nostdin -y -i "$fixture" -map_metadata -1 -map_chapters -1 -threads 1  # the exact Jellyfin command (R1.3 §6): no -v, which the engine route does not accept
        -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled
        -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4
        -hls_fmp4_init_filename init.mp4 -hls_segment_filename 'seg%d.mp4'
        -hls_segment_options movflags=+frag_discont+skip_sidx -start_number 0
        -hls_playlist_type vod -hls_list_size 0 index.m3u8)
    mkdir -p "$dir/hls.sme" "$dir/hls.ref"
    sme_rc=$(cd "$dir/hls.sme" && run_capture "$dir/hls.sme.out" "$dir/hls.sme.err" \
        env SME_FFMPEG_PATH="$FFMPEG" SME_FFPROBE_PATH="$FFPROBE" SME_REPORT="$dir/hls.report" \
        "$SME" "${hls_args[@]}")
    ref_rc=$(cd "$dir/hls.ref" && run_capture "$dir/hls.ref.out" "$dir/hls.ref.err" "$FFMPEG" "${hls_args[@]}")
    check_hls "$sme_rc" "$ref_rc" "$dir/hls.sme" "$dir/hls.ref" "$dir"
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "hls ($golden)" "$(served_mode "$dir/hls.report")" "$VERDICT" "$DETAIL" >> "$ROWS"
done

# 2c. Direct-stream HLS with an input -ss and -start_number: MP4 and MOV fixtures, the cases of
# corpus/golden/fixtures-hls/README-seek.md plus one beyond the end
for seek_case in "h264_aac_gop.mp4 1.9 1" "h264_aac_gop.mp4 4 0" "h264_aac_gop.mp4 00:00:05.000 2" "h264_aac_gop.mp4 100 0" \
    "mp4_bframes.mp4 0.1 1" "mp4_editlist.mp4 0.1 1" "mov_qt.mov 0.1 1" "h264_aac_fmp4.mp4 0.1 1" \
    "h264_aac_gop.mkv 3 1" "h264_aac_gop.mkv 4 1" "h264_aac_gop.mkv 12 1" "h264_aac_gop_nocues.mkv 3 1" \
    "h264_aac_gop_nocues.mkv 0.1 1" "h264_aac.mkv 0.1 1"; do
    read -r name seek_ss seek_start <<< "$seek_case"
    fixture="$FIXTURES/$name"
    [ -f "$fixture" ] || continue
    dir="$OUT/runs/$name-ss$seek_ss"
    mkdir -p "$dir/hls.sme" "$dir/hls.ref"
    seek_args=(-nostdin -y -ss "$seek_ss" -i "$fixture" -map_metadata -1 -map_chapters -1 -threads 1
        -map 0:v:0 -map 0:a:0 -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled
        -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4
        -hls_fmp4_init_filename init.mp4 -hls_segment_filename 'seg%d.mp4'
        -hls_segment_options movflags=+frag_discont+skip_sidx -start_number "$seek_start"
        -hls_playlist_type vod -hls_list_size 0 index.m3u8)
    sme_rc=$(cd "$dir/hls.sme" && run_capture "$dir/hls.sme.out" "$dir/hls.sme.err" \
        env SME_FFMPEG_PATH="$FFMPEG" SME_FFPROBE_PATH="$FFPROBE" SME_REPORT="$dir/hls.report" \
        "$SME" "${seek_args[@]}")
    ref_rc=$(cd "$dir/hls.ref" && run_capture "$dir/hls.ref.out" "$dir/hls.ref.err" "$FFMPEG" "${seek_args[@]}")
    check_hls "$sme_rc" "$ref_rc" "$dir/hls.sme" "$dir/hls.ref" "$dir"
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "hls -ss $seek_ss -start_number $seek_start" "$(served_mode "$dir/hls.report")" "$VERDICT" "$DETAIL" >> "$ROWS"
done

# 2d. Stratos's direct-stream command (HlsCommandFactory): global -progress pipe:1, no -avoid_negative_ts and no
# -hls_segment_options, an event playlist, .m4s names, -output_ts_offset; goldens in corpus/golden/fixtures-hls/stratos-*
# fixture, input options, -output_ts_offset, -hls_time, -start_number
# The second variant is the hybrid Stratos is moving to: the same with Jellyfin's two settings
# (-avoid_negative_ts disabled, -hls_segment_options movflags=+frag_discont+skip_sidx), `-c:v:0`/`-c:a:0` and `segment-%d.m4s`.
for stratos_case in "stratos|h264_aac.mp4||0|6|0" "stratos|mp4_bframes.mp4||12.5|6|0" "stratos|mp4_editlist.mp4||0|6|0" \
    "stratos|mov_qt.mov||0|6|0" "stratos|h264_aac_gop.mp4||-1|4|0" "stratos|h264_aac_gop.mp4|-ss 4|0|6|2" \
    "stratos|h264_aac_gop.mp4|-ss 1.9|3|6|1" "stratos|h264_aac_fmp4.mp4||0|6|0" \
    "hybrid|h264_aac.mp4||0|6|0" "hybrid|mp4_bframes.mp4||12.5|6|0" "hybrid|mp4_editlist.mp4||0|6|0" \
    "hybrid|mov_qt.mov||0|6|0" "hybrid|h264_aac_gop.mp4||-1|4|0" "hybrid|h264_aac_gop.mp4|-ss 4|0|6|2" \
    "hybrid|h264_aac_gop.mp4|-ss 1.9|3|6|1" "hybrid|h264_aac_fmp4.mp4||0|6|0" \
    "stratos|h264_aac.mkv||0|6|0" "stratos|mkv_multi.mkv||0|6|0" "stratos|h264_aac_bf_44k.mkv||0|1|0" \
    "hybrid|h264_aac.mkv||0|6|0" "hybrid|mkv_multi.mkv||0|6|0" "hybrid|h264_aac_bf_44k.mkv||0|1|0" \
    "live|h264_aac.mp4||0|6|0" "live|mp4_bframes.mp4||12.5|6|0" "live|mov_qt.mov||0|6|0" \
    "live|h264_aac_gop.mp4|-ss 4|0|6|0" "live|h264_aac.mkv||0|6|0" "live|mkv_multi.mkv||0|6|0" \
    "live|h264_aac_bf_44k.mkv||0|1|0" \
    "stratos|h264_aac_gop.mkv|-ss 3|3|6|1" "stratos|h264_aac_gop_nocues.mkv|-ss 4|4|6|1" \
    "hybrid|h264_aac_gop.mkv|-ss 3|3|6|1" "hybrid|h264_aac_gop_nocues.mkv|-ss 12|12|6|1" \
    "live|h264_aac_gop.mkv|-ss 4|4|6|1" \
    "stratos|mkv_23976_p2.mkv||0|1|0" "hybrid|mkv_30_p2.mkv||0|1|0" "live|mkv_2997_b1.mkv||0|1|0" \
    "stratos|mkv_60_p2.mkv||0|1|0" "stratos|mkv_23976_p2.mkv|-ss 1.5|1.5|1|1" "hybrid|mkv_2997_b1.mkv|-ss 1|1|1|1" \
    "stratos|h264_ac3.mkv||0|6|0" "hybrid|h264_eac3.mkv||0|6|0" "live|h264_opus.mkv||0|6|0" \
    "stratos|h264_norestr_d1.mkv||0|1|0" "hybrid|h264_norestr_d2.mkv||0|1|0" "live|h264_norestr_d2.mkv||0|1|0" \
    "hybrid|h264_norestr_d1.mkv|-ss 1|1|1|1" "stratos|h264_norestr_late.mkv||0|1|0" \
    "stratos|h264_aac_bf_44k_copy.mp4||0|6|0" "hybrid|h264_aac_bf_44k_copy.mp4||0|6|0"; do
    IFS='|' read -r variant name in_opts offset hls_time start_n <<< "$stratos_case"
    fixture="$FIXTURES/$name"
    [ -f "$fixture" ] || continue
    dir="$OUT/runs/$variant-$name-${in_opts// /}-ofs$offset"
    mkdir -p "$dir/hls.sme" "$dir/hls.ref"
    codec=(-c:v copy -c:a copy); settings=(); segname="%d.m4s"
    if [ "$variant" = hybrid ]; then
        codec=(-c:v:0 copy -c:a:0 copy)
        settings=(-avoid_negative_ts disabled -hls_segment_options movflags=+frag_discont+skip_sidx)
        segname="segment-%d.m4s"
    fi
    playlist=main.m3u8
    live_args=()
    if [ "$variant" = live ]; then
        # Stratos's running line: absolute -map 0:0 -map 0:1, -sn, no -progress, an ffmpeg.m3u8 playlist
        playlist=ffmpeg.m3u8
        # shellcheck disable=SC2206
        live_args=(-hide_banner -nostdin -v error -y $in_opts -i "$fixture" -map 0:0 -map 0:1 -map_metadata -1
            -map_chapters -1 -sn -c:v copy -c:a copy -copyts -output_ts_offset "$offset" -max_muxing_queue_size 2048
            -f hls -hls_time "$hls_time" -hls_playlist_type event -hls_list_size 0 -hls_segment_type fmp4
            -hls_fmp4_init_filename init.mp4 -hls_segment_filename "file:SEGDIR/segment-%d.m4s"
            -start_number "$start_n" file:SEGDIR/ffmpeg.m3u8)
    fi
    # shellcheck disable=SC2206
    stratos_args=(-hide_banner -nostdin -v error -y -progress pipe:1 -nostats $in_opts -i "$fixture"
        -map 0:v:0 -map 0:a:0 "${codec[@]}" -map_metadata -1 -map_chapters -1 -copyts "${settings[@]}"
        -output_ts_offset "$offset"
        -max_muxing_queue_size 2048 -f hls -hls_time "$hls_time" -hls_playlist_type event -hls_list_size 0
        -hls_segment_type fmp4 -hls_fmp4_init_filename init.mp4 -hls_segment_filename "file:SEGDIR/$segname"
        -start_number "$start_n" file:SEGDIR/main.m3u8)
    [ "$variant" = live ] && stratos_args=("${live_args[@]}")
    sme_args=("${stratos_args[@]//SEGDIR/$dir/hls.sme}")
    ref_args=("${stratos_args[@]//SEGDIR/$dir/hls.ref}")
    sme_rc=$(cd "$dir/hls.sme" && run_capture "$dir/hls.sme.out" "$dir/hls.sme.err" \
        env SME_FFMPEG_PATH="$FFMPEG" SME_FFPROBE_PATH="$FFPROBE" SME_REPORT="$dir/hls.report" \
        "$SME" "${sme_args[@]}")
    ref_rc=$(cd "$dir/hls.ref" && run_capture "$dir/hls.ref.out" "$dir/hls.ref.err" "$FFMPEG" "${ref_args[@]}")
    PLAYLIST=$playlist check_hls "$sme_rc" "$ref_rc" "$dir/hls.sme" "$dir/hls.ref" "$dir"
    # The reference prints out_time=N/A and speed=N/A at the end of a run under a second (its scheduler has no decode
    # time left to report); sme prints 0. The files are compared in full, the progress block without those lines for the
    # two tiny Matroska fixtures.
    # Only the final block is compared, without its `speed=` line: the reference also writes `progress=continue` blocks
    # and a speed when a run takes longer than its 0.5 s report period, which depends on the machine's load, not on the
    # output (the gate failed on loaded machines, 2026-10-24).
    progress_filter='last_progress_block'
    case "$name" in h264_aac.mkv | mkv_multi.mkv | h264_ac3.mkv | h264_eac3.mkv | h264_opus.mkv) progress_filter="last_progress_block out_time" ;; esac
    # With -copyts the reference's out_time is the pts minus the pts of its first printed report (ffmpeg.c
    # print_report, `copy_ts_first_pts`): 0 when the final block is the only one, the run's length when a load-dependent
    # `progress=continue` block came first (failed 2026-10-25 at load 75 on mkv_23976_p2.mkv). sme prints one block, so
    # out_time is compared only when the reference printed one too. The same holds for fps: the reference prints
    # frames per wall-clock second once a run took more than a second (ffmpeg.c:619, `t > 1`), sme prints 0.00.
    if grep -q '^progress=continue$' "$dir/hls.ref.out"; then progress_filter="last_progress_block out_time"; fi
    # A run just over a second prints a real fps in its only block, without a `progress=continue` block first
    # (failed 2026-10-29 at load 50 on h264_aac_bf_44k.mkv: fps=57.27 against sme's 0.00).
    if last_progress_block < "$dir/hls.ref.out" | grep -q '^fps=' && ! last_progress_block < "$dir/hls.ref.out" | grep -qx 'fps=0.00'; then
        progress_filter="last_progress_block out_time"
    fi
    if [ "$VERDICT" = pass ] && ! cmp -s <($progress_filter < "$dir/hls.sme.out") <($progress_filter < "$dir/hls.ref.out"); then
        set_result fail "progress output differs"
    fi
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "$variant ${in_opts:+$in_opts }ofs $offset n $start_n" "$(served_mode "$dir/hls.report")" "$VERDICT" "$DETAIL" >> "$ROWS"
done

# 2e. Direct-stream HLS with other audio indexes: Jellyfin command with -map 0:a:<n>
for audio_case in "h264_two_audio_aac.mp4 1" "mkv_multi.mkv 1"; do
    read -r name audio_idx <<< "$audio_case"
    fixture="$FIXTURES/$name"
    [ -f "$fixture" ] || continue
    dir="$OUT/runs/$name-a$audio_idx"
    mkdir -p "$dir/hls.sme" "$dir/hls.ref"
    hls_args=(-nostdin -y -i "$fixture" -map_metadata -1 -map_chapters -1 -threads 1
        -map 0:v:0 -map "0:a:$audio_idx" -codec:v:0 copy -codec:a:0 copy -copyts -avoid_negative_ts disabled
        -max_muxing_queue_size 2048 -f hls -max_delay 5000000 -hls_time 6 -hls_segment_type fmp4
        -hls_fmp4_init_filename init.mp4 -hls_segment_filename 'seg%d.mp4'
        -hls_segment_options movflags=+frag_discont+skip_sidx -start_number 0
        -hls_playlist_type vod -hls_list_size 0 index.m3u8)
    sme_rc=$(cd "$dir/hls.sme" && run_capture "$dir/hls.sme.out" "$dir/hls.sme.err" \
        env SME_FFMPEG_PATH="$FFMPEG" SME_FFPROBE_PATH="$FFPROBE" SME_REPORT="$dir/hls.report" \
        "$SME" "${hls_args[@]}")
    ref_rc=$(cd "$dir/hls.ref" && run_capture "$dir/hls.ref.out" "$dir/hls.ref.err" "$FFMPEG" "${hls_args[@]}")
    check_hls "$sme_rc" "$ref_rc" "$dir/hls.sme" "$dir/hls.ref" "$dir"
    printf '%s\t%s\t%s\t%s\t%s\n' "$name" "hls -map 0:a:$audio_idx" "$(served_mode "$dir/hls.report")" "$VERDICT" "$DETAIL" >> "$ROWS"
done

while IFS=$'\t' read -r _ _ _ verdict _; do
    case "$verdict" in
        pass) pass_count=$((pass_count + 1)) ;;
        fail) fail_count=$((fail_count + 1)) ;;
    esac
done < "$ROWS"

# 3. Report
{
    echo "# CONT-01 run $RUN_ID"
    echo
    echo "- sme: commit $(git -C "$REPO_ROOT" rev-parse --short HEAD) (\`cargo build --release --locked -p sme-cli\`)"
    echo "- reference: $("$FFMPEG" -version | sed -n 1p) in \`$REFERENCE_DIR\`"
    echo "- rows: $(wc -l < "$ROWS"); pass $pass_count, fail $fail_count, skipped $skip_count"
    echo
    echo "| Fixture | Command | Served or fallback | Result | First difference |"
    echo "|---|---|---|---|---|"
    while IFS=$'\t' read -r fixture command mode verdict detail; do
        printf '| %s | %s | %s | %s | %s |\n' "$fixture" "$command" "$mode" "$verdict" "${detail//|/\\|}"
    done < "$ROWS"
} > "$OUT/report.md"

echo "report: $OUT/report.md"
echo "pass $pass_count, fail $fail_count, skipped $skip_count"
[ "$fail_count" -eq 0 ]
