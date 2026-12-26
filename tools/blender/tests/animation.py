"""Clips and skeletons of other programs through Blender, headless:

    blender -b --factory-startup --python animation.py -- \\
        --game "/path/to/The Godfather II" --work /tmp/work --module-path DIR --people DIR

`--people` is the folder `cargo test -p doctor-toolkit --lib write_people --
--ignored` writes with `PERSON_DIR` set: bodies with a walk on the skeletons of
Mixamo and Unreal Engine (`mixamo.glb`, `ue4.fbx`…).

1. A clip of the game becomes an action and goes back unchanged: the bones
   stand where they stood.
2. Every body comes into Blender by its own importers and leaves through the
   add-on: the model over a jacket, the action over the walk. The feet of the
   clip step as far as in the file, whatever the skeleton.
3. The FBX Blender writes of such a body gives the same.

The game is only read: the two streams are copied into `--work`.
"""

from __future__ import annotations

import argparse
import math
import os
import shutil
import sys
import traceback

import bpy

HERE = os.path.dirname(os.path.abspath(__file__))
sys.path.insert(0, HERE)
sys.path.insert(0, os.path.dirname(HERE))

import glb  # noqa: E402
from roundtrip import clear_scene, copy_game  # noqa: E402

PEOPLE = "gf2/globalfolder/characters/allcharacters"
JACKET = PEOPLE + ":mesh:2bfd5fdb"
CLIPS = "gf2/globals_global"
BANK = CLIPS + ":bnk:c0e2841d"
# Metres the walk of the bodies goes.
WAY = 1.4


def args():
    argv = sys.argv[sys.argv.index("--") + 1 :] if "--" in sys.argv else []
    p = argparse.ArgumentParser()
    p.add_argument("--game", required=True)
    p.add_argument("--work", required=True)
    p.add_argument("--module-path", default="")
    p.add_argument("--people", required=True)
    return p.parse_args(argv)


def qmul(a, b):
    ax, ay, az, aw = a
    bx, by, bz, bw = b
    return (
        aw * bx + ax * bw + ay * bz - az * by,
        aw * by - ax * bz + ay * bw + az * bx,
        aw * bz + ax * by - ay * bx + az * bw,
        aw * bw - ax * bx - ay * by - az * bz,
    )


def turn(q, v):
    x, y, z, _ = qmul(qmul(q, (*v, 0.0)), (-q[0], -q[1], -q[2], q[3]))
    return (x, y, z)


def places(data: bytes) -> dict[str, list[tuple]]:
    """Where every joint of the first animation is, a place per key."""
    doc, binary = glb.read(data)
    nodes = doc["nodes"]
    parent = {c: i for i, n in enumerate(nodes) for c in n.get("children", [])}
    animation = doc["animations"][0]
    keys: dict[tuple, list] = {}
    for channel in animation["channels"]:
        target = channel["target"]
        sampler = animation["samplers"][channel["sampler"]]
        keys[target["node"], target["path"]] = glb.accessor(doc, binary, sampler["output"])
    frames = max(len(v) for v in keys.values())
    out: dict[str, list[tuple]] = {n.get("name", ""): [] for n in nodes}
    for f in range(frames):
        world: dict[int, tuple] = {}

        def of(i, f=f, world=world):
            if i in world:
                return world[i]
            node = nodes[i]
            r = keys.get((i, "rotation"))
            t = keys.get((i, "translation"))
            q = r[min(f, len(r) - 1)] if r else tuple(node.get("rotation", (0, 0, 0, 1)))
            p = t[min(f, len(t) - 1)] if t else tuple(node.get("translation", (0, 0, 0)))
            if i in parent:
                pq, pp = of(parent[i])
                moved = turn(pq, p)
                q, p = qmul(pq, q), tuple(a + b for a, b in zip(pp, moved))
            world[i] = (q, p)
            return world[i]

        for i, node in enumerate(nodes):
            out[node.get("name", "")].append(of(i)[1])
    return out


def apart(a, b) -> float:
    return math.dist(a, b)


