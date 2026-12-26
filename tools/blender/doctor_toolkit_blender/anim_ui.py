"""Panels and operators for clips and for skeletons of other programs. The
work is done in `animation`."""

from __future__ import annotations

import bpy
from bpy.props import (
    BoolProperty,
    CollectionProperty,
    EnumProperty,
    IntProperty,
    PointerProperty,
    StringProperty,
)

from . import animation, core
from .ui import _Toolkit, game_dir, set_plan, toolkit, workspace_dir


class DOCTORTK_Clip(bpy.types.PropertyGroup):
    clip: StringProperty()
    frames: IntProperty()


class DOCTORTK_Rig(bpy.types.PropertyGroup):
    """Of the scene: the skeleton choice and the animation panel."""

    bone_map: StringProperty(
        name="Bone map",
        description="Empty: Mixamo and Unreal Engine skeletons are recognised by their bone "
        "names; 'mixamo', 'ue4', 'ue5', 'none' or a bone map file for others",
        subtype="FILE_PATH",
    )
    pose: EnumProperty(
        name="Pose",
        items=[
            ("auto", "By the skeleton", "Models on other skeletons are moved into the game's pose"),
            ("fit", "Always move", "Models on the game's bones too, made in another pose"),
            ("keep", "As here", "The vertices stay where they are"),
        ],
    )
    bank: StringProperty(
        name="Bank",
        description="Animation bank: a key such as gf2/globals_global:bnk:c0e2841d",
    )
    query: StringProperty(name="Search", description="Name or stream of an animation bank")
    clips: CollectionProperty(type=DOCTORTK_Clip)
    clip_index: IntProperty()
    add: BoolProperty(
        name="New clip", description="Add a clip of this name instead of replacing the chosen one"
    )
    new_clip: StringProperty(name="Name", description="Name of the new clip")


def choice(context):
    """The skeleton choice of the scene for the module."""
    rig = context.scene.doctor_toolkit_rig
    path = rig.bone_map
    if path.startswith("//"):
        path = bpy.path.abspath(path)
    return animation.skeleton_choice(path, rig.pose)


class DOCTORTK_OT_find_bank(_Toolkit, bpy.types.Operator):
    """Find an animation bank; the panel then lists its clips"""

    bl_idname = "doctor_toolkit.find_bank"
    bl_label = "Find bank"

    def run(self, context):
        dt = toolkit(context)
        rig = context.scene.doctor_toolkit_rig
        query = rig.query.strip()
        if query or not rig.bank:
            found = animation.find_banks(core.game_index(dt, game_dir(context)), query)
            if not found:
                raise RuntimeError("no animation bank found")
            rig.bank = found[0]["key"]
            others = f"; {len(found) - 1} more match" if len(found) > 1 else ""
        else:
            others = ""
        data = animation.bank_data(dt, game_dir(context), rig.bank, workspace_dir(context))
        rig.clips.clear()
        for clip in animation.clips_of(dt, data):
            item = rig.clips.add()
            item.name = item.clip = clip["name"]
            item.frames = clip["frames"]
        rig.clip_index = 0
        self.report({"INFO"}, f"{rig.bank}: {len(rig.clips)} clip(s){others}")
        return {"FINISHED"}


def chosen_clip(rig) -> str:
    if not 0 <= rig.clip_index < len(rig.clips):
        raise RuntimeError("choose a clip: Find bank lists them")
    return rig.clips[rig.clip_index].clip


class DOCTORTK_OT_import_clip(_Toolkit, bpy.types.Operator):
    """The chosen clip as an action, on the selected armature of the game or on a new one"""

    bl_idname = "doctor_toolkit.import_clip"
    bl_label = "Import clip"
    bl_options = {"REGISTER", "UNDO"}

    def run(self, context):
        dt = toolkit(context)
        rig = context.scene.doctor_toolkit_rig
        clip = chosen_clip(rig)
        selected = context.selected_objects
        armature = animation.armature_of(selected) if animation.armatures(selected) else None
        armature, notes = animation.import_clip(
            dt, game_dir(context), rig.bank, clip, workspace_dir(context), armature
        )
        set_plan(context.scene.doctor_toolkit, [f"clip {clip} on {armature.name}"], notes)
        self.report({"INFO"}, f"clip {clip} on {armature.name}")
        return {"FINISHED"}


