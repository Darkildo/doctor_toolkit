#!/usr/bin/env bash
# The basic speed of the editor in one command: the first frame, the memory,
# a search, the build of one edit, the Project panel with 1, 10 and 100
# thousand entries.
#
# Usage: tools/baseline.sh GAME_DIR [OUT_FILE]
#
# Builds the editor (release) and measures it on GAME_DIR, which is only
# read. The numbers go to the screen and are added to OUT_FILE (default
# target/baseline.txt) as `NAME VALUE` lines under a line with the date and
# the commit, so two runs can be compared:
#
#   tools/baseline.sh "$GAME" && tools/baseline.sh --compare
#
# --compare prints the last two runs of OUT_FILE side by side.
#
# The window opens in an Xvfb of its own (memory only, nothing on the
# desktop); without Xvfb its part is left out. CARGO is the cargo to build
# with, RUN what a built program is started with (both may have arguments).
set -euo pipefail

root=$(dirname "$(dirname "$(realpath "$0")")")
cd "$root"

if [[ ${1:-} == --compare ]]; then
    out=${2:-target/baseline.txt}
    awk '
        /^# / { run++; title[run] = substr($0, 3); next }
        NF == 2 { if (!($1 in seen)) { seen[$1] = 1; names[++n] = $1 } value[run, $1] = $2 }
        END {
            if (run < 2) { print "baseline: two runs are needed" > "/dev/stderr"; exit 1 }
            print "before: " title[run - 1]; print "after:  " title[run]
            for (i = 1; i <= n; i++) {
                a = value[run - 1, names[i]]; b = value[run, names[i]]
                change = (a > 0 && b != "") ? sprintf("%+.0f %%", (b / a - 1) * 100) : ""
                printf "%-36s %12s %12s  %s\n", names[i], a, b, change
            }
        }' "$out"
    exit
fi

game=${1:?usage: tools/baseline.sh GAME_DIR [OUT_FILE] | --compare [OUT_FILE]}
out=${2:-target/baseline.txt}
read -r -a cargo <<<"${CARGO:-cargo}"
read -r -a run <<<"${RUN:-env}"
target=${CARGO_TARGET_DIR:-target}
work=$(mktemp -d)
xvfb=''
cleanup() {
    [[ -z $xvfb ]] || kill "$xvfb" 2>/dev/null || true
    rm -rf -- "$work"
}
trap cleanup EXIT

"${cargo[@]}" build --release -p doctor-toolkit-gui
"${cargo[@]}" build --release -p doctor-toolkit --example baseline
panel=$("${cargo[@]}" test --release -p doctor-toolkit-gui --no-run --message-format=json |
    python3 -c '
import json, sys
for line in sys.stdin:
    if line.startswith("{"):
        m = json.loads(line)
        if m.get("executable") and m["target"]["name"] == "doctor-toolkit-gui" and m["profile"]["test"]:
            print(m["executable"])')

# `baseline NAME VALUE` or `baseline NAME key=value VALUE` -> `NAME[.value] VALUE`.
lines() { sed -n 's/^\(test .* \.\.\. \)\?baseline //p' | sed 's/ [a-z]*=\([0-9]*\) /.\1 /'; }

"${run[@]}" "$target/release/examples/baseline" "$game" | lines >"$work/numbers"
"${run[@]}" "$panel" project_panel_baseline --ignored --nocapture | lines >>"$work/numbers"

if command -v Xvfb >/dev/null; then
    Xvfb -nolisten tcp -noreset -displayfd 3 -screen 0 1600x1000x24 3>"$work/display" >/dev/null 2>&1 </dev/null &
    xvfb=$!
    for _ in $(seq 100); do
        [[ ! -s $work/display ]] || break
        sleep 0.1
    done
    # Settings and the index cache of its own: the first start, then one
    # with the cache.
    for start in cold warm; do
        env -u WAYLAND_DISPLAY DISPLAY=":$(head -1 "$work/display")" \
            XDG_CACHE_HOME="$work/cache" XDG_CONFIG_HOME="$work/config" \
            XDG_STATE_HOME="$work/state" XDG_DATA_HOME="$work/data" \
            DOCTOR_TOOLKIT_GUI_PROFILE="$work/profile" DOCTOR_TOOLKIT_GUI_PROFILE_UNTIL=ready+60 \
            timeout 120 "${run[@]}" "$target/release/doctor-toolkit-gui" "$game" >"$work/log" 2>&1 </dev/null || true
        [[ -s $work/profile ]] || { echo "baseline: the editor wrote no profile:" >&2; tail -20 "$work/log" >&2; exit 1; }
        awk -v start="$start" '
            /^first frame/ { print "first_frame_ms." start, $3 }
            /^index / { print "index_ready_ms." start, $2 }
            /^ready / { print "ready_ms." start, $2 }
            /^peak resident MB/ { print "editor_peak_mb." start, $4 }' "$work/profile" >>"$work/numbers"
        rm -f -- "$work/profile"
    done
else
    echo "baseline: Xvfb is not installed; the window is not measured" >&2
fi

mkdir -p "$(dirname "$out")"
{
    echo "# $(date -u +%Y-%m-%dT%H:%MZ) $(git rev-parse --short HEAD)$(git diff --quiet HEAD -- crates || echo +changes)"
    cat "$work/numbers"
} | tee -a "$out"