class Check:
    def __init__(self):
        self.failures: list[str] = []

    def __call__(self, ok: bool, what: str) -> None:
        print(("ok      " if ok else "FAILED  ") + what)
        if not ok:
            self.failures.append(what)


def bring(path: str):
    """The body of a file by Blender's own importer: its armature and meshes."""
    clear_scene()
    for action in list(bpy.data.actions):
        bpy.data.actions.remove(action)
    if path.endswith(".fbx"):
        bpy.ops.import_scene.fbx(filepath=path)
    else:
        bpy.ops.import_scene.gltf(filepath=path)
    armature = next(o for o in bpy.data.objects if o.type == "ARMATURE")
    meshes = [o for o in bpy.data.objects if o.type == "MESH" and o.find_armature() == armature]
    return armature, meshes


def main() -> int:
    a = args()
    import doctor_toolkit_blender as addon
    from doctor_toolkit_blender import animation, core

    dt = core.load_toolkit(a.module_path)
    addon.register()
    os.makedirs(a.work, exist_ok=True)
    os.environ.setdefault("DOCTOR_TOOLKIT_CACHE_DIR", os.path.join(a.work, "cache"))
    root = copy_game(a.game, a.work, [PEOPLE, CLIPS], dt)
    game = dt.Game(root)
    number = core.game_index(dt, root).search(BANK, 2)[0]["index"]
    check = Check()

    def workspace(name: str) -> str:
        path = os.path.join(a.work, f"ws-{name}")
        shutil.rmtree(path, ignore_errors=True)
        return path

    def clip_places(ws_dir: str) -> dict:
        data = animation.bank_data(dt, root, BANK, ws_dir)
        return places(dt.animation_glb(game, CLIPS, number, clips=["walk"], data=data))

    def the_games_own_clip() -> None:
        ws_dir = workspace("own")
        before = clip_places(ws_dir)
        clear_scene()
        banks = animation.find_banks(core.game_index(dt, root), "c0e2841d")
        check([b["key"] for b in banks] == [BANK], "the bank is found")
        armature, _ = animation.import_clip(dt, root, BANK, "walk", ws_dir)
        check(len(armature.data.bones) > 90, f"{len(armature.data.bones)} bones")
        summary, notes = animation.export_clip(dt, root, BANK, "walk", armature, workspace_dir=ws_dir)
        for line in animation.summary_lines(summary) + notes:
            print("        " + line)
        check(not summary.get("rig"), "the skeleton is the game's own")
        after = clip_places(ws_dir)
        worst = max(
            apart(p, q)
            for bone, way in before.items()
            for p, q in zip(way, after[bone])
        )
        check(len(after["m_root"]) == len(before["m_root"]), "as many keys as before")
        check(worst < 0.003, f"every bone within {worst:.4f} of where it was")
        # As a new clip.
        summary, _ = animation.export_clip(
            dt, root, BANK, "doctor_step", armature, add=True, workspace_dir=ws_dir
        )
        names = [c["name"] for c in animation.clips_of(dt, animation.bank_data(dt, root, BANK, ws_dir))]
        check("doctor_step" in names, "a new clip is added")
        history = [op["label"] for op in game.workspace(ws_dir).history]
        check(len(history) == 2, f"one operation each: {history}")

    def the_panel() -> None:
        """The operators as the buttons run them, a file of a bone map too."""
        clear_scene()
        scene = bpy.context.scene
        scene.doctor_toolkit.game_dir = root
        rig = scene.doctor_toolkit_rig
        rig.query = "c0e2841d"
        bpy.ops.doctor_toolkit.find_bank()
        check(rig.bank == BANK and len(rig.clips) > 300, f"panel: {len(rig.clips)} clips")
        rig.clip_index = [c.clip for c in rig.clips].index("walk")
        done = bpy.ops.doctor_toolkit.import_clip()
        check("FINISHED" in done and bpy.context.object is not None, "panel: the clip is imported")
        done = bpy.ops.doctor_toolkit.check_clip()
        check("FINISHED" in done, f"panel: {scene.doctor_toolkit.message}")
        armature, _ = bring(os.path.join(a.people, "ue5.glb"))
        for obj in bpy.data.objects:
            obj.select_set(obj == armature)
        table = os.path.join(a.work, "bones.toml")
        with open(table, "w", encoding="utf-8") as f:
            f.write('version = 1\nname = "Mine"\n[bones]\npelvis = "m_pelvis"\nhead = "m_neck2"\n')
        rig.bone_map = table
        rig.add, rig.new_clip = True, "doctor_nod"
        done = bpy.ops.doctor_toolkit.export_clip()
        lines = [line.text for line in scene.doctor_toolkit.plan]
        check("FINISHED" in done and any("Mine" in line for line in lines), f"panel: {lines[:2]}")
        rig.bone_map, rig.add = "", False

    def step(way: dict) -> float:
        """How far apart the ankles get along the walk."""
        return max(abs(l[2] - r[2]) for l, r in zip(way["l_ankle"], way["r_ankle"]))

    def a_body(file: str, name: str, steps: list[float]) -> None:
        ws_dir = workspace(name)
        armature, meshes = bring(file)
        check(bool(meshes), f"{name}: {len(armature.data.bones)} bones, {len(meshes)} mesh(es)")
        ready = core.prepare_for_export([armature, *meshes])
        check(not ready.errors, f"{name}: {ready.errors or 'ready to export'}")
        plan = core.export_to_workspace(dt, root, JACKET, [armature, *meshes], workspace_dir=ws_dir)
        rig = plan.get("rig") or {}
        wanted = "mixamo" if "mixamo" in name else name[:3]
        check(rig.get("map") == wanted and rig["fitted"], f"{name}: model on {rig.get('name')}")
        tall = [p for t in glb.triangles(
            game.workspace(ws_dir).export_model(JACKET, core.game_index(dt, root))
        ) for p in t[0]]
        height = max(p[1] for p in tall) - min(p[1] for p in tall)
        check(0.95 < height < 1.1, f"{name}: {height:.3f} tall in the game's size")
        summary, _ = animation.export_clip(dt, root, BANK, "walk", armature, workspace_dir=ws_dir)
        check((summary.get("rig") or {}).get("map") == wanted, f"{name}: the clip too")
        way = clip_places(ws_dir)
        went = way["m_root"][-1][2] - way["m_root"][0][2]
        check(abs(went - WAY * summary["scale"]) < 0.02, f"{name}: the root goes {went:.3f}")
        low = min(p[1] for side in "lr" for p in way[f"{side}_ankle"])
        check(0.02 < low < 0.08, f"{name}: ankles no lower than {low:.3f}")
        steps.append(step(way))
        print(f"        {name}: steps {steps[-1]:.3f}")

    try:
        the_games_own_clip()
        the_panel()
        for kind in ("mixamo", "ue4", "ue5"):
            steps: list[float] = []
            for suffix in ("glb", "fbx"):
                a_body(os.path.join(a.people, f"{kind}.{suffix}"), f"{kind}-{suffix}", steps)
            # What Blender itself writes: other axes of the bones, centimetres.
            armature, meshes = bring(os.path.join(a.people, f"{kind}.glb"))
            again = os.path.join(a.work, f"{kind}-again.fbx")
            for obj in bpy.data.objects:
                obj.select_set(obj == armature or obj in meshes)
            bpy.ops.export_scene.fbx(
                filepath=again, use_selection=True, add_leaf_bones=False, bake_anim=True
            )
            a_body(again, f"{kind}-again", steps)
            check(max(steps) - min(steps) < 0.02, f"{kind}: the same steps every way: {steps}")
    except Exception:  # noqa: BLE001
        traceback.print_exc()
        check.failures.append("exception")
    addon.unregister()
    if check.failures:
        print("FAILED:", *check.failures, sep="\n  ")
        return 1
    print("animations OK")
    return 0


if __name__ == "__main__":
    code = main()
    sys.stdout.flush()
    os._exit(code)
