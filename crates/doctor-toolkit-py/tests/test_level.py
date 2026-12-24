"""Objects of a level and `Workspace.batch`, on the miniature town."""

import math

import pytest

import doctor_toolkit as dt

from conftest import corpus_dir, snapshot

YARD = "gf2/town/yard"
CRATE = [4.0, 0.0, 6.0]
LIT = "Entity.CMD_SetInteriorLit"


def crate(ws):
    (found,) = [o for o in ws.objects(YARD) if o["position"] == CRATE]
    return found["object"]


def test_zones_and_objects(town):
    game, keys, _ = town
    ws = game.workspace()
    zones = {z["name"]: z for z in ws.zones()}
    assert zones[YARD]["simgroups"] == 1 and zones[YARD]["level"] == "gf2/town"
    assert [z["name"] for z in ws.zones("gf2/town/")] == [YARD]
    assert any(YARD in p["streams"] for p in ws.zone_presets())
    (o,) = ws.objects(YARD)
    assert o in ws.objects("gf2")
    with pytest.raises(dt.InvalidArgumentError, match="gf2/town` has no SimGroups"):
        ws.objects("gf2/town")
    assert o["class_name"] == "Entity" and o["position"] == CRATE
    assert o["object"] == keys["yard"] + ":0" and o["distance"] is None
    assert ws.objects(YARD, filter="nothing") == []
    assert ws.objects(YARD, near=(4, 0, 9), radius=5)[0]["distance"] == pytest.approx(3)
    assert ws.objects(YARD, near=(4, 0, 90), radius=5) == []
    with pytest.raises(dt.InvalidArgumentError, match="no SimGroups"):
        ws.objects("gf2/nowhere")


def test_object_is_read_and_named_three_ways(town):
    game, keys, _ = town
    ws = game.workspace()
    o = ws.object(crate(ws))
    assert o["model"] == 0x70010001 and o["scale"] == pytest.approx([1, 1, 1])
    index = game.resource(keys["yard"]).index
    assert ws.object(f"{YARD}#{index}:0") == o
    assert ws.object(f"{keys['yard']}:{o['guid']}") == o
    with pytest.raises(dt.InvalidArgumentError, match="1 object"):
        ws.object(keys["yard"] + ":7")
    with pytest.raises(dt.InvalidArgumentError, match="SimGroup key"):
        ws.object("nonsense")


def test_attributes(town):
    game, _, _ = town
    ws = game.workspace()
    name = crate(ws)
    assert ws.set_object(name, {LIT: 1})
    assert not ws.set_object(name, {LIT: 1})
    assert ws.object(name)["attributes"][LIT] == 1
    # What `object` gives is what `set_object` takes.
    attributes = ws.object(name)["attributes"]
    assert not ws.set_object(name, attributes)
    assert ws.set_object(name, {LIT: None})
    assert LIT not in ws.object(name)["attributes"]
    assert ws.undo() and ws.undo() and len(ws) == 0
    with pytest.raises(dt.InvalidArgumentError, match="no packet of class `Door`"):
        ws.set_object(name, {"Door.0": 1})
    with pytest.raises(dt.InvalidArgumentError, match="no attribute named"):
        ws.set_object(name, {"Entity.nothing": 1})
    with pytest.raises(TypeError):
        ws.set_object(name, {LIT: object()})
    assert len(ws) == 0


def test_move(town):
    game, _, root = town
    before = snapshot(root)
    ws = game.workspace()
    name = crate(ws)
    (moved,) = ws.move_objects(name, offset=(1, 2, 3))
    assert moved["old_position"] == CRATE and moved["new_position"] == [5, 2, 9]
    assert moved["ground"] is None
    ws.move_objects([name], rotation=(0, 90, 0), scale=(2, 2, 2))
    o = ws.object(name)
    assert o["position"] == [5, 2, 9]
    assert o["rotation"] == pytest.approx([0, 90, 0], abs=1e-3)
    assert o["scale"] == pytest.approx([2, 2, 2])
    assert len(ws.history) == 2
    for wrong in ({}, {"position": (0, 0, 0), "offset": (0, 0, 0)}):
        with pytest.raises(dt.InvalidArgumentError):
            ws.move_objects(name, **wrong)
    assert snapshot(root) == before


