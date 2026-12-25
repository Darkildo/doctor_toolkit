"""Projects on a synthetic game: make, status, build, mod (docs/project.md)."""

import json
import sys

import pytest

import doctor_toolkit as dt
from conftest import snapshot


def test_project_builds_changed_files_into_the_workspace(sample, tmp_path):
    game, keys, root = sample
    original = snapshot(root)
    project = dt.Project.create(game, tmp_path / "mod", name="Sample Mod", streams=["gf2/level"])
    assert project.id == "sample-mod"
    entries = {e["keys"][0]: e for e in project.entries()}
    assert entries[keys["texture_header"]]["kind"] == "texture"
    assert entries[keys["strings"]]["kind"] == "strings"
    assert entries[keys["vfx"]]["kind"] == "raw"
    assert project.status()["to_build"] == 0
    assert project.build()["built"] == []

    # Edit the strings and the raw data of the effect.
    strings = project.root / entries[keys["strings"]]["files"][0]
    doc = json.loads(strings.read_text())
    doc["entries"][0]["text"] = "Hi"
    strings.write_text(json.dumps(doc))
    (project.root / entries[keys["vfx"]]["files"][0]).write_bytes(b"ember\0")
    states = {e["id"]: e["state"] for e in project.status()["entries"]}
    assert sorted(s for s in states.values() if s != "unchanged") == ["modified", "modified"]

    report = project.build()
    assert report["errors"] == [] and len(report["built"]) == 2
    assert report["seq"] is not None
    ws = game.workspace()
    assert ws.read(keys["vfx"]) == b"ember\0"
    assert ws.string_table(keys["strings"]).items()[0][1] == "Hi"
    assert project.build()["built"] == []

    # The project opens again; a mod holds its two changes.
    again = dt.Project(project.root, game=game)
    assert again.status()["to_build"] == 0
    info = again.build_mod(tmp_path / "mod.zip")
    assert info["resources"] == 2
    assert dt.mod_info(tmp_path / "mod.zip")["id"] == "sample-mod"
    assert snapshot(root) == original

    # A broken file is an error with its path; the rest still builds.
    strings.write_text("{")
    report = project.build()
    assert len(report["errors"]) == 1 and report["errors"][0].startswith(
        entries[keys["strings"]]["files"][0]
    )


def test_project_entries_convert(town, tmp_path):
    game, _, _ = town
    project = dt.Project.create(game, tmp_path / "mod", name="Sample Mod")
    documents = [e["id"] for e in project.entries() if e["kind"] == "document"]
    assert documents
    done = project.convert(documents, to="raw")
    assert len(done["converted"]) == len(documents) and done["kept"] == []
    assert project.status()["to_build"] == 0
    assert [new for _, new in project.convert([new for _, new in done["converted"]])[
        "converted"
    ]] == documents
    assert project.status()["to_build"] == 0


def test_project_object_guids_come_from_names():
    a = dt.project_object_guid("mod:simgroup:00000004", "lamp")
    assert a == dt.project_object_guid("mod:simgroup:00000004", "lamp")
    assert a != dt.project_object_guid("mod:simgroup:00000004", "lamp2")
    # The canonical GUID of the tool: machine name `XDOCTORTKX`.
    assert bytes.fromhex(a)[8:16] == b"DOCTORTK"
    assert bytes.fromhex(a)[3:4] == b"X"


def test_a_project_folder_must_be_new(sample, tmp_path):
    game, _, _ = sample
    folder = tmp_path / "busy"
    folder.mkdir()
    (folder / "file.txt").write_text("x")
    with pytest.raises(dt.InvalidArgumentError, match="not empty"):
        dt.Project.create(game, folder, streams=["gf2/level"])


def test_an_empty_project_gets_the_sources_of_its_workspace(sample, tmp_path):
    game, keys, root = sample
    original = snapshot(root)
    project = dt.Project.create(game, tmp_path / "doc", name="Yard Mod", empty=True)
    assert project.id == "yard-mod" and project.entries() == []
    assert (project.root / "project.toml").is_file()
    assert not (project.root / "workspace").exists() and not (project.root / "src").exists()
    with pytest.raises(dt.InvalidArgumentError, match="empty project"):
        dt.Project.create(game, tmp_path / "x", streams=["gf2/level"], empty=True)
    assert project.sources()["added"] == []

    # An edit in the project's own workspace gets a source file.
    ws = game.workspace(project.root / "workspace")
    ws.set_data(keys["vfx"], b"ember\0")
    report = project.sources()
    # The bytes are no effect: the entry stays raw data, with the reason.
    assert len(report["added"]) == 1 and len(report["notes"]) == 1
    entry = project.entries()[0]
    assert entry["keys"] == [keys["vfx"]] and entry["kind"] == "raw"
    assert (project.root / entry["files"][0]).read_bytes() == b"ember\0"
    assert project.status()["to_build"] == 0
    assert project.sources()["added"] == []
    # Nothing of it is in the game folder.
    assert snapshot(root) == original
    assert not (root / "_doctor_toolkit").exists()


