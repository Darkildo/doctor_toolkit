#!/usr/bin/env bash
# Packs the SDK of native mods for their authors:
#   dist/doctor_toolkit-sdk-<version>.zip
# with the C header and the Rust crate (crates/doctor-toolkit-sdk), the
# drawing over the frame (crates/doctor-toolkit-overlay, with its two fonts of
# crates/doctor-toolkit-mods/fonts and their licences), the example in Rust
# and in C (examples/native-class), the module that skips cut-scenes
# (examples/skip-cutscene), its description and LICENSE, laid out as in
# the repository, plus a .sha256 file next to it.
#
# Usage: tools/package-sdk.sh
#
# Only files git knows go in. Needs python3.
set -euo pipefail
cd "$(dirname "$0")/.."
root=$(pwd)
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
name="doctor_toolkit-sdk-$version"

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
git ls-files -z -- crates/doctor-toolkit-sdk crates/doctor-toolkit-overlay examples/native-class \
    examples/skip-cutscene \
    crates/doctor-toolkit-mods/fonts/Oswald-Medium.ttf crates/doctor-toolkit-mods/fonts/Podkova-ExtraBold.ttf \
    crates/doctor-toolkit-mods/fonts/OFL-Oswald.txt crates/doctor-toolkit-mods/fonts/OFL-Podkova.txt \
    docs/analysis/asi-platform.md LICENSE rust-toolchain.toml |
    while IFS= read -r -d '' file; do
        mkdir -p "$stage/$name/$(dirname "$file")"
        cp -p "$file" "$stage/$name/$file"
    done

# The crates take their version and licence from the workspace.
{
    echo '[workspace]'
    echo 'members = ["crates/doctor-toolkit-sdk", "crates/doctor-toolkit-overlay"]'
    echo 'exclude = ["examples/native-class", "examples/skip-cutscene"]'
    echo 'resolver = "3"'
    echo
    sed -n '/^\[workspace.package\]/,/^$/p' Cargo.toml
} >"$stage/$name/Cargo.toml"

cat >"$stage/$name/README.txt" <<TXT
SDK of native mods for The Godfather II (PC 1.0.789.0), doctor_toolkit $version

A native mod is a 32-bit Windows DLL (.asi) that doctor_platform.asi, a file
of the same release, loads into the game and gives a table of functions: new
classes of game objects, Lua functions, messages, hooks, drawing over the
frame and input.

  crates/doctor-toolkit-sdk/include/doctor_sdk.h  the C header
  crates/doctor-toolkit-sdk                       the same for Rust
  crates/doctor-toolkit-overlay                   text and rectangles over the frame
  examples/native-class                           a mod in Rust and one in C
  examples/skip-cutscene                          a small one: Space skips a cut-scene
  docs/analysis/asi-platform.md                   how it works (in Russian)

Build the example (Linux, or any system with bash and MinGW):

  rustup target add i686-pc-windows-gnu
  examples/native-class/build.sh OUT

How a mod is packed for the mod manager: docs/mods.md of the program,
section 1.6. Licence: GPL-3.0-only (LICENSE); the fonts Oswald and Podkova:
SIL Open Font License (crates/doctor-toolkit-mods/fonts/OFL-*.txt).
TXT

mkdir -p dist
rm -f -- "dist/$name.zip"
python3 - "$stage" "$name" "$root/dist/$name.zip" <<'PY'
import os
import sys
import zipfile

stage, name, out = sys.argv[1:]
with zipfile.ZipFile(out, "w", zipfile.ZIP_DEFLATED, compresslevel=9) as z:
    for folder, dirs, files in os.walk(os.path.join(stage, name)):
        dirs.sort()
        for file in sorted(files):
            path = os.path.join(folder, file)
            z.write(path, os.path.relpath(path, stage).replace(os.sep, "/"))
PY
(cd dist && sha256sum "$name.zip" >"$name.zip.sha256")
echo "built dist/$name.zip ($(du -h "dist/$name.zip" | cut -f1))"
