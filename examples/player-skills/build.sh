#!/usr/bin/env bash
# The module of the mod "Player skills".
#
#   examples/player-skills/build.sh OUT
#
# Builds OUT/doctor_player_skills.asi. make.sh makes the mod of it.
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
# No paths of the machine that builds it in the module.
remap="--remap-path-prefix=$root=doctor_toolkit --remap-path-prefix=${CARGO_HOME:-$HOME/.cargo}=cargo"
remap="$remap --remap-path-prefix=$(rustc --print sysroot)=rust"
CARGO_TARGET_I686_PC_WINDOWS_GNU_LINKER=i686-w64-mingw32-gcc \
CARGO_TARGET_I686_PC_WINDOWS_GNU_RUSTFLAGS="$remap" \
    cargo build --release --target "$target" \
    --manifest-path "$here/Cargo.toml" \
    --target-dir "$root/target/example-player-skills"
cp "$root/target/example-player-skills/$target/release/doctor_player_skills.dll" "$out/doctor_player_skills.asi"
echo "built: $out/doctor_player_skills.asi"