def strings_file(project, keys):
    return next(
        project.root / e["files"][0] for e in project.entries() if keys["strings"] in e["keys"]
    )


def set_text(path, text):
    doc = json.loads(path.read_text())
    doc["entries"][0]["text"] = text
    path.write_text(json.dumps(doc))


def test_an_edit_on_both_sides_is_a_conflict(sample, tmp_path):
    game, keys, _ = sample
    project = dt.Project.create(game, tmp_path / "mod", streams=["gf2/level"])
    path = strings_file(project, keys)
    set_text(path, "Built")
    project.build()
    set_text(path, "File")
    ws = game.workspace()
    ws.edit_strings(keys["strings"], {ws.string_table(keys["strings"]).items()[0][0]: "Workspace"})

    report = project.build()
    assert report["built"] == [] and len(report["conflicts"]) == 1
    with pytest.raises(dt.DoctorToolkitError, match="changed"):
        project.pull()
    assert "File" in path.read_text()
    ws = game.workspace()
    assert ws.string_table(keys["strings"]).items()[0][1] == "Workspace"

    # A mod would lack the file.
    out = tmp_path / "mod.zip"
    with pytest.raises(dt.InvalidArgumentError, match="stale_ok"):
        project.build_mod(out)
    assert not out.exists()
    assert project.build_mod(out, stale_ok=True)["resources"] == 1

    assert project.build(take_files=True)["conflicts"] == []
    assert game.workspace().string_table(keys["strings"]).items()[0][1] == "File"
    assert project.build_mod(out)["resources"] == 1


@pytest.mark.skipif(sys.platform == "win32", reason="the test takes the lock with flock")
def test_a_locked_workspace_is_not_written(sample, tmp_path):
    import fcntl

    game, keys, _ = sample
    project = dt.Project.create(game, tmp_path / "mod", streams=["gf2/level"])
    ws = game.workspace()
    ws.set_data(keys["vfx"], b"before")
    set_text(strings_file(project, keys), "Locked")
    with (ws.dir / "lock").open("a+") as lock:
        fcntl.flock(lock, fcntl.LOCK_EX | fcntl.LOCK_NB)
        for write in (
            lambda: ws.set_data(keys["vfx"], b"after"),
            ws.undo,
            ws.apply,
            project.build,
        ):
            with pytest.raises(dt.DoctorToolkitError, match="open for writing"):
                write()
        assert len(project.build(dry_run=True)["built"]) == 1
    assert game.workspace().read(keys["vfx"]) == b"before"
    assert project.build()["errors"] == []


def test_a_script_does_not_write_over_an_edit_made_meanwhile(sample):
    game, keys, _ = sample
    ws = game.workspace()
    ws.set_data(keys["vfx"], b"first")
    other = game.workspace()
    other.set_data(keys["strings"], other.read(keys["strings"]) + b"\0")
    with pytest.raises(dt.InvalidArgumentError, match="reopen"):
        ws.set_data(keys["vfx"], b"second")
    ws.reload()
    ws.set_data(keys["vfx"], b"second")
    assert len(game.workspace()) == 2


def test_base_and_release_check_of_a_project(sample, tmp_path):
    game, keys, _ = sample
    project = dt.Project.create(game, tmp_path / "mod", name="On a base", streams=["gf2/level"])
    assert project.base is None and project.check_base() == []
    with pytest.raises(dt.InvalidArgumentError, match="record_base"):
        project.bring_base()

    # The mod the project is made on.
    ws = game.workspace(tmp_path / "ws")
    ws.edit_strings(keys["text"], {1: "Yeah"})
    ws.build_mod(tmp_path / "under.zip", "Under", version="1.1")
    mods = game.mods()
    mods.install(tmp_path / "under.zip")
    assert project.record_base() == ["under"], "installed, not written into the game"
    mods.apply()
    assert project.record_base() == []
    assert [m["id"] for m in project.base["mod"]] == ["under"]
    assert project.check_base() == []

    mods = game.mods()
    mods.unapply()
    mods.enable("under", False)
    (difference,) = project.check_base()
    assert "under" in difference.lower()
    brought = project.bring_base()
    assert brought["written"] and project.check_base() == []

    report = project.release_check(trial=False)
    assert report["issues"], "nothing is edited yet"
