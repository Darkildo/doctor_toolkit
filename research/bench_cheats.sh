#!/usr/bin/env bash
# The developer menu on the bench (PLAN-cheats.md, stage 125): opens every
# page of doctor_cheats.asi in a level, takes a picture of each and says
# whether the game went on without an exception; what the pages show is for
# the eye.
#
#   research/bench_cheats.sh SHADOW OUT
#
# SHADOW is a shadow copy of the game with doctor_platform.asi and
# doctor_cheats.asi in scripts/ and the live module installed (`doctor-toolkit
# live install SHADOW --writes --port N "--cmd-txt=-stream gf2 queens"`).
# Nothing is changed in the game but "Its compound calls men of" of the second
# family, there and back; nothing goes into a save. The whole session holds
# the lock of the shared bench (BENCH_LOCK).
#
# What changes a save is checked by hand: change, `live send
# cp_do_autosave_now --yes`, load the save again (docs/analysis/game-bench.md
# §90).
set -euo pipefail
shadow=${1:?shadow}
out=${2:?output directory}
here=$(cd "$(dirname "$0")/.." && pwd)
t=${DOCTOR_TOOLKIT:-doctor-toolkit}
lock=${BENCH_LOCK:?BENCH_LOCK: the lock file of the shared bench}
export SERVER=xvfb DXVK=${DXVK:-1} WINEDLLOVERRIDES=${WINEDLLOVERRIDES:-dinput8=n,b}
# Shorter presses fall between two frames of the integrated graphics.
export HOLD=${HOLD:-0.12} GAP=${GAP:-0.12}
unset DISPLAY

bench() { "$here/tools/game-bench.sh" do "$out" "$@" >/dev/null; }
# press KEY [TIMES]
press() {
    local i keys=()
    for ((i = 0; i < ${2:-1}; i++)); do keys+=("$1"); done
    bench key "${keys[@]}"
    sleep 0.5
}
# page NAME: a picture of the page that is open, then back
page() {
    bench shot "$1"
    press Escape
}

mkdir -p "$out"
exec 9>"$lock"
flock 9
trap '"$here/tools/game-bench.sh" stop "$out" || true' EXIT
"$here/tools/game-bench.sh" start "$shadow" "$out"
for ((i = 0; ; i++)); do
    "$t" live status --game "$shadow" 2>/dev/null | grep -q 'player: present' && break
    ((i < 60)) || { echo "bench_cheats: no level in 2 minutes" >&2; exit 1; }
    sleep 2
done
sleep 8

press grave
bench shot 0-menu
press Return && page 1-player
press Down && press Return && page 2-weapons
press Down && press Return
press Down 10 && press Return && page 3-replace
page 3-crew
press Down && press Return
press Right # the second rival
press Down 6 && press Left && bench shot 4-compound && press Right
press Down && press Return && page 4-men
press Down && press Return && page 4-turns
press Down && press Return && page 4-favours
page 4-families
press Escape
sleep 2
bench shot 5-closed

failed=0
"$t" live status --game "$shadow" | grep -q 'player: present' || failed=1
if grep -a -i -E 'unhandled|page fault' "$out/wine.log"; then failed=1; fi
grep -a doctor_cheats "$shadow/scripts/doctor_platform.log" || failed=1
echo "bench_cheats: $([[ $failed == 0 ]] && echo passed || echo FAILED), pictures in $out"
exit "$failed"
