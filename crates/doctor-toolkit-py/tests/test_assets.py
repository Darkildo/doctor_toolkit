"""Materials, textures, collisions, clothes, strings on the miniature town."""

import pytest

import doctor_toolkit as dt

from conftest import corpus_dir

LEVEL = "gf2/level"
TEXTURE = f"{LEVEL}#0"
PARTSDB = f"{LEVEL}#6"


def test_material(town):
    game, keys, _ = town
    ws = game.workspace()
    done = ws.set_material(keys["material"], {"g_Color": [0.1, 0.2, 0.3, 1]})
    (change,) = done["changes"]
    assert change["before"] == [0.5, 0.25, 1, 1] and change["after"][3] == 1
    assert done["changed_copies"] and len(ws.history) == 1
    again = ws.set_material(keys["material"], {"g_Color": [0.1, 0.2, 0.3, 1]})
    assert again["changes"] == [] and len(ws.history) == 1
    for wrong in ({"g_Color": [1]}, {"g_BaseSampler": [1]}, {"g_Nothing": [1]}):
        with pytest.raises(dt.InvalidArgumentError):
            ws.set_material(keys["material"], wrong)
    with pytest.raises(dt.InvalidArgumentError, match="not a material"):
        ws.set_material(TEXTURE, {"g_Color": [1, 1, 1, 1]})


def test_document(town):
    game, keys, _ = town
    ws = game.workspace()
    doc = ws.document(keys["material"])
    at = [p["name"] for p in doc["params"]].index("g_Color")
    done = ws.edit_document(keys["material"], [(f"params/{at}/value", [0, 1, 0, 1])])
    assert done["changed"] and len(ws.history) == 1
    assert ws.document(keys["material"])["params"][at]["value"][1] == 1
    assert '"g_Color"' in ws.document(keys["material"], text=True)
    for wrong in ([("nothing/x", 1)], ["params/g_Nothing"]):
        with pytest.raises(dt.InvalidArgumentError):
            ws.edit_document(keys["material"], wrong)
    with pytest.raises(dt.InvalidArgumentError):
        ws.document(TEXTURE)


def test_retexture(town):
    game, _, _ = town
    ws = game.workspace()
    png = next(iter(game.stream(LEVEL).textures())).to_png(0)
    done = ws.retexture(TEXTURE, png, purpose="color")
    assert done["name"] == "wall" and done["streams"] == [LEVEL]
    with pytest.raises(dt.InvalidArgumentError, match="not a texture"):
        ws.retexture(f"{LEVEL}#2", png)
    with pytest.raises(dt.InvalidArgumentError):
        ws.retexture(TEXTURE, png, purpose="beauty")


def test_collision(town):
    game, keys, _ = town
    ws = game.workspace()
    assert ws.build_collision(keys["crate"], "box", dry_run=True) and len(ws) == 0
    assert ws.build_collision(keys["crate"], "box") and len(ws.history) == 1
    with pytest.raises(dt.InvalidArgumentError, match="flat"):
        ws.build_collision(keys["crate"], "hull")
    with pytest.raises(dt.InvalidArgumentError, match="collision"):
        ws.build_collision(keys["crate"], "ball")


def test_model_states(town):
    game, keys, _ = town
    ws = game.workspace()
    (whole,) = ws.edit_states(keys["crate"])["states"]
    add = {"add": {"name": "S_hurt", "like": whole["name"], "when": ["health=1-50"]}}
    assert ws.edit_states(keys["crate"], [add], dry_run=True)["changed"] and len(ws) == 0
    done = ws.edit_states(keys["crate"], [add])
    # The state of the game drew at every health: it keeps both sides of 1-50.
    names = [whole["name"], "S_hurt", whole["name"] + "_2"]
    assert [s["name"] for s in done["states"]] == names
    assert len(ws.history) == 1
    with pytest.raises(dt.InvalidArgumentError, match="S_none"):
        ws.edit_states(keys["crate"], [{"remove": {"state": "S_none"}}])


def test_clothes(town):
    game, _, _ = town
    ws = game.workspace()
    part = {"name": "mod_cap", "slot": "a_hat", "meshes": ["3333"], "sets": ["db"], "only": True}
    done = ws.add_outfit_part(PARTSDB, part)
    assert done["variant_name"] == "mod_cap" and done["meshes_not_in_stream"] == []
    assert "mod_cap" in str(ws.parts_database(PARTSDB)["parts"])
    with pytest.raises(dt.InvalidArgumentError, match="already has a part"):
        ws.add_outfit_part(PARTSDB, part)
    assert ws.allow_outfit(PARTSDB, {"variant": "hat"})["sets_changed"] == 1
    with pytest.raises(dt.InvalidArgumentError, match="no variant"):
        ws.allow_outfit(PARTSDB, {"variant": "nope"})
    assert len(ws.history) == 2


def test_new_string(town):
    game, keys, _ = town
    ws = game.workspace()
    done = ws.add_string("mod_hello", "Hello")
    assert done["name"] == "mod_hello" and done["tables"] and len(ws.history) == 1
    table = ws.string_table(keys["strings"])
    assert done["hash"] in table.hashes
    with pytest.raises(dt.InvalidArgumentError):
        ws.add_string("mod_hello", "Again")
    ws.undo()
    assert ws.add_string("mod_hello", "Hello", tables=[keys["strings"]])["tables"]
    with pytest.raises(dt.InvalidArgumentError, match="not a table of strings"):
        ws.add_string("mod_other", "Hello", tables=[TEXTURE])


def test_texture_purpose(town):
    game, _, _ = town
    ws = game.workspace()
    texture = next(iter(game.stream(LEVEL).textures()))
    key = game.stream(LEVEL)[0].key
    assert ws.import_texture(key, texture.to_png(0), purpose="alpha").format == "DXT5"


@pytest.mark.skipif(corpus_dir() is None, reason="needs EARS_GF2_DIR")
def test_strings_of_the_real_game(corpus, tmp_path):
    ws = corpus.workspace(tmp_path / "ws")
    done = ws.add_string("doctor_mod_hello", "Hello", {"es": "Hola"})
    texts = dict(text for _, texts in done["tables"] for text in texts)
    assert texts["en"] == "Hello" and texts["es"] == "Hola" and done["warning"] is None
    assert ws.validate()["ok"]


def test_bone_map(town, tmp_path):
    joint = {"joint": "Hips", "bone": "m_pelvis", "used": True}
    tail = {"joint": "Tail", "folded": ["m_pelvis"], "used": True}
    rig = {"map": "own", "name": "Orc", "joints": [joint, tail], "fitted": True, "scale": 0.5}
    path = tmp_path / "orc.toml"
    dt.save_bone_map(rig, path)
    text = path.read_text(encoding="utf-8")
    assert 'Hips = "m_pelvis"' in text and 'Tail = ""' in text
    with pytest.raises(dt.InvalidArgumentError):
        dt.save_bone_map({"name": "no joints"}, path)
    game, keys, _ = town
    ws = game.workspace()
    with pytest.raises(dt.InvalidArgumentError):
        ws.import_model(keys["crate"], tmp_path / "x.glb", skeleton={"bone": {}})
