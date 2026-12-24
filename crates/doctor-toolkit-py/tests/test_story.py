"""Missions, characters and conversations on the miniature games."""

import pytest

import doctor_toolkit as dt

from conftest import corpus_dir, snapshot

YARD = "gf2/town/yard"


def test_mission(city):
    game, _, root = city
    before = snapshot(root)
    ws = game.workspace()
    assert ws.missions == []
    mission = dt.mission_example(full=True)
    # The miniature game has neither the checkpoint nor its message.
    mission["goals"] = mission["goals"][:2]
    mission["stream"] = "gf2/queens/doctor"
    dry = ws.create_mission(mission, dry_run=True)
    assert dry["would_make"] and len(ws) == 0
    done = ws.create_mission(mission)
    assert done["made"]["stream"] == "gf2/queens/doctor"
    assert len(ws.history) == 1
    assert ws.missions == [mission["id"]]
    report = ws.check_mission(mission["id"])
    assert report["playable"] and len(report["goals"]) == 2
    with pytest.raises(dt.InvalidArgumentError, match=r"mission.goals\[0\]"):
        wrong = {**mission, "goals": [{**mission["goals"][0], "txet": 1}]}
        ws.create_mission(wrong)
    talk = {
        "text": {"text": "Talk to him"},
        "do": "signal",
        "message": "talk_over",
        "dialogue": "gf2/globalfolder/dlg/deadbeef",
    }
    refused = {**mission, "id": "talk", "goals": [talk], "stream": None}
    refused["checkpoint"] = {"number": 106, "chapter": 4}
    with pytest.raises(dt.InvalidArgumentError, match="deadbeef.*force"):
        ws.create_mission(refused)
    assert ws.undo() and ws.missions == [] and snapshot(root) == before


def test_character(characters):
    game, _, _ = characters
    ws = game.workspace()
    known = ws.characters()
    citizen = next(c for c in known if c["kind"] == "citizen")["designer_name"]
    assert ws.characters(citizen)[0]["designer_name"] == citizen
    look = ws.appearance(citizen)
    assert look["items"] == ["plain", "fancy"]
    assert all({"wears", "variants"} == set(s) for s in look["slots"].values())
    spec = {
        "id": "sal",
        "base": citizen,
        "name": {"text": "Sal"},
        "look": {"item": "fancy"},
        "role": {"kind": "standing", "pose": "ambient_guard"},
        "place": {"stream": YARD, "position": [4.5, 1.0, 6.5]},
    }
    with pytest.raises(dt.InvalidArgumentError, match="place"):
        ws.create_character({**spec, "place": None})
    with pytest.raises(dt.InvalidArgumentError, match="character.look has no `itme`"):
        ws.create_character({**spec, "look": {"itme": "fancy"}})
    made = ws.create_character(spec)
    assert made["designer_name"] == "NPC_LWD_SAL" and len(ws.history) == 1
    assert ws.check_character("NPC_LWD_SAL")["ok"]
    ws.undo()
    with pytest.raises(dt.DoctorToolkitError):
        ws.check_character("NPC_LWD_SAL")


def test_dialogue(dialogues):
    game, _, root = dialogues
    before = snapshot(root)
    ws = game.workspace()
    assert any(d.endswith("/00c0ffee") for d in ws.dialogues)
    read = ws.read_dialogue("00c0ffee")
    assert read["issues"] == [] and "left: Yes" in read["conversation"]
    character = read["started_by"][0]
    group, number = character["object"].rsplit(":", 1)
    played = ws.play_dialogue("00c0ffee", ["left"])
    assert played["state"]["at"] == "ended" and played["variables"]["0x49"] == 1
    npc = ws.object(character["object"])["guid"]
    key = game.stream(group.split("#")[0])[int(group.split("#")[1])].key
    script = {
        "name": "doctor_guard",
        "clips": "00c0ffee",
        "nodes": [
            {"who": "npc", "say": {"en": "Stop."}},
            {
                "options": [
                    {"text": "I am a friend", "to": "in"},
                    {"text": "Sorry", "to": "end"},
                ]
            },
            {"id": "in", "who": "npc", "event": "F2F_HELLO", "result": 1, "next": "end"},
        ],
        # A SimGroup is named by its key as everywhere in Python.
        "start": {"group": key, "message": "guard_spawned", "npc": npc, "results": ["friend"]},
    }
    made = ws.create_dialogue(script)
    assert made["stream"] == "gf2/globalfolder/dlg/doctor_guard" and made["issues"] == []
    assert len(ws.history) == 1
    open_ = ws.play_dialogue("doctor_guard")
    assert open_["can_answer"] == ["left", "right"]
    choice = open_["state"]["node"]
    done = ws.edit_dialogue(
        "doctor_guard",
        [
            {"do": "line", "speaker": 2, "speech": {"say": "Nobody."}, "as": "nobody"},
            {"do": "link", "from": {"node": "nobody"}, "to": choice},
            {"do": "option", "choice": choice, "text": "Who is here?", "to": "nobody"},
        ],
    )
    assert done["issues"] == [] and len(ws.history) == 2
    assert ws.play_dialogue("doctor_guard", ["bottom", "left"])["variables"]["0x23"] == 1
    assert "Nobody." in ws.read_dialogue("doctor_guard")["conversation"]
    given = ws.start_dialogue("doctor_guard", {"group": key, "object": int(number)})
    assert given.endswith(f":{number}")
    with pytest.raises(dt.InvalidArgumentError, match="no dialogue"):
        ws.read_dialogue("nothing")
    with pytest.raises(dt.InvalidArgumentError, match="is not an answer"):
        ws.play_dialogue("00c0ffee", ["up"])
    with pytest.raises(dt.InvalidArgumentError):
        ws.edit_dialogue("doctor_guard", [{"do": "remove", "node": 0}])
    assert len(ws.history) == 3 and snapshot(root) == before


@pytest.mark.skipif(corpus_dir() is None, reason="needs EARS_GF2_DIR")
def test_story_on_the_real_game(corpus, tmp_path):
    ws = corpus.workspace(tmp_path / "ws")
    assert len(ws.dialogues) > 100
    read = ws.read_dialogue(ws.dialogues[0], language="fr")
    assert read["conversation"] and read["tree"]
    made = ws.create_mission(dt.mission_example())
    assert ws.check_mission(dt.mission_example()["id"])["playable"], made
    ws.undo()
    assert len(ws.characters()) > 100
    first = next(c for c in ws.characters() if c["kind"] == "citizen")
    assert ws.appearance(first["designer_name"])["slots"]
