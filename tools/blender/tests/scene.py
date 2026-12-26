"""What the panel's operators do with a scene of several models, run in
headless Blender without a game (a stand-in for the `doctor_toolkit` module
records what the export hands over):

    blender -b --factory-startup --python scene.py

- the export goes to the model the selected objects come from, or is refused;
- each linked file gets its own objects, the others keep their bytes;
- Check changes no weights, selection or active object, after an error too;
- what an export leaves out is named.
"""

from __future__ import annotations

import json
import os
import struct
import sys
import tempfile
import traceback
import types

import bpy

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, os.path.dirname(HERE))


def document(path: str) -> tuple[dict, bytes]:
    with open(path, "rb") as f:
        data = f.read()
    length = struct.unpack_from("<I", data, 12)[0]
    return json.loads(data[20 : 20 + length]), data[28 + length :]


def names(path: str) -> list[str]:
    doc, _ = document(path)
    return sorted(n["name"] for n in doc["nodes"] if "mesh" in n)


def weights(path: str) -> list[tuple]:
    doc, buffer = document(path)
    out = []
    for primitive in (p for m in doc["meshes"] for p in m["primitives"]):
        assert "WEIGHTS_1" not in primitive["attributes"]
        if "WEIGHTS_0" not in primitive["attributes"]:
            continue
        accessor = doc["accessors"][primitive["attributes"]["WEIGHTS_0"]]
        view = doc["bufferViews"][accessor["bufferView"]]
        start = view.get("byteOffset", 0) + accessor.get("byteOffset", 0)
        for i in range(accessor["count"]):
            out.append(struct.unpack_from("<4f", buffer, start + 16 * i))
    return out


class Calls:
    """Stands for the toolkit: remembers every import."""

    def __init__(self):
        self.log: list[dict] = []
        self.fail = False

    def Game(self, path):  # noqa: N802
        return self

    def workspace(self, folder):
        return self

    def import_model(self, key, path, **options):
        if self.fail:
            raise ValueError("refused")
        doc, _ = document(path)
        entry = {"key": key, "names": names(path), **options}
        if doc.get("skins"):
            entry["weights"] = weights(path)
        self.log.append(entry)
        return {"mode": "replace"}


calls = Calls()


def clear():
    for obj in list(bpy.data.objects):
        bpy.data.objects.remove(obj, do_unlink=True)


def cube(name: str, x: float = 0.0):
    bpy.ops.mesh.primitive_cube_add(location=(x, 0, 0))
    obj = bpy.context.object
    obj.name = name
    return obj


def select(*objects):
    for obj in bpy.context.view_layer.objects:
        obj.select_set(obj in objects)
    bpy.context.view_layer.objects.active = objects[0] if objects else None


def refused(operator, words: str):
    try:
        result = operator()
    except RuntimeError as error:
        assert words in str(error), f"{error} (expected: {words})"
        return
    raise AssertionError(f"{result} instead of a refusal with: {words}")


def the_export_goes_to_the_selected_model(core, state):
    a, b = cube("A"), cube("B", 3)
    core.remember([a], "mesh:A", "/game")
    core.remember([b], "mesh:B", "/game")
    state.game_dir = "/game"
    # As after the import of B.
    state.target_key = state.filled_key = "mesh:B"
    select(a)
    bpy.ops.doctor_toolkit.export_model()
    last = calls.log[-1]
    assert (last["key"], last["names"]) == ("mesh:A", ["A"]), last
    assert last["dry_run"] is False
    count = len(calls.log)
    select()
    refused(bpy.ops.doctor_toolkit.export_model, "nothing is selected")
    select(a, b)
    refused(bpy.ops.doctor_toolkit.export_model, "several models")
    # Another key by hand is a question, unless it is said to be meant.
    state.target_key = "mesh:C"
    select(a)
    refused(bpy.ops.doctor_toolkit.export_model, "Over another model")
    assert len(calls.log) == count
    state.over_other = True
    state.states = "all"
    bpy.ops.doctor_toolkit.export_model()
    assert (calls.log[-1]["key"], calls.log[-1]["states"]) == ("mesh:C", "all")
    # A new object goes where the field says.
    state.over_other = False
    state.states = ""
    new = cube("new")
    select(new)
    bpy.ops.doctor_toolkit.export_model()
    assert calls.log[-1]["key"] == "mesh:C" and "states" not in calls.log[-1]
    # With the parts of one model it is a part of it.
    state.target_key = ""
    select(a, new)
    bpy.ops.doctor_toolkit.export_model()
    assert (calls.log[-1]["key"], calls.log[-1]["names"]) == ("mesh:A", ["A", "new"])