def test_duplicate_and_remove_are_one_operation_each(town):
    game, _, _ = town
    ws = game.workspace()
    name = crate(ws)
    (copy,) = ws.duplicate_objects(name, offset=(3, 0, 0))
    copies = ws.duplicate_objects([name, copy], offset=(0, 0, 2))
    assert len(copies) == 2 and len(ws.history) == 2
    guids = [o["guid"] for o in ws.objects(YARD)]
    assert len(set(guids)) == 4
    assert ws.remove_objects(copies) == []
    assert len(ws.objects(YARD)) == 2 and len(ws.history) == 3
    ws.undo()
    assert [o["guid"] for o in ws.objects(YARD)] == guids
    with pytest.raises(dt.InvalidArgumentError, match="twice"):
        ws.remove_objects([name, name])
    with pytest.raises(dt.InvalidArgumentError, match="no objects"):
        ws.remove_objects([])


def test_references(town):
    game, keys, _ = town
    ws = game.workspace()
    name = crate(ws)
    other = ws.add_object(keys["yard"], class_name="AddPlayerFamilyMember")["object"]
    assert ws.references([name, other]) == []
    ws.set_object(other, {"AddPlayerFamilyMember.1": ws.object(name)["guid"]})
    (reference,) = ws.references(name)
    assert reference["key"] == keys["yard"] and f"{reference['key']}:{reference['object']}" == other
    assert ws.references(other) == []
    assert [r["object"] for r in ws.remove_objects(name)] == [reference["object"] - 1]


def test_add(town):
    game, keys, _ = town
    ws = game.workspace()
    name = crate(ws)
    a = ws.add_object(keys["yard"], name, position=(10, 1, 10))
    assert ws.object(a["object"])["position"] == [10, 1, 10]
    assert a["cloned"] == [] and a["guid"] != ws.object(name)["guid"]
    b = ws.add_object(keys["yard"], name, clone_model=keys["crate"], collision="box")
    assert b["model"] != a["model"] and len(b["cloned"]) >= 2
    assert ws.object(b["object"])["model"] == b["model"]
    assert len(ws.history) == 2, "the clone and the object are one operation"
    empty = ws.add_object(keys["yard"], class_name="Entity", position=(1, 2, 3))
    assert ws.object(empty["object"])["position"] == [1, 2, 3]
    ws.undo()
    ws.undo()
    assert not any("metamodel" in k for k in ws.keys)
    for wrong in (
        {},
        {"template": name, "class_name": "Entity"},
        {"template": name, "collision": "box"},
        {"template": name, "on_ground": True},
        {"class_name": "NoSuchClass"},
        {"template": name, "clone_model": keys["crate"], "collision": "ball"},
    ):
        with pytest.raises(dt.InvalidArgumentError):
            ws.add_object(keys["yard"], **wrong)
    assert len(ws.history) == 1 + 2, "undone operations stay, failed ones leave nothing"


def test_no_ground_is_said(town):
    """Nothing in the town has a collision that is placed."""
    game, _, _ = town
    ws = game.workspace()
    assert ws.ground([YARD], (4.5, 5, 6.5)) is None
    assert ws.ground(YARD, (4.5, 5, 6.5), direction=(0, -2, 0)) is None
    with pytest.raises(dt.InvalidArgumentError, match="no length"):
        ws.ground(YARD, (4.5, 5, 6.5), direction=(0, 0, 0))
    with pytest.raises(dt.InvalidArgumentError, match="no collision"):
        ws.move_objects(crate(ws), on_ground=True)
    with pytest.raises(dt.InvalidArgumentError, match="no collision"):
        ws.walk_route(YARD, (4.1, 1.2, 6.5), (4.9, 1.2, 6.5))
    with pytest.raises(dt.InvalidArgumentError):
        ws.walk_route(YARD, (0, 0, 0), (0, 0, 0), height=0.1)
    assert len(ws) == 0


def test_place_model(town, tmp_path):
    game, keys, _ = town
    ws = game.workspace()
    file = tmp_path / "My Crate.glb"
    file.write_bytes(ws.export_model(keys["crate"]))
    done = ws.place_model(file, YARD, (8, 5, 8), collision="box")
    assert done["sample"] == crate(ws) and done["position"] == [8, 5, 8]
    o = ws.object(done["object"])
    assert o["model"] == done["model"] != 0x70010001
    assert o["position"] == [8, 5, 8]
    assert len(ws.history) == 1, "the import and the object are one operation"
    ws.undo()
    assert len(ws) == 0
    with pytest.raises(dt.InvalidArgumentError, match="placement has no `size`"):
        ws.place_model(file, YARD, (8, 5, 8), placement={"size": 2})
    again = ws.place_model(
        file, crate(ws), (8, 5, 8), name="mine", collision=None, placement={"scale": 2, "pivot": "base"}
    )
    assert again["import"]["sizes"]["new"] == [[-1, 0, 0], [1, 2, 0]]
    assert ws.object(again["object"])["model"] == again["model"]
    with pytest.raises(dt.DoctorToolkitError):
        ws.place_model(tmp_path / "missing.glb", YARD, (0, 0, 0))
    assert len(ws.history) == 1


