#!/usr/bin/env bash
# Linux. Compare the same game and its snapshot without opening a window.
# Usage: tools/bench/asset-database.sh GAME DATABASE [ZONE]
set -euo pipefail
if (( $# < 2 || $# > 3 )); then
    echo "usage: $0 GAME DATABASE [ZONE]" >&2
    exit 2
fi
root=$(cd "$(dirname "$0")/../.." && pwd)
bin=${CARGO_TARGET_DIR:-"$root/target"}/release
zone=${3:-gf2/cuba/local/watson/high}
export RAYON_NUM_THREADS=${RAYON_NUM_THREADS:-6}
export DOCTOR_TOOLKIT_GUI_BENCH_FRAMES=${DOCTOR_TOOLKIT_GUI_BENCH_FRAMES:-12}
export DOCTOR_TOOLKIT_GUI_BENCH="assets:$zone"
"$bin/doctor-toolkit" asset-db compare "$2" "$1"
for source in "$1" "$2"; do
    echo "Source $source"
    /usr/bin/time -f 'elapsed=%e s, peak RSS=%M KiB' "$bin/doctor-toolkit-gui" "$source"
done
