"""Clips of the game and skeletons of other programs in Blender.

Everything here works without the user interface, as `core` does; the
operators are in `anim_ui.py`.

- `import_clip`: a clip of an animation bank (the workspace version) as an
  action, on the armature of an imported character or on an armature of its
  own;
- `export_clip`: the action of an armature into the bank, over a clip or as a
  new one. The armature may be the game's, Mixamo's or an Unreal Engine
  mannequin: the toolkit recognises it and fits the motion;
- `skeleton_choice`: what the import of a model or a clip is told about the
  skeleton (bone map, pose).
"""

from __future__ import annotations

import contextlib
import json
import os
import struct
import tempfile
from typing import Any, Iterable, Optional

import bpy

from . import core

# Custom properties of an armature with a clip of the game.
BANK = "doctor_toolkit_bank"
CLIP = "doctor_toolkit_clip"

# Frames a second of the game's clips.
FRAME_RATE = 29.97

EXPORT_OPTIONS = {
    "export_format": "GLB",
    "use_selection": True,
    "export_yup": True,
    "export_apply": False,
    "export_skins": True,
    "export_morph": False,
    "export_cameras": False,
    "export_lights": False,
    "export_materials": "NONE",
    "export_def_bones": False,
    "export_leaf_bone": False,
    # The rest pose of the armature, not the pose of the current frame.
    "export_rest_position_armature": True,
    "export_current_frame": False,
    "export_animations": True,
    "export_animation_mode": "ACTIVE_ACTIONS",
    "export_nla_strips_merged_animation_name": "clip",
    # Constraints and drivers too, one key a frame.
    "export_force_sampling": True,
    "export_sampling_interpolation_fallback": "LINEAR",
    "export_frame_step": 1,
    "export_frame_range": False,
    "export_anim_slide_to_zero": True,
    "export_optimize_animation_size": False,
    "export_optimize_animation_keep_anim_armature": True,
    "export_reset_pose_bones": True,
}


def skeleton_choice(bone_map: str = "", pose: str = "auto") -> Optional[dict]:
    """The `skeleton` argument of the module, `None` for the usual one."""
    choice: dict[str, Any] = {}
    if bone_map.strip():
        choice["map"] = bone_map.strip()
    if pose != "auto":
        choice["pose"] = pose
    return choice or None


def rig_lines(summary: dict) -> list[str]:
    """What the import made of the skeleton of the file."""
    rig = summary.get("rig")
    if not rig:
        return []
    joints = rig["joints"]
    mapped = [j for j in joints if j.get("bone")]
    folded = [j for j in joints if not j.get("bone") and j["used"]]
    lines = [f"skeleton: {rig['name']}, {len(mapped)} bones found, {len(folded)} folded"]
    if rig["fitted"]:
        turned = f", {rig['turned']}" if rig.get("turned") else ""
        lines.append(f"moved to the pose of the game: scale {rig['scale']:.4f}{turned}")
    lines += [f"{j['joint']} folded into {' + '.join(j['folded'])}" for j in folded]
    return lines


# ------------------------------------------------------------------ banks


def find_banks(index, query: str, limit: int = 100) -> list[dict]:
    """Animation banks matching a search of the game index."""
    query = query.strip()
    if "type:" not in query:
        query = f"{query} type:bnk".strip()
    return [r for r in index.search(query, limit) if r["type"] == "bnk"]


def bank_data(dt, game_path: str, key: str, workspace_dir: str = "") -> bytes:
    """The bank as the workspace has it."""
    game = core.open_game(dt, game_path)
    data = game.workspace(workspace_dir or None).data(key)
    if data is None:  # not changed there
        data = game.read(key)
    return bytes(data)


def clips_of(dt, data: bytes) -> list[dict]:
    """Name, hash and frames of the clips of a bank."""
    return [
        {"name": c.get("name") or f"{c['hash']:08x}", "frames": c["frames"]}
        for c in dt.animation_bank(data)["clips"]
    ]


# ------------------------------------------------------------------ time
#
# Blender's glTF add-on multiplies by the base of the frame rate where it
# should divide, so at 29.97 (30 / 1.001) keys land beside the frames and the
# last one is cut. Both ways are set right here.


