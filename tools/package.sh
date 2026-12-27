#!/usr/bin/env bash
# Builds the release package for Windows or macOS (Linux: tools/release.sh):
#   dist/doctor_toolkit-<version>-windows-x86_64.zip
#   dist/doctor_toolkit-<version>-macos-<arch>.tar.gz
# with doctor-toolkit, doctor-toolkit-gui, open-mod-manager, README,
# LICENSE, the documentation and BUILD-INFO.txt, plus a .sha256 file next to
# it; the Python module as a wheel (when maturin is installed) and the Blender
# add-on as an extension package with that wheel inside
# (dist/doctor_toolkit_blender-<version>-<platform>.zip, also in blender/ of
# the archive); and open-mod-manager-<version>-<os>-<arch> (.zip/.tar.gz) with Open
# Mod Manager alone. Run on the system the package is for (the release workflow does);
# Git Bash on Windows.
#
# Usage: tools/package.sh [--skip-build]
#
# The in-game modules (32-bit Windows files, made on Linux by the
# tools/build-*-module.sh scripts) go into both archives next to the programs,
# which look for them there: without them a start straight into a level leaves
# the player standing. MODULES_DIR names their folder, and then every one has
# to be in it; without it those of target/live are taken.
#
# The binaries are built with the `dist` profile (thin LTO, one codegen unit,
# stripped). macOS binaries are not signed: Gatekeeper asks before the first
# start (or: xattr -d com.apple.quarantine doctor-toolkit* open-mod-manager).
set -euo pipefail

cd "$(dirname "$0")/.."
root=$(pwd)
target_dir=${CARGO_TARGET_DIR:-$root/target}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' Cargo.toml | head -n1)
case "$(uname -s)" in
    MINGW* | MSYS* | CYGWIN*) os=windows exe=.exe arch=x86_64 ;;
    Darwin) os=macos exe='' arch=$(uname -m) ;;
    *) echo "package.sh is for Windows and macOS; on Linux use tools/release.sh" >&2; exit 1 ;;
esac
[[ $arch == arm64 ]] && arch=aarch64
name="doctor_toolkit-$version-$os-$arch"
bins=(doctor-toolkit doctor-toolkit-gui open-mod-manager)
# Where the programs offer to send crash reports (docs/crash-server.md). Set
# the variable to another address, or empty for a build that sends nothing.
export DOCTOR_CRASH_ENDPOINT=${DOCTOR_CRASH_ENDPOINT-$(tr -d '\r\n' < tools/crash-endpoint)}
modules=(doctor_live.asi doctor_render.asi doctor_crash.asi doctor_platform.asi doctor_cheats.asi doctor_loader.dll)

# Copies the in-game modules into folder $1.
put_modules() {
    local module from=${MODULES_DIR:-$root/target/live}
    for module in "${modules[@]}"; do
        if [[ -s $from/$module ]]; then
            cp "$from/$module" "$1/"
        elif [[ -n ${MODULES_DIR:-} ]]; then
            echo "package.sh: $module is not in $from" >&2
            exit 1
        else
            echo "note: the archive is without $module (not in $from)" >&2
        fi
    done
}

if [[ ${1:-} != --skip-build ]]; then
    cargo build --profile dist --locked -p doctor-toolkit-cli -p doctor-toolkit-gui -p doctor-toolkit-mods
fi

stage=$(mktemp -d)
trap 'rm -rf -- "$stage"' EXIT
mkdir -p "$stage/$name/docs"
for bin in "${bins[@]}"; do
    cp "$target_dir/dist/$bin$exe" "$stage/$name/"
done
"$stage/$name/doctor-toolkit$exe" --version >/dev/null
put_modules "$stage/$name"
cp README.md LICENSE "$stage/$name/"
cp -r docs/guide docs/formats docs/workspace.md docs/mods.md docs/navigation.md "$stage/$name/docs/"
mkdir -p "$stage/$name/docs/images"
cp docs/images/brooklyn-map.svg "$stage/$name/docs/images/"
cp docs/viewers.md docs/shell.md docs/model-import.md docs/blender.md docs/external-editors.md docs/python.md \
    "$stage/$name/docs/"

