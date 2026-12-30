#!/usr/bin/env bash
# The mod "Player skills": the module of this folder alone.
#
#   examples/player-skills/make.sh GAME_COPY OUT
#
# GAME_COPY is a copy of the game, PC 1.0.789.0; it is only read. Writes
# OUT/doctor-player-skills-VERSION.zip for the mod manager.
# DOCTOR_TOOLKIT: the program (default: doctor-toolkit).
set -euo pipefail
here=$(cd "$(dirname "$0")" && pwd)
game=${1:?usage: make.sh GAME_COPY OUT}
out=${2:?usage: make.sh GAME_COPY OUT}
version=$(sed -n 's/^version = "\(.*\)"/\1/p' "$here/Cargo.toml" | head -1)
mkdir -p "$out"
out=$(cd "$out" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT
tk=${DOCTOR_TOOLKIT:-doctor-toolkit}
"$here/build.sh" "$tmp"
"$tk" workspace init "$game" --dir "$tmp/workspace"
"$tk" mods build "$game" --dir "$tmp/workspace" -o "$out/doctor-player-skills-$version.zip" \
    --id doctor-player-skills --name "Навыки игрока / Player skills" --mod-version "$version" \
    --author doctor_toolkit --edition 1.0.789.0 \
    --native "$tmp/doctor_player_skills.asi" --native-required \
    --saves "$(cat "$here/saves.ru.txt")" \
    --description "$(cat "$here/description.ru.txt")"
cp "$here/doctor_player_skills.ini" "$out/"
