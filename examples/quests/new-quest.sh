#!/usr/bin/env bash
# A small new mission put into the story of New York.
#
#   examples/quests/new-quest.sh GAME_COPY WORKSPACE [MOD.zip]
#
# GAME_COPY is a copy of the game (or a shadow made by `tools/game-bench.sh
# shadow`); nothing is written into it: every change is recorded in WORKSPACE.
# With MOD.zip the workspace is built into a mod for the mod manager. Give the
# workspace to the game with `doctor-toolkit live install GAME_COPY --apply
# --workspace-dir WORKSPACE`, or write it with `workspace apply`.
#
# Everything is done by `doctor-toolkit mission create`, which takes the
# description below; the window makes the same mission with Tools > Wizards >
# New mission. How the objects work together: docs/analysis/story.md §8. More
# goals, rewards and a failure: `doctor-toolkit mission example --full`.
set -euo pipefail
game=${1:?game copy}
ws=${2:?workspace directory}
mod=${3:-}
t=${DOCTOR_TOOLKIT:-doctor-toolkit}

# What starts the mission: a message of the game (QUEST_START_AFTER), or so
# many seconds after New York loads.
if [[ -n ${QUEST_START_AFTER:-} ]]; then
    start="{\"on\": \"signal\", \"message\": \"$QUEST_START_AFTER\"}"
else
    start="{\"on\": \"load\", \"delay\": ${QUEST_START_DELAY:-30}}"
fi
# What it starts when it is done, e.g. checkpoint_109_load.
next=null
[[ -z ${QUEST_NEXT:-} ]] || next="\"$QUEST_NEXT\""

"$t" mission create "$game" - --workspace-dir "$ws" <<EOF2
{
  "id": "dq",
  "title": "Doctor quest - go to the marked place",
  "level": "gf2/queens",
  "checkpoint": {"number": ${QUEST_NUMBER:-105}, "chapter": ${QUEST_CHAPTER:-4}},
  "start": $start,
  "goals": [
    {
      "do": "reach",
      "position": [${QUEST_PLACE:--500,6.6,-248}],
      "text": {
        "text": "Go to the marked place",
        "translations": {"es": "Ve al lugar marcado"}
      }
    }
  ],
  "complete": {
    "text": "Doctor quest complete",
    "translations": {"es": "Misión del doctor completada"}
  },
  "repeat": "${QUEST_REPEAT:-once}",
  "next": $next,
  "variable": "77d00001"
}
EOF2
"$t" mission check "$game" dq --workspace-dir "$ws"

if [[ -n $mod ]]; then
    "$t" mods build "$game" -o "$mod" --name "Doctor quest" --id doctor-quest --mod-version 1.0 \
        --description "A small new mission in New York: example of doctor_toolkit" \
        --dir "$ws"
fi
