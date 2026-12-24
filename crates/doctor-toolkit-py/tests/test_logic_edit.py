"""Wires of the logic and visual scripts through the workspace."""

import json

import pytest

import doctor_toolkit as dt

from conftest import corpus_dir

YARD = "gf2/town/yard"

GRAPH = {
    "format": "doctor-toolkit-script",
    "version": 1,
    "name": "hello_yard",
    "start": {"on_load": True},
    "nodes": [
        {"id": 1, "kind": "event.load"},
        {"id": 2, "kind": "action.send_message", "inputs": {"message": "hello"}},
    ],
    "links": [{"from": [1, "then"], "to": [2, "exec"]}],
}


def wired(town):
    """Two objects that send and listen."""
    game, keys, _ = town
    ws = game.workspace()
    sender = ws.add_object(keys["yard"], class_name="MultiManager")["object"]
    listener = ws.add_object(keys["yard"], class_name="MultiManager")["object"]
    graph = dt.logic_graph(game, f"stream:{YARD}", all=True, workspace=ws)
    pins = {p["name"]: p["kind"] for p in graph["nodes"][-1]["pins"]}
    assert pins["send_1"] == "out" and pins["trigger"] == "in"
    return game, ws, f"{sender}:send_1", f"{listener}:trigger"


def test_connect_and_disconnect(town):
    game, ws, sender, listener = wired(town)
    head = len(ws.history)
    changed = ws.logic_connect(sender, listener)
    assert changed and all({"object", "attribute", "value"} <= set(c) for c in changed)
    assert len(ws.history) == head + 1
    graph = dt.logic_graph(game, f"stream:{YARD}", workspace=ws)
    assert graph["wires"], "seen before anything is applied"
    assert dt.logic_graph(game, f"stream:{YARD}", original=True)["wires"] == []
    assert ws.logic_connect(sender, listener) == [], "connected already"
    assert len(ws.history) == head + 1
    message = next(c["value"] for c in changed if c["value"])
    who = dt.logic_messages(game, message, workspace=ws)
    assert who["senders"] and who["listeners"]
    assert dt.logic_check(game, workspace=ws)["groups"] == 1
    assert ws.logic_disconnect(sender, listener)
    assert dt.logic_graph(game, f"stream:{YARD}", workspace=ws)["wires"] == []
    with pytest.raises(dt.InvalidArgumentError, match="no wire"):
        ws.logic_disconnect(sender, listener)
    with pytest.raises(dt.InvalidArgumentError, match="has no pin"):
        ws.logic_connect(sender.rsplit(":", 1)[0] + ":nothing", listener)
    with pytest.raises(dt.InvalidArgumentError, match="a pin is"):
        ws.logic_connect("nothing", listener)


def test_logic_of_a_new_stream_runs(town):
    game, keys, _ = town
    ws = game.workspace()
    ws.add_stream("gf2/doctor/area", YARD)
    group = ws.add_simgroup("gf2/doctor/area", copy_of=keys["yard"])
    ws.add_object(group, class_name="MultiManager")
    run = dt.logic_run(game, "stream:gf2/doctor/area", workspace=ws)
    assert len(run["actors"]) == 1
    with pytest.raises(dt.DoctorToolkitError):
        dt.logic_run(game, "stream:gf2/doctor/area", original=True)


def test_scripts(town):
    game, _, _ = town
    ws = game.workspace()
    kinds = {n["kind"] for n in dt.script_nodes()}
    assert "event.load" in kinds
    compiled = dt.script_compile(GRAPH)
    assert compiled["chunk"] and compiled == dt.script_compile(json.dumps(GRAPH))
    tried = dt.script_trial(GRAPH, ["wait:1"])
    assert tried["error"] is None and "hello" in str(tried["log"])
    done = ws.deploy_script(YARD, GRAPH)
    assert done["script"] == "hello_yard.lua" and done["changed"] and not done["updated"]
    assert len(ws.history) == 1
    (script,) = ws.scripts(YARD)
    assert script["script"] == "hello_yard.lua" and script["start"]["on_load"]
    assert script["graph"]["name"] == "hello_yard"
    assert script["objects"] == [done["object"]]
    assert not ws.deploy_script(YARD, GRAPH)["changed"]
    bad = {**GRAPH, "links": [], "nodes": [{"id": 1, "kind": "no.such", "pos": [0, 0]}]}
    with pytest.raises(dt.InvalidArgumentError):
        ws.deploy_script(YARD, bad)
    ws.remove_script(YARD, "hello_yard")
    assert ws.scripts(YARD) == []
    with pytest.raises(dt.InvalidArgumentError, match="no script"):
        ws.remove_script(YARD, "hello_yard")


def test_trial_of_a_file(tmp_path):
    lua = tmp_path / "try.lua"
    lua.write_text('print("hello")\nSendMessage("Go")\n')
    log = str(dt.script_trial(lua)["log"])
    assert "hello" in log and "Go" in log
    lua.write_text("x = = 1")
    with pytest.raises(dt.DoctorToolkitError, match="try.lua:1"):
        dt.script_trial(lua)


@pytest.mark.skipif(corpus_dir() is None, reason="needs EARS_GF2_DIR")
def test_wires_on_the_real_game(corpus, tmp_path):
    ws = corpus.workspace(tmp_path / "ws")
    scope = "mission:killingcastro"
    graph = dt.logic_graph(corpus, scope, hubs=False, workspace=ws)
    assert graph["wires"]
    run = dt.logic_run(corpus, scope, steps=200, workspace=ws)
    assert run["steps"] <= 200 and run["actors"]