@contextlib.contextmanager
def whole_frame_rate(scene):
    """30 frames a second for the time of an import."""
    render = scene.render
    before = (render.fps, render.fps_base)
    render.fps, render.fps_base = 30, 1.0
    try:
        yield
    finally:
        render.fps, render.fps_base = before


def curves_of(action) -> list:
    """The curves of an action, layered (Blender 4.4+) or not."""
    if hasattr(action, "layers"):
        return [
            curve
            for layer in action.layers
            for strip in layer.strips
            for bag in strip.channelbags
            for curve in bag.fcurves
        ]
    return list(action.fcurves)


def to_frames(action) -> None:
    """Keys read at 30 frames a second, one to a frame of the clip."""
    k = FRAME_RATE / 30
    for curve in curves_of(action):
        for key in curve.keyframe_points:
            key.co.x = round(key.co.x * k, 2)
            key.handle_left.x *= k
            key.handle_right.x *= k
        curve.update()


def set_times(path: str, rate: float) -> None:
    """The key times of an exported GLB as the frames of the scene are."""
    with open(path, "rb") as f:
        data = bytearray(f.read())
    length = struct.unpack_from("<I", data, 12)[0]
    doc = json.loads(data[20 : 20 + length])
    start = 20 + length + 8
    places = []
    inputs = {s["input"] for a in doc.get("animations", []) for s in a["samplers"]}
    for index in inputs:
        accessor = doc["accessors"][index]
        view = doc["bufferViews"][accessor["bufferView"]]
        at = start + view.get("byteOffset", 0) + accessor.get("byteOffset", 0)
        places.append((accessor, at, struct.unpack_from(f"<{accessor['count']}f", data, at)))
    steps = [b - a for _, _, times in places for a, b in zip(times, times[1:]) if b > a]
    if not steps or abs(min(steps) * rate - 1) > 0.02:
        return
    step = min(steps)
    for accessor, at, times in places:
        times = [round(t / step) / rate for t in times]
        struct.pack_into(f"<{len(times)}f", data, at, *times)
        exact = struct.unpack_from(f"<{len(times)}f", data, at)
        accessor["min"], accessor["max"] = [min(exact)], [max(exact)]
    text = json.dumps(doc, separators=(",", ":")).encode()
    text += b" " * (-len(text) % 4)
    rest = bytes(data[20 + length :])
    with open(path, "wb") as f:
        f.write(struct.pack("<4sII", b"glTF", 2, 20 + len(text) + len(rest)))
        f.write(struct.pack("<I4s", len(text), b"JSON"))
        f.write(text)
        f.write(rest)


# ----------------------------------------------------------------- import


def set_frame_rate(scene) -> bool:
    """The game's frame rate: a frame of the clip is a frame of Blender."""
    render = scene.render
    if abs(render.fps / render.fps_base - FRAME_RATE) < 1e-3:
        return False
    render.fps = 30
    render.fps_base = 30 / FRAME_RATE
    return True


def import_clip(
    dt,
    game_path: str,
    key: str,
    clip: str,
    workspace_dir: str = "",
    armature=None,
) -> tuple[Any, list[str]]:
    """Clip `clip` of bank `key` as an action. With `armature` (a character
    imported from the game) it is put on it, else on a new armature. Returns
    the armature and notes for the user."""
    game = core.open_game(dt, game_path)
    data = bank_data(dt, game_path, key, workspace_dir)
    stream, _, rest = key.partition("#")
    if rest:
        number = int(rest)
    else:
        found = core.game_index(dt, game_path).search(key, 2)
        if len(found) != 1:
            raise RuntimeError(f"no animation bank {key}")
        stream, number = found[0]["stream"], found[0]["index"]
    glb = dt.animation_glb(game, stream, number, clips=[clip], data=data)
    notes = []
    scene = bpy.context.scene
    if set_frame_rate(scene):
        notes.append(f"the scene now has {FRAME_RATE} frames a second, as the clips of the game")
    folder = tempfile.mkdtemp(prefix="doctor-toolkit-blender-")
    path = os.path.join(folder, "clip.glb")
    try:
        with open(path, "wb") as f:
            f.write(glb)
        with whole_frame_rate(scene):
            objects = core.import_glb(path)
    finally:
        if os.path.exists(path):
            os.remove(path)
        os.rmdir(folder)
    own = next((o for o in objects if o.type == "ARMATURE"), None)
    if own is None or own.animation_data is None or own.animation_data.action is None:
        raise RuntimeError(f"clip {clip} came without an armature")
    action = own.animation_data.action
    action.name = clip
    to_frames(action)
    if armature is not None:
        missing = sorted({b.name for b in armature.data.bones} - {b.name for b in own.data.bones})
        if len(missing) == len(armature.data.bones):
            raise RuntimeError(f"{armature.name} has none of the bones of the clip")
        if missing:
            notes.append(f"{len(missing)} bones of {armature.name} are not in the clip")
        slot = getattr(own.animation_data, "action_slot", None)
        armature.animation_data_create()
        armature.animation_data.action = action
        if slot is not None:
            armature.animation_data.action_slot = slot
        for bone in armature.pose.bones:
            bone.rotation_mode = "QUATERNION"
        for obj in objects:
            bpy.data.objects.remove(obj, do_unlink=True)
        own = armature
    start, end = action.frame_range
    scene.frame_start, scene.frame_end = round(start), round(end)
    scene.frame_set(scene.frame_start)
    own[BANK] = key
    own[CLIP] = clip
    return own, notes


