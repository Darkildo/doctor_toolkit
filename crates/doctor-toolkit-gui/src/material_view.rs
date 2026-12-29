//! Editor of a material resource (stage 103): its shaders and every
//! parameter — numbers and colours in fields, textures by name hash. Apply
//! records the changed parameters as one operation
//! (`doctor_toolkit::resource::material::set_params`, the function behind
//! the `material` command of the command line), in every copy of the
//! material in the game unless "This stream only" is set: the game uses
//! the copy it loads first.
//!
//! The material panel of the model and character views leads here with
//! "Edit material…" ([`ask_edit`]).

use std::any::Any;

use doctor_toolkit::resource::material::{
    self, Material, ParamEdit, ParamEditValue, ParamValue, TYPE_MATERIAL,
};
use doctor_toolkit::resource::material_table;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use crate::app::model_options::use_text;
use crate::views::{
    Carried, RecoveryEdit, ResourceViewer, ViewAction, ViewContext, ViewEntry, ViewSource, merge,
};

/// A value as it is edited.
#[derive(Debug, Clone, PartialEq)]
enum Field {
    Floats(Vec<f32>),
    /// Name hash of a texture, as typed (hexadecimal).
    Texture(String),
    /// A type the toolkit does not read.
    Unknown(u16),
}

impl Field {
    fn of(value: &ParamValue) -> Self {
        match value {
            ParamValue::Floats(v) => Self::Floats(v.clone()),
            ParamValue::Texture(hash) => Self::Texture(format!("{hash:08x}")),
            ParamValue::Unknown(kind) => Self::Unknown(*kind),
        }
    }

    /// The edit that gives a parameter this value; `None` for a texture
    /// hash that does not read and for unknown types.
    fn edit(&self) -> Option<ParamEditValue> {
        match self {
            Self::Floats(v) => Some(ParamEditValue::Floats(v.clone())),
            Self::Texture(text) => u32::from_str_radix(text.trim().trim_start_matches("0x"), 16)
                .ok()
                .map(ParamEditValue::Texture),
            Self::Unknown(_) => None,
        }
    }

    /// Both give a parameter the same value (a hash can be typed in more
    /// than one way).
    fn same(&self, other: &Self) -> bool {
        self == other || self.edit().is_some_and(|e| Some(e) == other.edit())
    }

    /// As the user reads it.
    fn text(&self) -> String {
        match self {
            Self::Floats(v) => v.iter().map(f32::to_string).collect::<Vec<_>>().join(" "),
            Self::Texture(text) => text.clone(),
            Self::Unknown(kind) => format!("{kind}"),
        }
    }
}

/// A field that differs from the material: the parameter, its value when
/// the field was edited, and the field.
struct Edited {
    name: String,
    base: Field,
    mine: Field,
}

pub struct MaterialView {
    material: Result<Material, String>,
    /// The parameters shown, each name once (a material lists a parameter
    /// once per shader pass): index into the material's parameters, and
    /// the number of passes.
    shown: Vec<(usize, usize)>,
    /// The values in the fields, one per shown parameter.
    fields: Vec<Field>,
    /// Stream and resource of the material in the game.
    at: (usize, usize),
    /// Apply changes only this resource, not every copy of the material.
    this_stream_only: bool,
}

pub const VIEW: ViewEntry = ViewEntry {
    id: "material",
    load,
};

fn load(source: &mut ViewSource<'_>) -> Option<Box<dyn ResourceViewer>> {
    if source.type_id != TYPE_MATERIAL {
        return None;
    }
    let material = source
        .data(source.index)
        .and_then(|data| Material::parse(&data).map_err(|e| e.to_string()));
    Some(Box::new(MaterialView::new(
        material,
        (source.stream_index, source.index),
    )))
}

/// Whether a parameter of `count` numbers named `name` is a colour.
fn is_colour(name: &str, count: usize) -> bool {
    let lower = name.to_ascii_lowercase();
    (count == 3 || count == 4)
        && (lower.contains("color") || lower.contains("colour"))
        && !lower.contains("uv")
}

fn request_id() -> egui::Id {
    egui::Id::unique("material-edit-request")
}

/// Asks the app to open the material with name hash `hash` in its editor
/// (the app finds the resource; see `BrowserApp::poll_resource_requests`).
pub fn ask_edit(ctx: &egui::Context, hash: u32) {
    ctx.data_mut(|d| d.insert_temp(request_id(), hash));
}