# The Python module (abi3 wheel) and the Blender add-on with it, as in
# tools/release.sh.
mkdir -p dist "$stage/$name/blender"
python=$(command -v python3 || command -v python)
maturin=${MATURIN:-maturin}
if command -v "$maturin" >/dev/null && [[ ${1:-} != --skip-build ]]; then
    env -u CONDA_PREFIX "$maturin" build --profile dist --strip --locked \
        -m crates/doctor-toolkit-py/Cargo.toml -o dist </dev/null
fi
wheels=()
for wheel in dist/doctor_toolkit-"$version"-*.whl; do
    [[ -f $wheel ]] && wheels+=(--wheel "$wheel")
done
if ((${#wheels[@]} == 0)); then
    echo "note: no wheel in dist/ (maturin not found); the Blender add-on is packed without the module" >&2
fi
# macOS has bash 3.2, where an empty array is unset; Python on Windows prints
# its own line ends and separators.
addon=$("$python" tools/blender/build-extension.py -o dist ${wheels[@]+"${wheels[@]}"} | tr -d '\r' | tr '\\' /)
cp "$addon" "$stage/$name/blender/"

commit=$(git rev-parse --short HEAD 2>/dev/null || echo unknown)
cat >"$stage/$name/BUILD-INFO.txt" <<EOF
doctor_toolkit $version for $os $arch
commit: $commit
rustc: $(rustc --version)
The in-game modules (doctor_live.asi: the live link; doctor_render.asi: graphics; doctor_crash.asi: crash reports; doctor_platform.asi: the platform of native mods; doctor_cheats.asi: the developer menu; doctor_loader.dll: the ASI loader the programs put into the game as dinput8.dll when it has none) have to stay next to the programs, which put them into the game when they are needed.
EOF
if [[ $os == macos ]]; then
    cat >>"$stage/$name/BUILD-INFO.txt" <<EOF
The programs are not signed: allow them in System Settings > Privacy & Security,
or run: xattr -d com.apple.quarantine doctor-toolkit doctor-toolkit-gui open-mod-manager
EOF
fi

if [[ $os == windows ]]; then
    archive="dist/$name.zip"
    rm -f -- "$archive"
    (cd "$stage" && 7z a -tzip -mx=9 "$root/$archive" "$name" >/dev/null)
    (cd dist && sha256sum "$name.zip" >"$name.zip.sha256")
else
    archive="dist/$name.tar.gz"
    tar -C "$stage" -czf "$archive" "$name"
    (cd dist && shasum -a 256 "$name.tar.gz" >"$name.tar.gz.sha256")
fi
echo "built $archive ($(du -h "$archive" | cut -f1))"

# Open Mod Manager alone, for players: the program, the in-game modules,
# LICENSE and a short README.
omm="open-mod-manager-$version-$os-$arch"
mkdir -p "$stage/$omm"
cp "$target_dir/dist/open-mod-manager$exe" LICENSE "$stage/$omm/"
cp tools/open-mod-manager-README.txt "$stage/$omm/README.txt"
put_modules "$stage/$omm"
if [[ $os == windows ]]; then
    rm -f -- "dist/$omm.zip"
    (cd "$stage" && 7z a -tzip -mx=9 "$root/dist/$omm.zip" "$omm" >/dev/null)
    (cd dist && sha256sum "$omm.zip" >"$omm.zip.sha256")
    echo "built dist/$omm.zip"
else
    tar -C "$stage" -czf "dist/$omm.tar.gz" "$omm"
    (cd dist && shasum -a 256 "$omm.tar.gz" >"$omm.tar.gz.sha256")
    echo "built dist/$omm.tar.gz"
fi
