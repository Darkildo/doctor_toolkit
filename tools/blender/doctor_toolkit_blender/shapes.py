"""States, levels of detail and shape keys.

An object is for a state of the game's model by its name: `pump@destroyed`,
`pump@lod1`, `UCX_pump` (docs/model-import.md §1.1). The operators here write
these names, and the options let the import add states the model lacks. Shape
keys go both ways under the names of the game's morph targets (`fat`,
`eyesize`): the exporter writes them, the toolkit reads them.
"""

from __future__ import annotations

import re

import bpy
from bpy.props import BoolProperty, EnumProperty, IntProperty, StringProperty

MARK = "@"

TAGS = [
    ("intact", "Intact", "The object before any damage"),
    ("damaged", "Damaged", "After some hits: 1 to 50 % of health, destructible objects only"),
    ("destroyed", "Destroyed", "With no health left"),
    ("lod1", "Far (lod1)", "The first far model of the intact object"),
    ("lod2", "Farther (lod2)", "The next far model"),
    ("collision", "Collision", "Not drawn: what stops people and bullets"),
    ("skip", "Not exported", "A helper that stays in Blender"),
    ("none", "No mark", "Goes to the states chosen in the panel"),
    ("own", "Own name…", "A state by its name in the game's model"),
]


def tagged(name: str, tag: str) -> str:
    """`name` marked for `tag`, without its former mark and Blender's `.001`."""
    base = re.sub(r"\.\d{3}$", "", name.rsplit(MARK, 1)[0]) or "model"
    return f"{base}{MARK}{tag}" if tag else base


def tag_objects(objects, tag: str) -> list[str]:
    """Marks mesh objects; their new names. Blender numbers equal names, and
    the import does not look at the number."""
    names = []
    for obj in objects:
        if obj.type == "MESH":
            obj.name = tagged(obj.name, tag)
            names.append(obj.name)
    return names


def warnings_of(objects) -> list[str]:
    """What of the shape keys the export will not carry as it looks."""
    out = []
    for obj in objects:
        keys = obj.data.shape_keys if obj.type == "MESH" else None
        if not keys:
            continue
        if not keys.use_relative:
            out.append(f"{obj.name}: absolute shape keys are not exported; make them relative")
        used = [k.name for k in keys.key_blocks[1:] if abs(k.value) > 1e-4 and not k.mute]
        if used:
            out.append(
                f"{obj.name}: shape key(s) {', '.join(used)} are on in Blender: the basic shape "
                "is exported, the game sets the keys itself"
            )
    return out


def import_options(scene) -> dict:
    """The options of the panel for `Workspace.import_model`."""
    state = scene.doctor_toolkit_shapes
    options = {}
    if state.new_states:
        options["new_states"] = True
        when = [line.strip() for line in state.state_when.split(";") if line.strip()]
        if when:
            options["state_when"] = when
    if state.make_far:
        options["make_lods"] = [f"lod1={state.far_percent}"]
    return options


class DOCTORTK_Shapes(bpy.types.PropertyGroup):
    new_states: BoolProperty(
        name="Add states the model lacks",
        description="Objects named for a state or a level of detail the game's model does not "
        "have (pump@damaged, pump@lod2) add it; without this they are an error",
    )
    state_when: StringProperty(
        name="Shown when",
        description="When the new states are shown, separated by semicolons: "
        "'damaged: health=1-50; lod2: distance=80-'. Empty: the usual conditions",
    )
    make_far: BoolProperty(
        name="Make the far model",
        description="Make the far model (lod1) of the exported one with fewer triangles",
    )
    far_percent: IntProperty(
        name="Triangles",
        description="Triangles left in the far model",
        subtype="PERCENTAGE",
        default=25,
        min=1,
        max=100,
    )


class DOCTORTK_OT_tag(bpy.types.Operator):
    """Mark the selected objects: which state or level of detail of the game's model they are"""

    bl_idname = "doctor_toolkit.tag_objects"
    bl_label = "Mark objects"
    bl_options = {"REGISTER", "UNDO"}

    tag: EnumProperty(name="For", items=TAGS)
    state: StringProperty(name="State", description="State_open, S_Destroyed…")

    @classmethod
    def poll(cls, context):
        return any(o.type == "MESH" for o in context.selected_objects)

    def draw(self, context):
        self.layout.prop(self, "tag")
        if self.tag == "own":
            self.layout.prop(self, "state")

    def execute(self, context):
        tag = {"none": "", "own": self.state.strip()}.get(self.tag, self.tag)
        names = tag_objects(context.selected_objects, tag)
        self.report({"INFO"}, ", ".join(names))
        return {"FINISHED"}


def draw(layout, context) -> None:
    state = context.scene.doctor_toolkit_shapes
    layout.operator_menu_enum(DOCTORTK_OT_tag.bl_idname, "tag", icon="OUTLINER_OB_MESH")
    layout.prop(state, "new_states")
    if state.new_states:
        layout.prop(state, "state_when")
    row = layout.row(align=True)
    row.prop(state, "make_far")
    if state.make_far:
        row.prop(state, "far_percent")


CLASSES = (DOCTORTK_Shapes, DOCTORTK_OT_tag)


def register() -> None:
    for cls in CLASSES:
        bpy.utils.register_class(cls)
    bpy.types.Scene.doctor_toolkit_shapes = bpy.props.PointerProperty(type=DOCTORTK_Shapes)


def unregister() -> None:
    del bpy.types.Scene.doctor_toolkit_shapes
    for cls in reversed(CLASSES):
        bpy.utils.unregister_class(cls)
