#!/usr/bin/env bash
# The module that lets the player skip in-engine cut-scenes.
#
#   examples/skip-cutscene/build.sh OUT
#
# Builds OUT/doctor_skip_cutscene.asi. Put it into a mod with
#
#   doctor-toolkit mod-build … --native OUT/doctor_skip_cutscene.asi
#
# (`native` of the MCP tool mod_build): the mod manager installs it together
# with doctor_platform.asi after the player agrees to the code of the mod.
# What was checked in the game: docs/analysis/game-bench.md §79.
#
# Needs: rustup target add i686-pc-windows-gnu; i686-w64-mingw32-gcc.
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
root=$(cd "$here/../.." && pwd)
out=${1:?output directory}
target=i686-pc-windows-gnu
mkdir -p "$out"
out=$(cd "$out" && pwd)
# cargo and rustup look at rust-toolchain.toml of the current folder.
cd "$root"
CARGO_TARGET_I686_PC_WINDOWS_GNU_LINKER=i686-w64-mingw32-gcc \
    cargo build --release --target "$target" \
    --manifest-path "$here/Cargo.toml" \
    --target-dir "$root/target/example-skip-cutscene"
cp "$root/target/example-skip-cutscene/$target/release/doctor_skip_cutscene.dll" "$out/doctor_skip_cutscene.asi"
echo "built: $out/doctor_skip_cutscene.asi"
