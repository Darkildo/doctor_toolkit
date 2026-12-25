"""New streams, SimGroups and resources, on the miniature town."""

import pytest

import doctor_toolkit as dt

from conftest import corpus_dir, snapshot

LEVEL = "gf2/level"
YARD = "gf2/town/yard"
AREA = "gf2/doctor/area"


def test_a_new_area_is_one_batch(town, tmp_path):
    game, keys, root = town
    before = snapshot(root)
    ws = game.workspace()
    raw = tmp_path / "blob.bin"
    raw.write_bytes(b"raw data of a resource")
    with ws.batch("A new area"):
        made = ws.add_stream(AREA, YARD)
        assert made["name"] == AREA and made["parent"] == YARD and len(made["guid"]) == 32
        group = ws.add_simgroup(AREA)
        assert group.startswith(AREA + ":simgroup:")
        added = ws.add_object(group, keys["yard"] + ":0", position=(4, 1, -2))
        assert added["object"] == group + ":0"
        ws.move_objects(added["object"], offset=(1, 0, 0))
        (row,) = ws.objects(AREA)
        assert row["object"] == added["object"] and row["position"] == [5, 1, -2]
        cloned = ws.clone_resources(f"{LEVEL}#0", to=AREA)
        assert len(cloned["added"]) == 2, "the data of the texture comes along"
        assert all(k.startswith(AREA + ":tg4") for k in cloned["added"])
        blob = ws.add_resource(AREA, "0x0badf00d", raw)
        assert ws.data(blob) == b"raw data of a resource"
    assert [h["label"] for h in ws.history] == ["A new area"]
    (stream,) = ws.new_streams
    assert stream["name"] == AREA and set(stream["resources"]) >= {group, blob}
    assert ws.new_streams[0]["tocs"] == made["tocs"]
    # The data of what the workspace added is edited by its key too.
    assert ws.set_data(blob, b"other data")
    assert ws.data(blob) == b"other data"
    ws.undo()
    assert ws.data(blob) == b"raw data of a resource"
    with pytest.raises(dt.InvalidArgumentError, match="already exists"):
        ws.add_stream(AREA, YARD)
    with pytest.raises(dt.InvalidArgumentError, match="on_demand"):
        ws.add_stream("gf2/doctor/other", YARD, load="sometimes")
    assert ws.remove_stream(AREA) >= 4
    assert ws.new_streams == [] and len(ws) == 0
    ws.undo()
    assert ws.objects(AREA)[0]["position"] == [5, 1, -2]
    assert ws.undo() == "A new area" and len(ws) == 0
    assert snapshot(root) == before


def test_apply_and_undo_a_new_stream(town):
    game, keys, root = town
    before = snapshot(root)
    ws = game.workspace()
    with ws.batch("Area"):
        ws.add_stream(AREA, YARD)
        group = ws.add_simgroup(AREA, copy_of=keys["yard"])
    copied = ws.objects(AREA)
    assert len(copied) == 1 and copied[0]["guid"] != ws.objects(YARD)[0]["guid"]
    ws.apply()
    again = dt.Game(root)
    assert again.resource(group).type == "simgroup"
    ws = again.workspace()
    (o,) = ws.objects(AREA)
    ws.move_objects(o["object"], position=(1, 2, 3))
    assert ws.objects(AREA)[0]["position"] == [1, 2, 3]
    ws.unapply()
    assert snapshot(root) == before


def test_simgroup_added_to_a_stream_of_the_game(town):
    game, keys, _ = town
    ws = game.workspace()
    group = ws.add_simgroup(YARD, copy_of=keys["yard"], objects=[0])
    ws.move_objects(group + ":0", position=(7, 7, 7))
    assert ws.object(group + ":0")["position"] == [7, 7, 7]
    with pytest.raises(dt.InvalidArgumentError):
        ws.add_simgroup(YARD, copy_of=keys["yard"], objects=[5])


def test_model_into_a_new_stream(town, tmp_path):
    game, keys, _ = town
    ws = game.workspace()
    file = tmp_path / "crate.glb"
    file.write_bytes(ws.export_model(keys["crate"]))
    ws.add_stream(AREA, YARD)
    head = len(ws.history)
    plain = ws.import_model(
        keys["crate"], file, new_name="big_crate", stream=AREA, collision="box", dry_run=True
    )
    done = ws.import_model(
        keys["crate"],
        file,
        new_name="big_crate",
        stream=AREA,
        collision="box",
        placement={"scale": 2.0, "turn": 90},
    )
    assert len(ws.history) == head + 1
    assert all(k.startswith(AREA + ":") for k in done["added"])
    assert plain != done, "the placement changes the model"
    with pytest.raises(dt.InvalidArgumentError, match="placement has no `size`"):
        ws.import_model(keys["crate"], file, placement={"size": 2})
    with pytest.raises(dt.InvalidArgumentError):
        ws.import_model(keys["crate"], file, stream=AREA)


