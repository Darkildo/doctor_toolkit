#!/usr/bin/env bash
# Linux. Two immutable inputs. All output lives in a fresh temporary tree.
set -euo pipefail
if (( $# != 2 )); then
    echo "usage: $0 GAME OTHER_GAME" >&2
    exit 2
fi
root=$(cd "$(dirname "$0")/../.." && pwd)
bin=${CARGO_TARGET_DIR:-"$root/target"}/release/doctor-toolkit
tmp=$(mktemp -d)
trap 'rm -r -- "$tmp"' EXIT
export XDG_CACHE_HOME="$tmp/cache" XDG_STATE_HOME="$tmp/state"
export RAYON_NUM_THREADS=${RAYON_NUM_THREADS:-6}
library="$tmp/library"
project="$tmp/logic"
run_toolkit() {
    echo "$@"
    /usr/bin/time -f 'elapsed=%e s, peak RSS=%M KiB' "$bin" "$@"
}
run_toolkit asset-db library create "$library" base "$1"
run_toolkit asset-db library add "$library" other "$2"
run_toolkit asset-db library verify "$library"
du -ab "$library"
run_toolkit asset-db compare "$library/snapshots/base" "$1"
run_toolkit asset-db compare "$library/snapshots/other" "$2"
run_toolkit asset-db library gc "$library" --drop other
run_toolkit asset-db library gc "$library" --drop other --apply
run_toolkit asset-db compare "$library/snapshots/base" "$1"
run_toolkit project new "$library/snapshots/base" "$project" --database --logic
run_toolkit project status "$project" --verify
run_toolkit project build "$project"
for term in watson family голос don zz simgroup position DOES_NOT_EXIST_764324; do
    run_toolkit project search "$project" "$term" --limit 500 | tail -n 1
done