# ----------------------------------------------------------------- export


def armatures(objects: Iterable) -> list:
    """The selected armatures and those of the selected meshes."""
    found = []
    for obj in objects:
        if obj.type == "ARMATURE":
            arm = obj
        else:
            arm = next((m.object for m in getattr(obj, "modifiers", ()) if m.type == "ARMATURE"), None)
        if arm is not None and arm not in found:
            found.append(arm)
    return found


def armature_of(objects: Iterable):
    """The armature to export: the selected one, or that of a selected mesh."""
    found = armatures(objects)
    if len(found) != 1:
        raise RuntimeError(
            "select the armature with the animation" if not found else "select one armature"
        )
    return found[0]


def export_glb(armature, path: str) -> list[str]:
    """Writes the action of the armature as GLB; what the author should know."""
    data = armature.animation_data
    if data is None or data.action is None:
        raise RuntimeError(f"{armature.name} has no action")
    notes = []
    scene = bpy.context.scene
    rate = scene.render.fps / scene.render.fps_base
    if abs(rate - FRAME_RATE) > 0.05:
        notes.append(
            f"the scene has {rate:g} frames a second, the game {FRAME_RATE}: the clip lasts as "
            "long as here, with keys between the frames"
        )
    known = {p.identifier for p in bpy.ops.export_scene.gltf.get_rna_type().properties}
    options = {k: v for k, v in EXPORT_OPTIONS.items() if k in known}
    with core.only_selected([armature]):
        result = bpy.ops.export_scene.gltf(filepath=path, **options)
    if "FINISHED" not in result:
        raise RuntimeError("the glTF export failed")
    # `m_root.001` of a second copy of the skeleton.
    core.restore_names(path, set())
    set_times(path, rate)
    return notes


def export_clip(
    dt,
    game_path: str,
    key: str,
    clip: str,
    armature,
    add: bool = False,
    dry_run: bool = False,
    workspace_dir: str = "",
    skeleton: Optional[dict] = None,
    glb_path: str = "",
) -> tuple[dict, list[str]]:
    """Exports the action of `armature` over clip `clip` of bank `key`, or
    with `add` as a new clip of that name. Returns the summary of the import
    and notes. `glb_path` keeps the exported file."""
    if not clip.strip():
        raise RuntimeError("give the clip a name")
    ws = core.open_game(dt, game_path).workspace(workspace_dir or None)
    folder = tempfile.mkdtemp(prefix="doctor-toolkit-blender-")
    path = glb_path or os.path.join(folder, "clip.glb")
    try:
        notes = export_glb(armature, path)
        options = {"skeleton": skeleton} if skeleton else {}
        summary = ws.import_animation(
            key, path, clip.strip(), add=add, dry_run=dry_run, **options
        )
    finally:
        if not glb_path and os.path.exists(path):
            os.remove(path)
        os.rmdir(folder)
    return summary, notes


def summary_lines(summary: dict) -> list[str]:
    """The result of a clip import as lines for the panel."""
    lines = [
        f"{summary['mode']} clip {summary['clip']}: {summary['frames']} frames, "
        f"{len(summary['mapped'])} of {summary['bones']} bones from the armature"
    ]
    lines += rig_lines(summary)
    lines += [f"warning: {w}" for w in summary.get("warnings", [])]
    return lines