/// The material asked for with [`ask_edit`], once.
pub fn take_request(ctx: &egui::Context) -> Option<u32> {
    ctx.data_mut(|d| d.remove_temp(request_id()))
}

impl MaterialView {
    pub fn new(material: Result<Material, String>, at: (usize, usize)) -> Self {
        let mut shown: Vec<(usize, usize)> = Vec::new();
        if let Ok(m) = &material {
            for (i, p) in m.params.iter().enumerate() {
                match shown
                    .iter_mut()
                    .find(|(first, _)| m.params[*first].name == p.name)
                {
                    Some((_, passes)) => *passes += 1,
                    None => shown.push((i, 1)),
                }
            }
        }
        let fields = material
            .as_ref()
            .map(|m| {
                shown
                    .iter()
                    .map(|&(i, _)| Field::of(&m.params[i].value))
                    .collect()
            })
            .unwrap_or_default();
        Self {
            material,
            shown,
            fields,
            at,
            this_stream_only: false,
        }
    }

    /// The parameters whose field differs from the material, as edits.
    pub fn edits(&self) -> Vec<ParamEdit> {
        let Ok(material) = &self.material else {
            return Vec::new();
        };
        self.shown
            .iter()
            .map(|&(i, _)| &material.params[i])
            .zip(&self.fields)
            .filter(|(p, f)| Field::of(&p.value) != **f)
            .filter_map(|(p, f)| {
                Some(ParamEdit {
                    name: p.name.clone(),
                    value: f.edit()?,
                })
            })
            .collect()
    }

    /// The fields that differ from the material, also a texture hash that does
    /// not read (yet).
    fn edited(&self) -> Vec<Edited> {
        let Ok(material) = &self.material else {
            return Vec::new();
        };
        self.shown
            .iter()
            .map(|&(i, _)| &material.params[i])
            .zip(&self.fields)
            .map(|(p, f)| Edited {
                name: p.name.clone(),
                base: Field::of(&p.value),
                mine: f.clone(),
            })
            .filter(|e| !e.base.same(&e.mine))
            .collect()
    }

    // Validate the entire set before changing even one field. An unfinished
    // texture hash stays editable and goes through the normal Apply checks.
    fn recovered_fields(&self, values: &[(String, String)]) -> Option<Vec<Field>> {
        let material = self.material.as_ref().ok()?;
        if values.is_empty() || values.len() > self.shown.len() {
            return None;
        }
        let indices: std::collections::HashMap<_, _> = self
            .shown
            .iter()
            .enumerate()
            .map(|(n, &(i, _))| (&material.params[i].name, n))
            .collect();
        let mut fields = self.fields.clone();
        let mut seen = std::collections::HashSet::new();
        for (name, value) in values {
            let at = *indices.get(name)?;
            if !seen.insert(at) {
                return None;
            }
            match &mut fields[at] {
                Field::Floats(numbers) => {
                    let mut parts = value.split_whitespace();
                    for n in numbers {
                        *n = parts.next()?.parse().ok()?;
                        if !n.is_finite() {
                            return None;
                        }
                    }
                    if parts.next().is_some() {
                        return None;
                    }
                }
                Field::Texture(hash) => hash.clone_from(value),
                Field::Unknown(_) => return None,
            }
        }
        Some(fields)
    }

    /// Puts `values` into the field of number parameter `name` (tests); false when there is no such parameter of that size.
    #[cfg(test)]
    pub fn set_floats(&mut self, name: &str, values: &[f32]) -> bool {
        let Ok(material) = &self.material else {
            return false;
        };
        let shown = self.shown.iter().map(|&(i, _)| &material.params[i]);
        for (p, f) in shown.zip(&mut self.fields) {
            if let (true, Field::Floats(v)) = (p.name == name, f)
                && v.len() == values.len()
            {
                v.copy_from_slice(values);
                return true;
            }
        }
        false
    }

    /// The action that records the edits of the fields.
    pub fn apply(&self) -> Option<ViewAction> {
        let edits = self.edits();
        let material = self.material.as_ref().ok()?;
        if edits.is_empty() {
            return None;
        }
        let (stream, resource) = self.at;
        let all_copies = !self.this_stream_only;
        Some(ViewAction::Apply {
            label: trf("material.edit_label", &[("name", &material.name)]),
            run: Box::new(move |game, ws| {
                material::set_params(game, ws, stream, resource, &edits, all_copies).map(|_| ())
            }),
        })
    }

