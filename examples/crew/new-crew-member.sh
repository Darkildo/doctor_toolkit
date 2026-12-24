#!/usr/bin/env bash
# A new made man for the player's family (stage 82).
#
#   examples/crew/new-crew-member.sh GAME_COPY WORKSPACE [MOD.zip]
#
# GAME_COPY is a copy of the game (or a shadow made by `tools/game-bench.sh
# shadow`); nothing is written into it: every change is recorded in WORKSPACE.
# With MOD.zip the workspace is built into a mod for the mod manager. Give the
# workspace to the game with `doctor-toolkit live install GAME_COPY --apply
# --workspace-dir WORKSPACE`, or write it with `workspace apply`.
#
# What a made man is in the game's data (docs/kb/systems/crew.md):
#
#   CommonNPC template (gf2/globals_global)      SimNpc (gf2/globals_global)
#     NPC.2  designer name `NPC_CRW_*`             SimNpc.1  -> the template
#     NPC.18 hash of the text `name_<NPC.2>`       SimNpc.0  flags: weapon licence
#     PartedAnimated.0/1/2 the look                          (bit 3 Advanced, bit 4 Expert)
#     NPCCrewComponent.0 specialties (0x04..0x80)
#     Sentient.2 family `corleone`
#
#   He joins the family in one of two ways:
#     AddPlayerFamilyMember (message, SimNpc, rank, specialties): at once;
#     SpecificNpcRequester + SpawnPoint: he stands in the world, the player
#       talks to him and hires him (as the game places its own recruits).
#
# `doctor-toolkit npc create` makes all of it as one operation: the texts of
# the name and of the biography, a look of his own (a new item of an
# appearance preset of the `player` parts database), the template, the SimNpc,
# an AddPlayerFamilyMember that hears `<prefix>_join`, and, with CREW_PLACE,
# a recruit standing at that place of New York. The editor has a wizard for
# it (Wizards > New character), the MCP server the tool `create_character`.
# What was checked in the game and what was not: docs/analysis/game-bench.md
# §44 and docs/analysis/new-characters.md. His portrait in the menus is that
# of the base (docs/kb/questions/crew-portrait-of-new-member.md).
set -euo pipefail
game=${1:?game copy}
ws=${2:?workspace directory}
mod=${3:-}
t=${DOCTOR_TOOLKIT:-doctor-toolkit}

# --- what to change for a made man of your own -----------------------------
prefix=${CREW_PREFIX:-dcrew}            # every message and text of the example starts with it
name=${CREW_NAME:-Sal Dottore}
name_ru=${CREW_NAME_RU:-Сэл Доктор}
bio=${CREW_BIO:-Sal patched up half of Queens before he joined the family. A made man of the doctor_toolkit example.}
bio_ru=${CREW_BIO_RU:-Сэл подлатал пол-Квинса, прежде чем пришёл в семью. Человек чести из примера doctor_toolkit.}
base=${CREW_BASE:-NPC_CRW_0006}         # the recruit of the game he is a copy of (NPC.2 of the template)
specialties=${CREW_SPECIALTIES:-medic,arsonist}   # of demolition arsonist safe_cracker engineer medic bruiser
rank=${CREW_RANK:-3}                    # for <prefix>_join: 3 soldier, 4 capo, 5 underboss
licence=${CREW_LICENCE:-2}              # weapon licence he comes with: 1 Basic, 2 Advanced, 3 Expert
health=${CREW_HEALTH:-3500}
# The look: an item `look` is added to the appearance preset of the base
# recruit; its materials are those of the items `look_a` and `look_b` of the
# same preset, taken in turn (a mix no recruit of the game wears).
look=${CREW_LOOK:-doctor}
look_a=${CREW_LOOK_A:-havana}
look_b=${CREW_LOOK_B:-miami}
# A recruit standing in New York: X,Y,Z (Y is up); empty: no recruit, only
# the message. He appears `spawn_delay` seconds after New York loads.
place=${CREW_PLACE-"-508,6.63,-246"}
spawn_delay=${CREW_SPAWN_DELAY:-10}
# Seconds after the load of the game's globals when <prefix>_join is sent by
# itself (for a look at him from a quick start; this way was not checked in
# the game). Empty: nobody sends it; send it from a mission (`MultiManager`,
# `Checkpoint`) or with `live send`.
auto_join=${CREW_AUTO_JOIN:-}
# ---------------------------------------------------------------------------

args=(--role crew --id "$prefix" --base "$base"
    --name "$name" --name-lang "ru=$name_ru" --biography "$bio" --biography-lang "ru=$bio_ru"
    --specialties "$specialties" --rank "$rank" --licence "$licence" --health "$health"
    --mix "$look=$look_a+$look_b")
if [[ -n $auto_join ]]; then args+=(--join-after "$auto_join"); fi
if [[ -n $place ]]; then args+=(--place "$place" --stream gf2/queens --delay "$spawn_delay"); fi
"$t" npc create "$game" "${args[@]}" --workspace-dir "$ws"

if [[ -n $mod ]]; then
    "$t" mods build "$game" -o "$mod" --name "Doctor crew member" --id doctor-crew --mod-version 1.0 \
        --description "A new made man for the family: example of doctor_toolkit (stage 82)" \
        --dir "$ws"
fi
