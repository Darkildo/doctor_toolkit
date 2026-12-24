"""`validate`, `release_check`, `check_refs` and the relations of a mod."""

import pytest

import doctor_toolkit as dt

from conftest import corpus_dir, snapshot


def edited(sample):
    game, keys, root = sample
    ws = game.workspace()
    ws.edit_strings(keys["strings"], {1: "Patch"})
    return game, ws, root


def test_validate(town):
    game, keys, root = town
    before = snapshot(root)
    ws = game.workspace()
    ws.edit_strings(keys["strings"], {1: "Patch"})
    report = ws.validate()
    assert report["ok"] and report["checked_changes"] == 1 and report["checks"]
    assert ws.validate(filter="nothing like it")["checked_changes"] == 0
    crate = ws.objects("gf2/town/yard")[0]["object"]
    ws.set_object(crate, model=0x12345678, force=True)
    report = ws.validate()
    assert any("12345678" in f["what"] for f in report["errors"] + report["warnings"]), report
    assert snapshot(root) == before


def test_release_check(town):
    game, keys, root = town
    before = snapshot(root)
    ws = game.workspace()
    ws.edit_strings(keys["strings"], {1: ""})
    report = ws.release_check("Texts")
    assert report["ok"] and report["trial"]["restored"]
    (empty,) = [i for i in report["issues"] if i["code"] == "empty_text"]
    assert empty["level"] == "warning"
    quick = ws.release_check("Texts", trial=False, relations={"depends": {"no_such_mod": "*"}})
    assert quick.get("trial") is None
    assert "no_such_mod" in str(quick["issues"])
    assert snapshot(root) == before


def test_relations_of_a_mod(town, tmp_path):
    game, keys, _ = town
    ws = game.workspace()
    ws.edit_strings(keys["strings"], {1: "Patch"})
    out = tmp_path / "mod.zip"
    ws.build_mod(
        out,
        "Texts",
        relations={
            "recommends": {"other": ">=1.2"},
            "incompatible": {"enemy": "*"},
            "load_after": ["base"],
            "editions": [],
        },
    )
    info = dt.mod_info(out)
    assert info["recommends"] == {"other": ">=1.2"} and "enemy" in info["incompatible"]
    assert info["load_after"] == ["base"]
    with pytest.raises(dt.InvalidArgumentError, match="relations has no `depend`"):
        ws.build_mod(out, "Texts", relations={"depend": {}})
    with pytest.raises(dt.InvalidArgumentError, match="relations"):
        ws.build_mod(out, "Texts", relations={"load_after": 5})


def test_native_code_of_a_mod(town, tmp_path):
    game, keys, root = town
    ws = game.workspace()
    ws.edit_strings(keys["strings"], {1: "Patch"})
    with pytest.raises(dt.DoctorToolkitError):
        ws.build_mod(tmp_path / "a.zip", "Code", native={"modules": [str(tmp_path / "no.asi")]})
    text = tmp_path / "text.asi"
    text.write_text("not a program")
    with pytest.raises(dt.DoctorToolkitError):
        ws.build_mod(tmp_path / "a.zip", "Code", native={"modules": [str(text)], "plain": True})
    # The smallest file that passes for a 32-bit DLL.
    dll = bytearray(0x100)
    dll[:2], dll[0x3C], dll[0x40:0x44] = b"MZ", 0x40, b"PE\0\0"
    dll[0x44:0x46], dll[0x56:0x58] = (0x014C).to_bytes(2, "little"), (0x2102).to_bytes(2, "little")
    module = tmp_path / "My_Mod.dll"
    module.write_bytes(dll)
    out = tmp_path / "code.zip"
    ws.build_mod(out, "Code", native={"modules": [str(module)], "plain": True, "required": True})
    native = dt.mod_info(out)["native"]
    assert native["required"] and [m["file"] for m in native["modules"]] == ["my_mod.asi"]
    assert not (root / "scripts").exists(), "building installs nothing"


def test_check_refs(town):
    game, _, _ = town
    ws = game.workspace()
    assert ws.check_refs() == [], "no new streams"
    assert isinstance(ws.check_refs("gf2/town/yard"), list)
    with pytest.raises(dt.InvalidArgumentError, match="not found"):
        ws.check_refs(["gf2/nowhere"])


@pytest.mark.skipif(corpus_dir() is None, reason="needs EARS_GF2_DIR")
def test_checks_on_the_real_game(corpus, tmp_path):
    ws = corpus.workspace(tmp_path / "ws")
    zone = "gf2/miami/local/bonita/high"
    first = next(o for o in ws.objects(zone, filter="Destructible") if o["model"])
    stream = first["object"].split(":")[0]
    before = ws.check_refs([stream])
    ws.duplicate_objects(first["object"], offset=(1, 0, 0))
    assert ws.validate()["ok"]
    assert ws.check_refs(stream) == before


def test_release_check_of_a_file(town, tmp_path):
    game, keys, root = town
    ws = game.workspace()
    ws.edit_strings(keys["strings"], {1: "Patch"})
    out = tmp_path / "mod.zip"
    ws.build_mod(out, "Texts")
    before = snapshot(root)
    report = dt.release_check(game, out, dir=tmp_path)
    assert report["ok"] and report["trial"]["restored"] and report["mod"]["name"] == "Texts"
    assert dt.release_check(game, out, trial=False).get("trial") is None
    assert snapshot(root) == before
    (tmp_path / "not_a_mod.zip").write_bytes(b"nothing")
    try:
        broken = dt.release_check(game, tmp_path / "not_a_mod.zip", trial=False)
    except dt.DoctorToolkitError:
        pass
    else:
        assert not broken["ok"]


def test_saves_are_read_only(tmp_path):
    assert dt.read_save(tmp_path) == []
    file = tmp_path / "save.dat"
    file.write_bytes(b"nothing of a save")
    with pytest.raises(dt.DoctorToolkitError):
        dt.read_save(file)
    assert file.read_bytes() == b"nothing of a save"
    assert isinstance(dt.find_games(), list)