class _ExportClip(_Toolkit):
    dry_run = True

    def run(self, context):
        dt = toolkit(context)
        rig = context.scene.doctor_toolkit_rig
        state = context.scene.doctor_toolkit
        armature = animation.armature_of(context.selected_objects)
        clip = rig.new_clip if rig.add else chosen_clip(rig)
        summary, notes = animation.export_clip(
            dt,
            game_dir(context),
            rig.bank,
            clip,
            armature,
            rig.add,
            self.dry_run,
            workspace_dir(context),
            choice(context),
        )
        set_plan(state, animation.summary_lines(summary), notes)
        done = "nothing recorded yet" if self.dry_run else "recorded in the workspace"
        state.message = f"clip {clip} of {rig.bank}: {done}"
        self.report({"INFO"}, state.message)
        return {"FINISHED"}


class DOCTORTK_OT_check_clip(_ExportClip, bpy.types.Operator):
    """What the export of the armature's action would do, without recording it"""

    bl_idname = "doctor_toolkit.check_clip"
    bl_label = "Check"
    dry_run = True


class DOCTORTK_OT_export_clip(_ExportClip, bpy.types.Operator):
    """The action of the selected armature into the bank (one undoable operation there)"""

    bl_idname = "doctor_toolkit.export_clip"
    bl_label = "Export clip to workspace"
    dry_run = False


class DOCTORTK_UL_clips(bpy.types.UIList):
    def draw_item(self, _context, layout, _data, item, _icon, _active, _prop, _index=0, _flag=0):
        row = layout.row()
        row.label(text=item.clip, icon="ACTION")
        row.label(text=f"{item.frames} fr.")


class _Panel:
    bl_space_type = "VIEW_3D"
    bl_region_type = "UI"
    bl_category = "Doctor Toolkit"
    bl_options = {"DEFAULT_CLOSED"}


class DOCTORTK_PT_rig(_Panel, bpy.types.Panel):
    bl_label = "Skeleton of another program"

    def draw(self, context):
        rig = context.scene.doctor_toolkit_rig
        self.layout.prop(rig, "bone_map")
        self.layout.prop(rig, "pose")


class DOCTORTK_PT_clips(_Panel, bpy.types.Panel):
    bl_label = "Animations"

    def draw(self, context):
        rig = context.scene.doctor_toolkit_rig
        col = self.layout.column(align=True)
        row = col.row(align=True)
        row.prop(rig, "query", text="")
        row.operator(DOCTORTK_OT_find_bank.bl_idname, text="", icon="VIEWZOOM")
        col.prop(rig, "bank")
        self.layout.template_list(
            "DOCTORTK_UL_clips", "", rig, "clips", rig, "clip_index", rows=6
        )
        self.layout.operator(DOCTORTK_OT_import_clip.bl_idname, icon="IMPORT")
        self.layout.prop(rig, "add")
        if rig.add:
            self.layout.prop(rig, "new_clip")
        row = self.layout.row(align=True)
        row.operator(DOCTORTK_OT_check_clip.bl_idname, icon="VIEWZOOM")
        row.operator(DOCTORTK_OT_export_clip.bl_idname, icon="EXPORT")


CLASSES = (
    DOCTORTK_Clip,
    DOCTORTK_Rig,
    DOCTORTK_OT_find_bank,
    DOCTORTK_OT_import_clip,
    DOCTORTK_OT_check_clip,
    DOCTORTK_OT_export_clip,
    DOCTORTK_UL_clips,
    DOCTORTK_PT_rig,
    DOCTORTK_PT_clips,
)


def register():
    for cls in CLASSES:
        bpy.utils.register_class(cls)
    bpy.types.Scene.doctor_toolkit_rig = PointerProperty(type=DOCTORTK_Rig)


def unregister():
    del bpy.types.Scene.doctor_toolkit_rig
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