    fn reset(&mut self) {
        if let Ok(m) = &self.material {
            self.fields = self
                .shown
                .iter()
                .map(|&(i, _)| Field::of(&m.params[i].value))
                .collect();
        }
    }
}

impl ResourceViewer for MaterialView {
    fn show(&mut self, ui: &mut egui::Ui, _cx: &mut ViewContext<'_>) -> Option<ViewAction> {
        let material = match &self.material {
            Ok(m) => m,
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, error);
                return None;
            }
        };
        ui.horizontal_wrapped(|ui| {
            ui.strong(trf("material.title", &[("name", &material.name)]));
            ui.label(
                RichText::new(trf(
                    "material.head",
                    &[
                        ("hash", &format!("{:08x}", material.name_hash)),
                        ("flags", &format!("{:#x}", material.flags)),
                        ("count", &material.params.len()),
                    ],
                ))
                .weak(),
            );
        });
        let kind = material_table::kind_of(material);
        if let Some(kind) = kind {
            ui.label(trf(
                "material.shader",
                &[
                    ("shader", &kind.shader),
                    ("transparency", &kind.transparency.name()),
                    ("n", &kind.count),
                ],
            ));
        }
        ui.label(RichText::new(tr("material.shared_hint")).weak().small());
        let changed = self.edits().len();
        let unsaved = self.has_unsaved_edits();
        let mut action = None;
        let mut reset = false;
        ui.horizontal(|ui| {
            let apply = egui::Button::new(trf("material.apply", &[("count", &changed)]));
            if ui
                .add_enabled(changed > 0, apply)
                .on_hover_text(tr("material.apply_hint"))
                .clicked()
            {
                action = self.apply();
            }
            if ui
                .add_enabled(unsaved, egui::Button::new(tr("text.discard")))
                .clicked()
            {
                reset = true;
            }
            ui.checkbox(&mut self.this_stream_only, tr("material.this_stream_only"))
                .on_hover_text(tr("material.this_stream_only_hint"));
        });
        let material = self.material.as_ref().ok()?;
        egui::Grid::new(("material editor", self.at))
            .num_columns(3)
            .striped(true)
            .show(ui, |ui| {
                for (i, (&(at, passes), field)) in
                    self.shown.iter().zip(&mut self.fields).enumerate()
                {
                    let p = &material.params[at];
                    let edited = Field::of(&p.value) != *field;
                    let name = RichText::new(&p.name).monospace();
                    ui.label(if edited {
                        name.color(crate::app::theme::edited(ui))
                    } else {
                        name
                    });
                    ui.horizontal(|ui| match field {
                        Field::Floats(values) => {
                            if is_colour(&p.name, values.len()) {
                                let mut rgb = [values[0], values[1], values[2]];
                                if ui.color_edit_button_rgb(&mut rgb).changed() {
                                    values[..3].copy_from_slice(&rgb);
                                }
                            }
                            for v in values.iter_mut() {
                                ui.add(egui::DragValue::new(v).speed(0.01).max_decimals(4));
                            }
                        }
                        Field::Texture(text) => {
                            ui.label(tr("material.texture"));
                            ui.add(
                                doctor_toolkit_mods::theme::line_edit(text)
                                    .id_salt(("material texture", i))
                                    .font(egui::TextStyle::Monospace)
                                    .desired_width(80.0),
                            )
                            .on_hover_text(tr("material.texture_hint"));
                            if field.edit().is_none() {
                                ui.colored_label(
                                    ui.visuals().warn_fg_color,
                                    tr("material.bad_hash"),
                                );
                            }
                        }
                        Field::Unknown(kind) => {
                            ui.label(
                                RichText::new(trf("material.unknown_type", &[("type", kind)]))
                                    .weak(),
                            );
                        }
                    });
                    let usage = kind.and_then(|k| k.maps().into_iter().find(|m| m.0 == p.name));
                    let mut note = if p.source == "(null)" {
                        String::new()
                    } else {
                        p.source.clone()
                    };
                    if let Some((_, usage, ..)) = usage {
                        note = format!("{} {note}", use_text(usage));
                    }
                    if passes > 1 {
                        note = format!("{} {note}", trf("material.passes", &[("count", &passes)]));
                    }
                    ui.label(RichText::new(note.trim_end()).weak().small());
                    ui.end_row();
                }
            });
        if reset {
            self.reset();
        }
        action
    }

    fn has_unsaved_edits(&self) -> bool {
        !self.edited().is_empty()
    }

    fn recovery_edit(&self) -> Option<RecoveryEdit> {
        let edits = self.edited();
        (!edits.is_empty()).then(|| RecoveryEdit::Material {
            values: edits.into_iter().map(|e| (e.name, e.mine.text())).collect(),
            this_stream_only: self.this_stream_only,
        })
    }

    fn recovery_compare(&self, edit: &RecoveryEdit) -> Option<(String, bool)> {
        let RecoveryEdit::Material { values, .. } = edit else {
            return None;
        };
        let m = self.material.as_ref().ok()?;
        let current = self
            .shown
            .iter()
            .zip(&self.fields)
            .map(|(&(i, _), f)| format!("{} = {}", m.params[i].name, f.text()))
            .collect::<Vec<_>>()
            .join("\n");
        Some((current, self.recovered_fields(values).is_some()))
    }

    fn recover(&mut self, edit: &RecoveryEdit) -> bool {
        let RecoveryEdit::Material {
            values,
            this_stream_only,
        } = edit
        else {
            return false;
        };
        let Some(fields) = self.recovered_fields(values) else {
            return false;
        };
        self.fields = fields;
        self.this_stream_only = *this_stream_only;
        true
    }

    fn draft(&self) -> Option<Box<dyn Any>> {
        let edited = self.edited();
        (!edited.is_empty()).then(|| Box::new(edited) as Box<dyn Any>)
    }

    fn restore_draft(&mut self, draft: Box<dyn Any>) -> Carried {
        let mut carried = Carried::default();
        let Ok(edited) = draft.downcast::<Vec<Edited>>() else {
            return carried;
        };
        for Edited { name, base, mine } in *edited {
            let at = self.material.as_ref().ok().and_then(|m| {
                self.shown
                    .iter()
                    .position(|&(i, _)| m.params[i].name == name)
            });
            let field = at.and_then(|i| self.fields.get_mut(i));
            // The parameter takes the same kind of value still.
            let fits = |now: &Field| match (now, &mine) {
                (Field::Floats(now), Field::Floats(new)) => now.len() == new.len(),
                (now, new) => std::mem::discriminant(now) == std::mem::discriminant(new),
            };
            match field {
                Some(field) if fits(field) => {
                    let (value, conflict) = merge(&base, &mine, field);
                    if conflict && !mine.same(field) {
                        carried.conflicts.push(format!("{name}: {}", field.text()));
                    }
                    *field = value;
                }
                _ => (carried.lost).push(format!("{name}: {}", mine.text())),
            }
        }
        carried
    }

    fn save_draft(&mut self) -> Result<Vec<ViewAction>, String> {
        if let Some(e) = self.edited().iter().find(|e| e.mine.edit().is_none()) {
            return Err(trf(
                "material.bad_hash_of",
                &[("name", &e.name), ("text", &e.mine.text())],
            ));
        }
        Ok(self.apply().into_iter().collect())
    }

    fn depends_on_others(&self) -> bool {
        false
    }

    fn state(&self) -> Option<Box<dyn Any>> {
        Some(Box::new(self.this_stream_only))
    }

    fn restore(&mut self, state: Box<dyn Any>) {
        if let Ok(only) = state.downcast::<bool>() {
            self.this_stream_only = *only;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::testing as mini;

    #[test]
    fn material_journal_preserves_unfinished_hash_and_rejects_partial_or_nonfinite_values() {
        let data = mini::material(mini::MATERIAL_NAME, mini::TEXTURE_HASH);
        let fresh = || {
            MaterialView::new(
                Material::parse(&data).map_err(|e| e.to_string()),
                (0, mini::MATERIAL),
            )
        };
        let mut v = fresh();
        v.fields[0] = Field::Texture("0x".into());
        v.this_stream_only = true;
        let size = v
            .material
            .as_ref()
            .unwrap()
            .floats("g_Color")
            .unwrap()
            .len();
        assert!(v.set_floats("g_Color", &vec![0.375; size]));
        let edit = v.recovery_edit().unwrap();
        let mut other = fresh();
        assert!(other.recovery_compare(&edit).unwrap().1);
        assert!(other.recover(&edit));
        assert_eq!(other.recovery_edit(), Some(edit));
        for value in ["NaN ".repeat(size), "1 ".repeat(size + 1), String::new()] {
            let mut other = fresh();
            assert!(!other.recover(&RecoveryEdit::Material {
                values: vec![
                    ("g_BaseSampler".into(), "ab".into()),
                    ("g_Color".into(), value)
                ],
                this_stream_only: true
            }));
            assert!(!other.has_unsaved_edits());
        }
    }

    #[test]
    fn fields_become_edits_of_the_changed_parameters() {
        let data = mini::material(mini::MATERIAL_NAME, mini::TEXTURE_HASH);
        let material = Material::parse(&data).unwrap();
        let count = material.floats("g_Color").unwrap().len();
        let mut view = MaterialView::new(Ok(material), (0, mini::MATERIAL));
        assert!(view.edits().is_empty() && view.apply().is_none());
        let new: Vec<f32> = (0..count).map(|i| 0.25 * (i as f32 + 1.0)).collect();
        assert!(view.set_floats("g_Color", &new));
        assert!(!view.set_floats("g_Color", &[1.0; 9]), "the size is kept");
        assert!(!view.set_floats("g_Nothing", &new));
        view.fields[0] = Field::Texture("000000aa".into());
        assert_eq!(
            view.edits(),
            [
                ParamEdit {
                    name: "g_BaseSampler".into(),
                    value: ParamEditValue::Texture(0xaa),
                },
                ParamEdit {
                    name: "g_Color".into(),
                    value: ParamEditValue::Floats(new.clone()),
                },
            ]
        );
        // The edits give the material the fields show.
        let edited = Material::edit(&data, &view.edits()).unwrap();
        let after = Material::parse(&edited).unwrap();
        assert_eq!(after.floats("g_Color").unwrap(), new);
        assert_eq!(after.params[0].value, ParamValue::Texture(0xaa));
        // A hash that does not read is not an edit.
        view.fields[0] = Field::Texture("wall".into());
        assert_eq!(view.edits().len(), 1);
        // ... but it is unsaved, and cannot be saved as it is.
        assert!(view.has_unsaved_edits());
        assert!(view.save_draft().is_err_and(|e| e.contains("wall")));
        view.reset();
        assert!(view.edits().is_empty());
        assert!(is_colour("g_TintColor0", 4) && !is_colour("g_TintColor0", 2));
        assert!(!is_colour("g_SpecularPower", 3));
        assert!(!is_colour("g_ColorSpecUVScaleOffset", 4));
    }

    #[test]
    fn a_draft_moves_to_the_new_version_by_parameter() {
        let data = mini::material(mini::MATERIAL_NAME, mini::TEXTURE_HASH);
        let view_of = |data: &[u8]| {
            MaterialView::new(Material::parse(data).map_err(|e| e.to_string()), (0, 0))
        };
        let mut view = view_of(&data);
        let old = Material::parse(&data)
            .unwrap()
            .floats("g_Color")
            .unwrap()
            .to_vec();
        let new: Vec<f32> = old.iter().map(|v| v + 0.25).collect();
        assert!(view.draft().is_none());
        assert!(view.set_floats("g_Color", &new));
        // The texture changed elsewhere: the colour stays typed.
        let texture = ParamEdit {
            name: "g_BaseSampler".into(),
            value: ParamEditValue::Texture(0xaa),
        };
        let mut other = view_of(&Material::edit(&data, &[texture]).unwrap());
        assert!(other.restore_draft(view.draft().unwrap()).is_whole());
        assert_eq!(other.fields[0], Field::Texture("000000aa".into()));
        assert_eq!(other.edits().len(), 1);
        // The colour itself was just recorded, then changed elsewhere.
        let mut saved = view_of(&Material::edit(&data, &view.edits()).unwrap());
        assert!(saved.restore_draft(view.draft().unwrap()).is_whole());
        assert!(!saved.has_unsaved_edits());
        let colour = ParamEdit {
            name: "g_Color".into(),
            value: ParamEditValue::Floats(vec![0.125; old.len()]),
        };
        let mut both = view_of(&Material::edit(&data, &[colour]).unwrap());
        let carried = both.restore_draft(view.draft().unwrap());
        assert_eq!(carried.conflicts.len(), 1);
        assert_eq!(both.edits(), view.edits(), "the typed value stays");
    }
}
