#!/usr/bin/env bash
# Elite guards: four stronger types among the people who guard the venues of
# the rival families (Enforcer, Shooter, Veteran, Arsonist). README.md has the details.
#
#   examples/elite-guards/make.sh GAME_COPY MOD.zip
#
# GAME_COPY is a clean copy of the game, PC 1.0.789.0; it is only read. MOD.zip
# is the mod for the mod manager (`doctor-toolkit mods install GAME MOD.zip`,
# then `mods apply GAME`). Needs python3. The same numbers give the same file.
#
# Every number below can be changed here or in the environment, for example
#   ARSONIST_COUNT=6 VETERAN_REGEN=120 examples/elite-guards/make.sh GAME MOD.zip
set -euo pipefail
game=${1:?usage: make.sh GAME_COPY MOD.zip}
mod=${2:?usage: make.sh GAME_COPY MOD.zip}
t=${DOCTOR_TOOLKIT:-doctor-toolkit}
here=$(cd "$(dirname "$0")" && pwd)
tmp=$(mktemp -d)
trap 'rm -rf "$tmp"' EXIT

# How many people of each type every rival family gets: how often you meet
# them. A family has about 200 ordinary men to draw its guards from, so the
# share of the elites is 39 / (200 + 39), every sixth guard.
export ENFORCER_COUNT=${ENFORCER_COUNT:-18}
export SHOOTER_COUNT=${SHOOTER_COUNT:-12}
export VETERAN_COUNT=${VETERAN_COUNT:-6}
export ARSONIST_COUNT=${ARSONIST_COUNT:-3}

# Health: how many times that of an ordinary guard of the same family (1800
# with Carmine Rosato, 2000, 2200, 2400, 2600 with Almeida).
export ENFORCER_HEALTH=${ENFORCER_HEALTH:-4}
export SHOOTER_HEALTH=${SHOOTER_HEALTH:-3}
export VETERAN_HEALTH=${VETERAN_HEALTH:-3}
export ARSONIST_HEALTH=${ARSONIST_HEALTH:-3}

# Health a second that comes back to the Veteran (ordinary guards: 0).
export VETERAN_REGEN=${VETERAN_REGEN:-60}

# Weapons: GUID of a Gun of the globals, empty for the pistol of the ordinary
# guards. The Shooter gets a copy of his (a magnum) with these numbers: damage
# of a hit and spread in metres at full range, 325 and 6 for ordinary guards.
export ENFORCER_WEAPON=${ENFORCER_WEAPON:-}
export SHOOTER_WEAPON=${SHOOTER_WEAPON:-5af7c858b6bd2fb241545a3032373358}
export SHOOTER_DAMAGE=${SHOOTER_DAMAGE:-225}
export SHOOTER_SPREAD=${SHOOTER_SPREAD:-2.5}
export VETERAN_WEAPON=${VETERAN_WEAPON:-}
export ARSONIST_WEAPON=${ARSONIST_WEAPON:-}

# The Arsonist's bottle: damage of a hit and of the blast, its radius in metres
# (full damage up to a half of it). The molotov of the game: 2500, 2200 and 5,
# death for a player with 4200 of health.
export BOTTLE_HIT=${BOTTLE_HIT:-300}
export BOTTLE_BLAST=${BOTTLE_BLAST:-900}
export BOTTLE_RADIUS=${BOTTLE_RADIUS:-4.5}

# The crest over the head, metres: size, height over the usual place, distance
# from which it is not seen.
export BADGE_SIZE=${BADGE_SIZE:-0.2}
export BADGE_HEIGHT=${BADGE_HEIGHT:--0.35}
export BADGE_DISTANCE=${BADGE_DISTANCE:-25}

# The temper of the Enforcer and the Arsonist, 0-100 (ordinary: 50 and 50).
# Cover is worth taking for the safety it adds: a man who feels safe at once has
# little to gain. The Arsonist has to stay in the open to throw.
export ENFORCER_SAFETY=${ENFORCER_SAFETY:-95}
export ENFORCER_AGGRESSION=${ENFORCER_AGGRESSION:-25}
export ARSONIST_SAFETY=${ARSONIST_SAFETY:-95}
export ARSONIST_AGGRESSION=${ARSONIST_AGGRESSION:-50}

# Names, where the game shows one.
export ENFORCER_NAME=${ENFORCER_NAME:-Enforcer}
export SHOOTER_NAME=${SHOOTER_NAME:-Shooter}
export VETERAN_NAME=${VETERAN_NAME:-Veteran}
export ARSONIST_NAME=${ARSONIST_NAME:-Arsonist}

# The module (elite_guards.c). Without it the mod is data only.
module=
if command -v i686-w64-mingw32-gcc >/dev/null; then
    module=$tmp/elite_guards.asi
    i686-w64-mingw32-gcc -std=gnu11 -Wall -Wextra -O2 -s -shared -static-libgcc -Wl,--no-insert-timestamp,--disable-auto-image-base \
        -I "$here/../../crates/doctor-toolkit-sdk/include" ${CFLAGS:-} -o "$module" "$here/elite_guards.c"
else
    echo "i686-w64-mingw32-gcc is not installed: the mod gets no code" >&2
fi

"$t" logic-export "$game" --original --type simgroup --stream gf2/globals_global -o "$tmp/data" >/dev/null
"$t" logic-export "$game" --original --type partsdb --stream characters/allcharacters -o "$tmp/data" >/dev/null
"$t" extract "$game/gf2/globalfolder/characters/allcharacters.str" --type material -o "$tmp/data/material" >/dev/null
"$t" extract "$game/gf2/globals_global.str" --type vfx -o "$tmp/data/vfx" >/dev/null
python3 "$here/elite.py" "$tmp/data" "$mod" ${module:+"$module"}
"$t" mods info "$mod"