def linked_files_keep_their_own_objects(core, state):
    with tempfile.TemporaryDirectory() as folder:
        first, second = (os.path.join(folder, n) for n in ("first.glb", "second.glb"))
        for name, path in (("one", first), ("two", second)):
            obj = cube(name)
            select(obj)
            bpy.ops.export_scene.gltf(filepath=path, use_selection=True)
            clear()
        bpy.ops.doctor_toolkit.link_open(filepath=first)
        bpy.ops.doctor_toolkit.link_open(filepath=second)
        read = lambda path: open(path, "rb").read()  # noqa: E731
        before = read(first)
        one, two = bpy.data.objects["one"], bpy.data.objects["two"]
        two.data.vertices[0].co.x += 1
        old = read(second)
        select(two)
        bpy.ops.doctor_toolkit.link_save()
        assert read(first) == before, "the other file changed"
        assert read(second) != old and names(second) == ["two"], names(second)
        # The file opened last is not where the first model goes.
        select(one)
        old = read(second)
        bpy.ops.doctor_toolkit.link_save()
        assert read(second) == old and names(first) == ["one"], names(first)
        select()
        refused(bpy.ops.doctor_toolkit.link_save, "several linked files")
        select(one, two)
        refused(bpy.ops.doctor_toolkit.link_save, "several linked files")
        try:
            core.save_linked([one, two], first)
        except RuntimeError as error:
            assert "another linked file" in str(error), error
        else:
            raise AssertionError("two files' objects in one")
        assert read(second) == old
        # A new part of the selection joins the file, by any spelling of it.
        one[core.LINK] = os.path.join(folder, ".", "first.glb")
        part = cube("part")
        select(one, part)
        bpy.ops.doctor_toolkit.link_save()
        assert names(first) == ["one", "part"], names(first)
        assert sorted(os.listdir(folder)) == ["first.glb", "second.glb"]


def rig():
    """A cube on five bones, a fifth of every vertex each."""
    data = bpy.data.armatures.new("rig")
    armature = bpy.data.objects.new("rig", data)
    bpy.context.scene.collection.objects.link(armature)
    bpy.context.view_layer.update()
    select(armature)
    bpy.ops.object.mode_set(mode="EDIT")
    for i in range(5):
        bone = data.edit_bones.new(f"bone{i}")
        bone.head, bone.tail = (i, 0, 0), (i, 0, 1)
    bpy.ops.object.mode_set(mode="OBJECT")
    mesh = cube("body")
    for i in range(5):
        group = mesh.vertex_groups.new(name=f"bone{i}")
        group.add(range(len(mesh.data.vertices)), 0.2 + 0.01 * i, "REPLACE")
    mesh.modifiers.new("Armature", "ARMATURE").object = armature
    return mesh, armature


def scene_state():
    mesh = bpy.data.objects["body"]
    return (
        [[(g.group, g.weight) for g in v.groups] for v in mesh.data.vertices],
        sorted(o.name for o in bpy.context.selected_objects),
        bpy.context.view_layer.objects.active.name,
    )


def check_leaves_the_scene_alone(core, state):
    mesh, _ = rig()
    other = cube("other", 5)
    core.remember([mesh], "mesh:A", "/game")
    core.remember([other], "", "")
    state.game_dir = "/game"
    select(other, mesh)
    before = scene_state()
    for operator in (bpy.ops.doctor_toolkit.check_export, bpy.ops.doctor_toolkit.export_model):
        operator()
        assert scene_state() == before, f"{operator} changed the scene"
        # The file has what the game takes: four weights that make one.
        found = calls.log[-1]["weights"]
        assert found and all(abs(sum(w) - 1) < 1e-4 and min(w) > 0.2 for w in found), found
    lines = [line.text for line in state.plan]
    assert any("8 vertex(es) limited" in t and "scene keeps" in t for t in lines), lines
    calls.fail = True
    refused(bpy.ops.doctor_toolkit.check_export, "refused")
    calls.fail = False
    assert scene_state() == before
    other.hide_set(True)
    select(mesh)
    before = scene_state()
    try:
        core.export_glb([mesh, other], os.devnull)
    except RuntimeError as error:
        assert "hidden object(s)" in str(error), error
    else:
        raise AssertionError("a hidden object is missing in the file without a word")
    assert scene_state() == before
    # The button changes them.
    bpy.ops.doctor_toolkit.fix_weights()
    assert all(len(v.groups) == 4 for v in mesh.data.vertices)


