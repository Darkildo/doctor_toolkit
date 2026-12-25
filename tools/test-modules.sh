#!/usr/bin/env bash
# Tests the in-game modules (stage 80 and later): 32-bit Windows DLLs outside
# the workspace, so `cargo test --workspace` leaves them out.
#
#   tools/test-modules.sh                 lints and runs the tests; on Linux the
#                                         tests of Windows code run under Wine,
#                                         in a prefix of their own and without
#                                         a display
#   tools/test-modules.sh --collect DIR   lints, builds the tests and puts the
#                                         programs into DIR to run them on
#                                         Windows (CI does)
#
# The tests need neither the game nor Direct3D: they call the code of the
# modules with devices, buffers and folders of their own.
#
# Needs: rustup target add i686-pc-windows-gnu; i686-w64-mingw32-gcc; Wine
# (without --collect).
set -euo pipefail
root=$(cd "$(dirname "$0")/.." && pwd)
target=i686-pc-windows-gnu
modules=(live render crash platform cheats)
collect=
if [[ ${1:-} == --collect ]]; then
    collect=${2:?output directory}
    mkdir -p "$collect"
    collect=$(cd "$collect" && pwd)
elif [[ $# -gt 0 ]]; then
    echo "usage: tools/test-modules.sh [--collect DIR]" >&2
    exit 2
fi
cd "$root"
if ! rustup target list --installed 2>/dev/null | grep -qx "$target"; then
    echo "test-modules: the Rust target $target is missing: rustup target add $target" >&2
    exit 1
fi
if ! command -v i686-w64-mingw32-gcc >/dev/null; then
    echo "test-modules: the MinGW linker i686-w64-mingw32-gcc is missing (package gcc-mingw-w64-i686 or mingw32-gcc)" >&2
    exit 1
fi

export CARGO_TARGET_DIR=$root/target/module-tests
export CARGO_TARGET_I686_PC_WINDOWS_GNU_LINKER=i686-w64-mingw32-gcc
if [[ -z $collect ]]; then
    command -v wine >/dev/null || { echo "test-modules: Wine is missing" >&2; exit 1; }
    export CARGO_TARGET_I686_PC_WINDOWS_GNU_RUNNER=wine
    export WINEPREFIX=$CARGO_TARGET_DIR/wineprefix WINEDEBUG=-all
    unset DISPLAY WAYLAND_DISPLAY
    mkdir -p "$WINEPREFIX"
fi

manifests=(crates/doctor-toolkit-loader/Cargo.toml examples/native-class/Cargo.toml examples/skip-cutscene/Cargo.toml)
for module in "${modules[@]}"; do
    manifests+=("crates/doctor-toolkit-$module-asi/Cargo.toml")
done
for manifest in "${manifests[@]}"; do
    echo "== $manifest"
    cargo fmt --manifest-path "$manifest" --check
    cargo clippy --locked --all-targets --target "$target" --manifest-path "$manifest" -- -D warnings
    if [[ -z $collect ]]; then
        cargo test --locked --target "$target" --manifest-path "$manifest"
    else
        cargo test --locked --no-run --message-format=json --target "$target" --manifest-path "$manifest" |
            python3 -c '
import json, shutil, sys
for line in sys.stdin:
    try:
        m = json.loads(line)
    except ValueError:
        continue
    if m.get("reason") == "compiler-message":
        print(m["message"].get("rendered") or "", file=sys.stderr)
    exe = m.get("executable")
    if exe and m.get("profile", {}).get("test"):
        print(shutil.copy(exe, sys.argv[1]))
' "$collect"
    fi
done
# The menu, the settings and the texts of the developer menu do not depend on
# Windows: also with the tools of this machine.
echo "== developer menu on this machine"
cargo test --locked --manifest-path crates/doctor-toolkit-cheats-asi/Cargo.toml