def test_batch_is_one_operation(town):
    game, _, _ = town
    ws = game.workspace()
    name = crate(ws)
    with ws.batch("Three crates in a row") as same:
        assert same is ws
        for i in range(1, 3):
            ws.duplicate_objects(name, offset=(2 * i, 0, 0))
        ws.set_object(name, {LIT: 1})
    assert [h["label"] for h in ws.history] == ["Three crates in a row"]
    assert len(ws.objects(YARD)) == 3
    again = dt.Workspace.__name__ and game.workspace()
    assert again.history == ws.history, "written to disk at the end"
    assert ws.undo() == "Three crates in a row"
    assert len(ws) == 0 and ws.redo() and len(ws.objects(YARD)) == 3


def test_batch_takes_everything_back_on_an_error(town):
    game, _, _ = town
    ws = game.workspace()
    name = crate(ws)
    ws.set_object(name, {LIT: 1})
    with pytest.raises(ZeroDivisionError):
        with ws.batch("Never"):
            ws.duplicate_objects(name)
            1 / 0
    assert len(ws.history) == 1 and len(ws.objects(YARD)) == 1
    # The lock is free again.
    ws.undo()
    with ws.batch("Nothing"):
        pass
    assert ws.undo_label is None and ws.redo_label is not None, "an empty batch records nothing"


def test_batches_nest(town):
    game, _, _ = town
    ws = game.workspace()
    name = crate(ws)
    with ws.batch("Outer"):
        ws.duplicate_objects(name)
        with pytest.raises(RuntimeError):
            with ws.batch("Inner, failed"):
                ws.duplicate_objects(name)
                raise RuntimeError
        with ws.batch("Inner"):
            ws.duplicate_objects(name)
        assert len(ws.objects(YARD)) == 3
        for refused in (ws.undo, ws.redo, ws.reload, ws.apply, ws.unapply):
            with pytest.raises(dt.InvalidArgumentError, match="batch"):
                refused()
    assert [h["label"] for h in ws.history] == ["Outer"]


def test_another_program_cannot_write_during_a_batch(town):
    game, _, _ = town
    ws = game.workspace()
    name = crate(ws)
    ws.set_object(name, {LIT: 1})
    other = game.workspace()
    with ws.batch("Mine"):
        ws.set_object(name, {LIT: None})
        with pytest.raises(dt.DoctorToolkitError):
            other.set_object(name, {LIT: 1})
    other.reload()
    assert LIT not in other.object(name)["attributes"]


@pytest.mark.skipif(corpus_dir() is None, reason="needs EARS_GF2_DIR")
def test_real_level(corpus, tmp_path):
    ws = corpus.workspace(tmp_path / "ws")
    zone = "gf2/miami/local/bonita/high"
    levels = {z["level"] for z in ws.zones()}
    assert "gf2/miami" in levels
    rows = ws.objects(zone, filter="Destructible")
    assert rows
    place = next(r for r in rows if r["position"] and r["model"])
    assert ws.objects(zone, near=place["position"], radius=1)[0]["distance"] <= 1
    under = ws.ground(zone, [place["position"][0], place["position"][1] + 2, place["position"][2]])
    assert under is not None
    (copy,) = ws.duplicate_objects(place["object"], offset=(1, 3, 0))
    (moved,) = ws.move_objects(copy, on_ground=True)
    assert moved["ground"] and abs(moved["new_position"][1] - under["ground"][1]) < 3
    x, y, z = under["ground"]
    hit = ws.ground(zone, (x, y + 2, z), direction=(0, -5, 0))
    assert hit["distance"] == pytest.approx(2, abs=0.1) and under["on"]["object"]
    walk = ws.walk_route(zone, (x, y + 0.2, z), (x + 1, y + 0.2, z))
    assert walk["outcome"] in ("reached", "stuck", "fell", "timed_out")
    assert math.dist(walk["path"][0], (x, y, z)) < 1
    assert ws.undo() and ws.undo() and len(ws) == 0