def test_retarget_by_number_or_key(town, tmp_path):
    game, keys, _ = town
    ws = game.workspace()
    file = tmp_path / "crate.glb"
    file.write_bytes(ws.export_model(keys["crate"]))
    index = game.resource(keys["yard"]).index
    for target in (index, keys["yard"]):
        done = ws.import_model(keys["crate"], file, new_name="mine", retarget=[target])
        (metamodel,) = [k for k in done["added"] if ":metamodel:" in k]
        assert ws.objects(YARD)[0]["model"] == dt.parse_key(metamodel)["ids"][3]
        ws.undo()
    with pytest.raises(dt.InvalidArgumentError, match="not in the stream"):
        ws.import_model(keys["crate"], file, new_name="mine", retarget=[keys["strings"]])


def test_grid_needs_a_level_with_one(town):
    game, _, _ = town
    ws = game.workspace()
    ws.add_stream(AREA, YARD)
    with pytest.raises(dt.DoctorToolkitError):
        ws.add_grid_cell(LEVEL, AREA, (0, 0, 0), (1, 1, 1))
    ws.forget_history()
    assert ws.undo_label is None and ws.new_streams[0]["name"] == AREA


def test_remove_resources_and_what_named_them(town):
    game, keys, _ = town
    ws = game.workspace()
    assert ws.remove_resources([keys["crate"]])
    (user,) = game.index().users([keys["crate"]])
    assert user["users"] == [keys["yard"]] and "still name it" in user["text"]
    assert game.index().users([keys["crate"], keys["yard"]]) == []
    assert ws.undo() and len(ws) == 0


@pytest.mark.skipif(corpus_dir() is None, reason="needs EARS_GF2_DIR")
def test_grid_and_copy_on_the_real_game(corpus, tmp_path):
    ws = corpus.workspace(tmp_path / "ws")
    level = "gf2/miami"
    cells = ws.grid_cells(level)
    assert len(cells) > 50 and not any(c["new"] for c in cells)
    with ws.batch("A zone of my own"):
        ws.add_stream("gf2/doctor/yard", level)
        cell = ws.add_grid_cell(level, "gf2/doctor/yard", (0, 0, 0), (20, 10, 20))
    assert len(ws.grid_cells(level)) == len(cells) + 1
    assert any(c["hash"] == cell["hash"] and c["new"] for c in ws.grid_cells(level))
    ws.remove_grid_cell(level, "gf2/doctor/yard")
    assert len(ws.grid_cells(level)) == len(cells)
    ws.undo()
    assert ws.validate()["ok"]


@pytest.mark.skipif(corpus_dir() is None, reason="needs EARS_GF2_DIR")
def test_model_into_a_new_stream_of_the_real_game(corpus, tmp_path):
    ws = corpus.workspace(tmp_path / "ws")
    near = "gf2/miami/local/bonita/high/hit34stream"
    crate = next(o for o in ws.objects(near, filter="Destructible") if o["model"])
    models = corpus.stream(near).resources("metamodel")
    metamodel = next(r.key for r in models if r.id == crate["model"])
    file = tmp_path / "crate.glb"
    file.write_bytes(ws.export_model(metamodel))
    with ws.batch("A yard"):
        ws.add_stream(AREA, "gf2/miami")
        done = ws.import_model(
            metamodel, file, new_name="doctor_crate", stream=AREA, collision="simple"
        )
        added = next(k for k in done["added"] if ":metamodel:" in k)
        model = dt.parse_key(added)["ids"][3]
        group = ws.add_simgroup(AREA)
        placed = ws.add_object(group, crate["object"], position=crate["position"], model=model)
    assert ws.export_model(added)[:4] == b"glTF", "a model of a stream not in the game yet"
    assert ws.object(placed["object"])["model"] == model
    # The materials come along; what is left are textures of the engine, which
    # the original model lacks in the same way, and the checks accept them.
    assert any(":material:" in k for k in done["shared"])
    left = {m["what"] for m in ws.check_refs([AREA])}
    assert left <= {m["what"] for m in ws.check_refs([near])}
    assert all("texture" in what for what in left)
    assert ws.validate()["ok"]
    assert ws.undo() == "A yard" and len(ws) == 0