def what_is_left_out_is_named(core, state):
    a = cube("A")
    core.remember([a], "mesh:A", "/game")
    state.game_dir = "/game"
    a.modifiers.new("Mirror", "MIRROR")
    a.shape_key_add(name="Basis")
    a.shape_key_add(name="fat").value = 0.5
    select(a)
    bpy.ops.doctor_toolkit.check_export()
    lines = [line.text for line in state.plan]
    assert any("Mirror" in t and "Apply them" in t for t in lines), lines
    assert any("fat" in t and "basic shape" in t for t in lines), lines


def states_and_shape_keys_go_with_the_file(core, state):
    a, b = cube("pump"), cube("pump.001", 3)
    b.shape_key_add(name="Basis")
    fat = b.shape_key_add(name="fat")
    fat.data[0].co.z += 0.5
    core.remember([a, b], "metamodel:A", "/game")
    state.game_dir = "/game"
    select(b)
    bpy.ops.doctor_toolkit.tag_objects(tag="damaged")
    assert b.name == "pump@damaged", b.name
    bpy.ops.doctor_toolkit.tag_objects(tag="own", state="S_Open")
    assert b.name == "pump@S_Open", b.name
    bpy.ops.doctor_toolkit.tag_objects(tag="none")
    assert b.name.startswith("pump") and "@" not in b.name, b.name
    bpy.ops.doctor_toolkit.tag_objects(tag="lod1")
    more = bpy.context.scene.doctor_toolkit_shapes
    select(a, b)
    path = os.path.join(tempfile.mkdtemp(), "pump.glb")
    core.export_glb([a, b], path)
    assert names(path) == ["pump", "pump@lod1"], names(path)
    doc, _ = document(path)
    keyed = [m for m in doc["meshes"] if m.get("extras", {}).get("targetNames")]
    assert [m["extras"]["targetNames"] for m in keyed] == [["fat"]], doc["meshes"]
    assert all(set(t) == {"POSITION"} for t in keyed[0]["primitives"][0]["targets"])
    bpy.ops.doctor_toolkit.check_export()
    assert "new_states" not in calls.log[-1] and "make_lods" not in calls.log[-1]
    more.new_states = True
    more.state_when = "damaged: health=1-50; lod2: distance=80-"
    more.make_far = True
    bpy.ops.doctor_toolkit.check_export()
    last = calls.log[-1]
    assert last["new_states"] and last["make_lods"] == ["lod1=25"], last
    assert last["state_when"] == ["damaged: health=1-50", "lod2: distance=80-"], last


def main() -> int:
    sys.modules["doctor_toolkit"] = module = types.ModuleType("doctor_toolkit")
    module.Game = calls.Game
    module.__file__ = __file__
    import doctor_toolkit_blender as addon
    from doctor_toolkit_blender import core

    addon.register()
    failed = 0
    for test in (
        the_export_goes_to_the_selected_model,
        linked_files_keep_their_own_objects,
        check_leaves_the_scene_alone,
        what_is_left_out_is_named,
        states_and_shape_keys_go_with_the_file,
    ):
        clear()
        state = bpy.context.scene.doctor_toolkit
        for name in ("target_key", "filled_key", "over_other", "states", "game_dir", "link_path"):
            if hasattr(state, name):
                state.property_unset(name)
        try:
            test(core, state)
        except Exception:  # noqa: BLE001
            traceback.print_exc()
            failed += 1
            print(f"FAILED {test.__name__}")
        else:
            print(f"ok {test.__name__}")
    addon.unregister()
    return 1 if failed else 0


if __name__ == "__main__":
    code = main()
    sys.stdout.flush()
    os._exit(code)
