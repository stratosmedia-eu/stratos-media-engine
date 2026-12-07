#!/usr/bin/env bash
# SPDX-License-Identifier: LGPL-2.1-or-later
# Copyright (c) Stratos Contributors. See LICENSE in the project root.
#
# Runs local verification checks (Cargo, .NET, Python CI gates and script tests).
# Usage: scripts/check-all.sh [--quick] [--links] [--fate]
#   --quick, -q   Skip dotnet test, cargo deny check and the comparison with the reference build
#   --links       Also probe http(s) links in the checked specs and spike files (needs network)
#   --fate        Also run FFmpeg's FATE cases against sme (FATE-01; opt-in, fetches its samples on first use)
set -euo pipefail

REPO_ROOT="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$REPO_ROOT"

quick=false
links=false
fate=false
for arg in "$@"; do
    case "$arg" in
        --quick|-q)
            quick=true
            ;;
        --links)
            links=true
            ;;
        --fate)
            fate=true
            ;;
        --help|-h)
            echo "Usage: scripts/check-all.sh [--quick] [--links] [--fate]"
            echo "Runs local verification checks (Cargo, .NET, Python CI gates, script tests, citations)."
            echo "  --quick, -q   Skip dotnet test, cargo deny check and the comparison with the reference build"
            echo "  --links       Also probe http(s) links in the checked spec and spike files (needs network)"
            echo "  --fate        Also run FFmpeg's FATE cases against sme (opt-in; downloads its samples once, scripts/corpus/fate.py)"
            exit 0
            ;;
        *)
            echo "error: unknown argument: $arg" >&2
            echo "Usage: scripts/check-all.sh [--quick] [--links] [--fate]" >&2
            exit 1
            ;;
    esac
done

passed=0
failed=0
skipped=0

tmp_log="$(mktemp)"
trap 'rm -f "$tmp_log"' EXIT INT TERM

run_check() {
    local label="$1"
    shift
    if "$@" > "$tmp_log" 2>&1; then
        printf "%-7s %s\n" "ok" "$label"
        passed=$((passed + 1))
    else
        printf "%-7s %s\n" "FAILED" "$label"
        tail -n 25 "$tmp_log" | sed 's/^/  /'
        failed=$((failed + 1))
    fi
}

skip_check() {
    local label="$1"
    local reason="${2:-quick}"
    printf "%-7s %s (--%s)\n" "skip" "$label" "$reason"
    skipped=$((skipped + 1))
}

# 1. Cargo fmt, build, test, clippy
run_check "cargo fmt" cargo fmt --check
run_check "cargo build" cargo build
run_check "cargo test" cargo test
run_check "cargo clippy" cargo clippy --all-targets -- -D warnings
# The fuzz crate is outside the workspace (nightly to run); check on stable that its targets still compile.
run_check "cargo check fuzz" cargo check --locked --quiet --manifest-path fuzz/Cargo.toml --target-dir target/fuzz-check

# 2. Cargo deny (skipped on --quick)
if [ "$quick" = true ]; then
    skip_check "cargo deny check" "quick"
else
    run_check "cargo deny check" cargo deny check
fi

# 3. .NET build and test
run_check "dotnet build" dotnet build StratosMedia.Engine.slnx -v q
if [ "$quick" = true ]; then
    skip_check "dotnet test" "quick"
else
    run_check "dotnet test" dotnet test --solution StratosMedia.Engine.slnx
fi

# 3b. Native AOT smoke (T70, Stratos D-43): publish the managed API with PublishAot (trim and AOT warnings fail) and run it.
# Skipped with its reason when the platform is not linux-x64 or no C linker driver (clang or gcc) is installed.
aot_smoke() {
    local out status=0
    out="$(mktemp -d)"
    dotnet publish tests/StratosMedia.Engine.AotSmoke -c Release -r linux-x64 -o "$out" -v q &&
        "$out/StratosMedia.Engine.AotSmoke" || status=$?
    rm -rf "$out"
    return "$status"
}
if [ "$quick" = true ]; then
    skip_check "aot smoke (T70)" "quick"
elif [ "$(uname -s)-$(uname -m)" != "Linux-x86_64" ]; then
    skip_check "aot smoke (T70): needs linux-x64" "not linux-x64"
elif ! command -v clang > /dev/null && ! command -v gcc > /dev/null; then
    skip_check "aot smoke (T70): no clang or gcc for the native AOT link" "no linker"
else
    run_check "aot smoke (T70)" aot_smoke
fi

# 4. CI gates
run_check "check-headers" python3 -I scripts/ci/check-headers.py .
run_check "check-abi" python3 -I scripts/ci/check-abi.py .
run_check "check-licenses" python3 -I scripts/ci/check-licenses.py .
run_check "progress" python3 -I scripts/ci/progress.py --check .

# 5. Unit test scripts
while IFS= read -r test_script; do
    [ -n "$test_script" ] || continue
    run_check "$test_script" python3 -I "$test_script"
done < <(find scripts -type f -name "test_*.py" | sort)

# 6. sme against the reference build (CONT-01): skipped on --quick or when the reference is not on this machine
reference_dir="${SME_REFERENCE_DIR:-$REPO_ROOT/tools/reference/jellyfin-ffmpeg-8.1.3-2}"
if [ -z "${SME_REFERENCE_DIR:-}" ] && [ ! -x "$reference_dir/ffmpeg" ]; then
    # tools/reference/ is git-ignored: in a worktree it is taken from the main checkout.
    common_dir="$(git rev-parse --path-format=absolute --git-common-dir 2>/dev/null || true)"
    [ -n "$common_dir" ] && reference_dir="$(dirname "$common_dir")/tools/reference/jellyfin-ffmpeg-8.1.3-2"
fi
if [ "$quick" = true ]; then
    skip_check "compare-sme (CONT-01)" "quick"
elif [ ! -x "$reference_dir/ffmpeg" ] || [ ! -x "$reference_dir/ffprobe" ]; then
    skip_check "compare-sme (CONT-01): reference build not found ($reference_dir)" "no reference"
else
    run_check "compare-sme (CONT-01)" bash scripts/ci/compare-sme.sh "$REPO_ROOT" "$reference_dir"
fi

# 6b. FATE (FATE-01, opt-in: not part of the push gate, run before each build mailed to Stratos, E-27).
if [ "$fate" = true ]; then
    run_check "fate (FFmpeg regression cases)" python3 -I scripts/corpus/fate.py
    tail -n 1 "$tmp_log" | sed 's/^/        /'
else
    skip_check "fate (FFmpeg regression cases)" "fate off"
fi

# 7. Citations in the specs and spike files (workshop checkout only; the public copy has neither).
if [ -x scripts/review/citations.sh ]; then
    citation_args=()
    [ "$links" = true ] && citation_args+=(--links)
    run_check "check-citations" bash scripts/review/citations.sh "${citation_args[@]}"
else
    skip_check "check-citations" "not in this checkout"
fi

# 8. The public copy (workshop checkout only): no internal names, task ids or paths in the published files.
if [ -f scripts/release/public_export.py ]; then
    run_check "public-export check" python3 -I scripts/release/public_export.py check .
else
    skip_check "public-export check" "not in this checkout"
fi

# Summary
echo "----------------------------------------"
if [ "$failed" -eq 0 ]; then
    echo "Summary: all checks passed ($passed passed, $skipped skipped)."
    exit 0
else
    echo "Summary: $failed failed, $passed passed, $skipped skipped."
    exit 1
fi
