#!/usr/bin/env bash
# The short run of every fuzz target (.github/workflows/fuzz.yml).
#
#   tools/fuzz-ci.sh OUT [SECONDS]
#
# Runs every target for SECONDS (10), also after one has failed. What failed
# goes into OUT, ready to be added to the repository:
#
#   OUT/fuzz/seeds/<target>/<input>   the inputs that failed, as new seeds
#   OUT/report.md                     the text of the issue, with what to do
#
# Exit code 1 when a target failed.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(pwd)
out=${1:?output directory}
seconds=${2:-10}
mkdir -p "$out"
out=$(cd "$out" && pwd)
work=$(mktemp -d)
trap 'rm -rf -- "$work"' EXIT

failed=()
while read -r target; do
    echo "::group::$target"
    mkdir -p "$work/$target"
    seeds=()
    [[ ! -d fuzz/seeds/$target ]] || seeds=("$root/fuzz/seeds/$target")
    if ! TMPDIR=$work cargo +nightly fuzz run -O "$target" "$work/$target" "${seeds[@]}" -- \
        -max_total_time="$seconds" -rss_limit_mb=2048 -malloc_limit_mb=512 -timeout=10; then
        failed+=("$target")
        echo "::error::fuzz target $target failed"
        if [[ -d fuzz/artifacts/$target ]]; then
            mkdir -p "$out/fuzz/seeds/$target"
            cp fuzz/artifacts/"$target"/* "$out/fuzz/seeds/$target/" || true
        fi
    fi
    echo "::endgroup::"
done < <(cargo +nightly fuzz list)

[[ ${#failed[@]} -gt 0 ]] || exit 0
run=${GITHUB_SERVER_URL:-https://github.com}/${GITHUB_REPOSITORY:-OWNER/NAME}/actions/runs/${GITHUB_RUN_ID:-RUN}
{
    echo "The fuzzers failed at commit \`$(git rev-parse --short HEAD)\`: [the run]($run)."
    echo
    for target in "${failed[@]}"; do
        echo "- \`$target\`"
        for input in "$out/fuzz/seeds/$target"/*; do
            [[ ! -f $input ]] || echo "  - \`fuzz/seeds/$target/$(basename "$input")\`"
        done
    done
    cat <<TXT

What to do, in a checkout of the repository:

1. Take the inputs, they unpack into \`fuzz/seeds\`:
   \`gh run download ${GITHUB_RUN_ID:-RUN} --name fuzz-failures --dir .\`
   (the artifact is kept for 90 days; \`report.md\` in it is this text).
2. Repeat the failure: \`cargo +nightly fuzz run -O TARGET fuzz/seeds/TARGET/INPUT\`.
3. Fix the reader and add a test of it with the input or its smallest part.
4. Commit the input with the fix: from then on every run begins with it.
5. Close this issue. While it is open, new failures come here as comments.

A target without an input above did not build or did not start: see the log of the run.
TXT
} >"$out/report.md"
cat "$out/report.md"
exit 1
