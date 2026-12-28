//! The choices of a model import that the "Import model…" window and the
//! Replace wizard share: what each object of the file is for, axes, scale
//! and origin with the size of the new model drawn over the old one, the
//! collision, and materials made from scratch. The choices only fill
//! [`ImportOptions`]; what they do is in `doctor_toolkit::import`.

use std::collections::BTreeMap;

use doctor_toolkit::import::materials::{AUTO, MaterialChoice};
use doctor_toolkit::import::model::{ImportOptions, ImportPlan};
use doctor_toolkit::import::new_states::{self, NewStates};
use doctor_toolkit::import::objects::{self, FileObject, Slot};
use doctor_toolkit::import::placement::{Bounds, Pivot, Placement, Sizes, UpAxis, size_text};
use doctor_toolkit::resource::hkx::collision::CollisionKind;
use doctor_toolkit::resource::material_table::{self, KindValue, MapUse, Transparency};
use doctor_toolkit::resource::picture;
use doctor_toolkit::scene::Scene;
use doctor_toolkit::scene::rigmap::RigReport;
use doctor_toolkit::scene::simplify::MadeLevel;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::{Color32, RichText};

use super::rig_panel::RigPanel;

/// A material of the file made from scratch.
#[derive(Debug, Clone, Default, PartialEq)]
pub(crate) struct Made {
    pub shader: String,
    /// Empty: as the file says.
    pub transparency: String,
    /// Values the author changed, by parameter: numbers or `@picture`.
    pub params: BTreeMap<String, String>,
}

#[derive(Default, Clone)]
pub(crate) struct ModelOptions {
    /// New collision, a name of [`CollisionKind`]; empty for the old one.
    pub collision: String,
    /// What objects are for, where it is not what their names say.
    pub objects: BTreeMap<String, String>,
    pub placement: Placement,
    /// Add the states the file has objects for and the model lacks.
    pub new_states: bool,
    /// When they are shown, by what stands after the `@`; the usual
    /// conditions when empty.
    pub state_when: BTreeMap<String, String>,
    /// Make a far model with this percent of the triangles of the near one.
    pub far: Option<u32>,
    /// Materials made from scratch, by name in the file.
    pub materials: BTreeMap<String, Made>,
    /// The skeleton of the file.
    pub rig: RigPanel,
    /// The objects and materials of the file.
    file: Vec<FileObject>,
    names: Vec<String>,
    /// The places objects can be for in the model of the game.
    slots: Vec<Slot>,
}

/// Name of a collision kind in the choice.
pub(crate) fn collision_label(kind: Option<CollisionKind>) -> &'static str {
    match kind {
        None => tr("import.collision_none"),
        Some(CollisionKind::Mesh) => tr("import.collision_mesh"),
        Some(CollisionKind::Simple) => tr("import.collision_simple"),
        Some(CollisionKind::Parts) => tr("import.collision_parts"),
        Some(CollisionKind::Hull) => tr("import.collision_hull"),
        Some(CollisionKind::Box) => tr("import.collision_box"),
    }
}

/// The choice of the collision; `choice` is a name of [`CollisionKind`] or
/// empty. Returns whether it changed.
pub(crate) fn collision_combo(ui: &mut egui::Ui, id: &str, choice: &mut String) -> bool {
    let mut changed = false;
    egui::ComboBox::from_id_salt(id)
        .selected_text(collision_label(choice.parse().ok()))
        .show_ui(ui, |ui| {
            for kind in std::iter::once(None).chain(CollisionKind::ALL.map(Some)) {
                let name = kind.map_or("", CollisionKind::name).to_owned();
                changed |= ui
                    .selectable_value(choice, name, collision_label(kind))
                    .changed();
            }
        })
        .response
        .on_hover_text(tr("import.collision_hint"));
    changed
}

impl ModelOptions {
    /// Another file or another target: what is known of them.
    pub fn read(&mut self, scene: &Scene, slots: Vec<Slot>) {
        self.file = objects::of_scene(scene, &[]);
        // A choice without a name would be for every material.
        self.names = scene
            .materials
            .iter()
            .map(|m| m.name.clone())
            .filter(|n| !n.is_empty())
            .collect();
        self.slots = slots;
        let skinned = scene.is_skinned();
        let joints = scene.joints.iter().filter(|_| skinned);
        self.rig.read(joints.map(|j| j.name.clone()));
        let file = &self.file;
        self.objects
            .retain(|name, _| file.iter().any(|o| o.name == *name));
        let names = &self.names;
        self.materials.retain(|name, _| names.contains(name));
    }

    /// Every material of the file from scratch with `shader`.
    pub fn make_all(&mut self, shader: &str) {
        for name in &self.names {
            let made = Made {
                shader: shader.to_owned(),
                ..Default::default()
            };
            self.materials.insert(name.clone(), made);
        }
    }

    /// The choices for the import.
    pub fn fill(&self, options: &mut ImportOptions) -> Result<(), String> {
        options.collision = doctor_toolkit::zone_ops::parse_collision(Some(&self.collision))
            .map_err(|e| e.to_string())?;
        options.assign = self
            .objects
            .iter()
            .map(|(o, t)| (o.clone(), t.clone()))
            .collect();
        options.placement = self.placement;
        options.bones = self.rig.choice.clone();
        let missing = self.missing();
        let texts: Vec<String> = (self.state_when.iter())
            .filter(|(tag, when)| !when.trim().is_empty() && missing.contains(tag))
            .map(|(tag, when)| format!("{tag}: {when}"))
            .collect();
        options.new_states = NewStates::parse(
            self.new_states,
            if self.new_states { &texts } else { &[] },
            &[],
        )
        .map_err(|e| e.to_string())?;
        if let (Some(percent), Some(tag)) = (self.far, self.far_level()) {
            (options.new_states.made).push(MadeLevel {
                tag,
                share: f64::from(percent) / 100.0,
            });
        }
        options.materials = self
            .materials
            .iter()
            .map(|(material, made)| MaterialChoice {
                material: material.clone(),
                shader: made.shader.clone(),
                transparency: Some(made.transparency.clone()).filter(|t| !t.is_empty()),
                params: made
                    .params
                    .iter()
                    .filter(|(_, v)| !v.trim().is_empty())
                    .map(|(n, v)| format!("{n}={}", v.trim()))
                    .collect(),
            })
            .collect();
        Ok(())
    }

    /// The states objects of the file are for and the model does not have.
    fn missing(&self) -> Vec<String> {
        new_states::missing(
            (self.file.iter()).filter_map(|o| match self.objects.get(&o.name) {
                Some(tag) => Some(tag.as_str()),
                None => o.tag.as_deref(),
            }),
            &self.slots,
        )
    }

    /// The level a far model can be made for: the first one of the model of
    /// the game, or a new one, when the file has no object for it.
    fn far_level(&self) -> Option<String> {
        let level = new_states::far_level(&self.slots)?;
        let given = |o: &FileObject| match self.objects.get(&o.name) {
            Some(tag) => tag.eq_ignore_ascii_case(&level),
            None => (o.tag.as_deref()).is_some_and(|t| t.eq_ignore_ascii_case(&level)),
        };
        (!self.file.iter().any(given)).then_some(level)
    }

    fn far_ui(&mut self, ui: &mut egui::Ui, level: &str) -> bool {
        let mut changed = false;
        ui.horizontal(|ui| {
            let mut on = self.far.is_some();
            if (ui.checkbox(&mut on, trf("model_options.make_far", &[("level", &level)])))
                .on_hover_text(tr("model_options.make_far_hint"))
                .changed()
            {
                self.far = on.then_some(25);
                changed = true;
            }
            if let Some(percent) = &mut self.far {
                let r = ui.add(egui::DragValue::new(percent).range(1..=100).suffix(" %"));
                changed |= r.drag_stopped() || r.lost_focus();
            }
        });
        changed
    }

    fn new_states_ui(&mut self, ui: &mut egui::Ui, missing: &[String]) -> bool {
        let mut changed = ui
            .checkbox(
                &mut self.new_states,
                trf(
                    "model_options.new_states",
                    &[("states", &missing.join(", "))],
                ),
            )
            .on_hover_text(tr("model_options.new_states_hint"))
            .changed();
        if self.new_states {
            egui::Grid::new("model options new states")
                .num_columns(2)
                .show(ui, |ui| {
                    for tag in missing {
                        ui.label(trf("model_options.shown", &[("state", tag)]));
                        let usual = new_states::usual(tag)
                            .unwrap_or_else(|| tr("model_options.shown_needed").to_owned());
                        changed |= ui
                            .add(
                                doctor_toolkit_mods::theme::line_edit(
                                    self.state_when.entry(tag.clone()).or_default(),
                                )
                                .hint_text(usual)
                                .desired_width(260.0),
                            )
                            .on_hover_text(tr("model_options.shown_hint"))
                            .lost_focus();
                        ui.end_row();
                    }
                });
        }
        changed
    }

    /// The controls; returns whether the plan has to be made again. `sizes`
    /// and `rig` are those of the last plan.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        sizes: Option<&Sizes>,
        rig: Option<&RigReport>,
    ) -> bool {
        let mut changed = self.rig.ui(ui, rig, true);
        if self.file.len() > 1 || self.slots.len() > 1 {
            egui::CollapsingHeader::new(trf(
                "model_options.objects",
                &[("n", &self.file.len()), ("places", &self.slots.len())],
            ))
            .id_salt("model options objects")
            .default_open(true)
            .show(ui, |ui| changed |= self.objects_ui(ui));
        }
        if let Some(level) = self.far_level() {
            changed |= self.far_ui(ui, &level);
        }
        let missing = self.missing();
        if !missing.is_empty() {
            changed |= self.new_states_ui(ui, &missing);
        }
        egui::CollapsingHeader::new(tr("model_options.placement"))
            .id_salt("model options placement")
            .default_open(
                !self.placement.is_default() || sizes.is_some_and(|s| s.warning().is_some()),
            )
            .show(ui, |ui| changed |= self.placement_ui(ui, sizes));
        if !self.names.is_empty() {
            egui::CollapsingHeader::new(trn(
                "model_options.materials",
                self.names.len() as u64,
                &[],
            ))
            .id_salt("model options materials")
            .show(ui, |ui| changed |= self.materials_ui(ui));
        }
        changed
    }

    fn objects_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.label(
            RichText::new(tr("model_options.objects_hint"))
                .weak()
                .small(),
        );
        let slot_text = |tag: &str| -> String {
            match self.slots.iter().find(|s| s.tag == tag) {
                Some(s) => {
                    let words = [s.also.join(", "), s.conditions.clone()]
                        .into_iter()
                        .filter(|w| !w.is_empty())
                        .collect::<Vec<_>>()
                        .join("; ");
                    if words.is_empty() {
                        s.tag.clone()
                    } else {
                        format!("{} ({words})", s.tag)
                    }
                }
                None if tag.eq_ignore_ascii_case(objects::COLLISION) => {
                    tr("model_options.for_collision").to_owned()
                }
                None if tag.eq_ignore_ascii_case(objects::SKIP) => {
                    tr("model_options.for_nothing").to_owned()
                }
                None => trf("model_options.for_new", &[("state", &tag)]),
            }
        };
        egui::Grid::new("model options objects grid")
            .num_columns(3)
            .striped(true)
            .show(ui, |ui| {
                for (i, object) in self.file.iter().enumerate() {
                    ui.label(&object.name);
                    ui.label(trn("count.triangles", object.triangles as u64, &[]));
                    let by_name = match &object.tag {
                        Some(tag) => trf("model_options.by_name", &[("tag", tag)]),
                        None => tr("model_options.by_states").to_owned(),
                    };
                    let given = self.objects.get(&object.name).cloned();
                    egui::ComboBox::from_id_salt(("model options object", i))
                        .selected_text(given.as_deref().map_or(by_name.clone(), &slot_text))
                        .width(260.0)
                        .show_ui(ui, |ui| {
                            if ui.selectable_label(given.is_none(), by_name).clicked() {
                                self.objects.remove(&object.name);
                                changed = true;
                            }
                            let tags = self
                                .slots
                                .iter()
                                .map(|s| s.tag.clone())
                                .chain(new_states::offers(&self.slots))
                                .chain([objects::COLLISION, objects::SKIP].map(str::to_owned));
                            for tag in tags {
                                let on = given.as_deref() == Some(tag.as_str());
                                if ui.selectable_label(on, slot_text(&tag)).clicked() {
                                    self.objects.insert(object.name.clone(), tag);
                                    changed = true;
                                }
                            }
                        });
                    ui.end_row();
                }
            });
        changed
    }

    fn placement_ui(&mut self, ui: &mut egui::Ui, sizes: Option<&Sizes>) -> bool {
        placement_ui(ui, &mut self.placement, sizes)
    }

    fn materials_ui(&mut self, ui: &mut egui::Ui) -> bool {
        let mut changed = false;
        ui.label(
            RichText::new(tr("model_options.materials_hint"))
                .weak()
                .small(),
        );
        for (i, name) in self.names.iter().enumerate() {
            ui.push_id(("model options material", i), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.label(name);
                    let shader = self.materials.get(name).map(|m| m.shader.clone());
                    let text = |shader: Option<&str>| match shader {
                        None => tr("model_options.copy").to_owned(),
                        Some(AUTO) => tr("model_options.auto").to_owned(),
                        Some(s) => s.to_owned(),
                    };
                    egui::ComboBox::from_id_salt("shader")
                        .selected_text(text(shader.as_deref()))
                        .width(220.0)
                        .show_ui(ui, |ui| {
                            if ui
                                .selectable_label(shader.is_none(), text(None))
                                .on_hover_text(tr("model_options.copy_hint"))
                                .clicked()
                            {
                                self.materials.remove(name);
                                changed = true;
                            }
                            let mut listed: Vec<&str> = vec![AUTO];
                            for kind in material_table::kinds() {
                                if !listed.contains(&kind.shader.as_str()) {
                                    listed.push(&kind.shader);
                                }
                            }
                            for s in listed {
                                let on = shader.as_deref() == Some(s);
                                let row = ui.selectable_label(on, text(Some(s)));
                                let row = match material_table::find(s, None) {
                                    Ok(kind) => row.on_hover_text(shader_hint(kind)),
                                    Err(_) => row,
                                };
                                if row.clicked() {
                                    self.materials.insert(
                                        name.clone(),
                                        Made {
                                            shader: s.to_owned(),
                                            ..Default::default()
                                        },
                                    );
                                    changed = true;
                                }
                            }
                        });
                    if let Some(made) = self.materials.get_mut(name) {
                        changed |= transparency_combo(ui, made);
                    }
                });
                if let Some(made) = self.materials.get_mut(name)
                    && made.shader != AUTO
                {
                    egui::CollapsingHeader::new(tr("model_options.params"))
                        .id_salt("params")
                        .show(ui, |ui| changed |= params_ui(ui, made));
                }
            });
        }
        changed
    }
}

/// What a map is for, in words.
pub(crate) fn use_text(usage: MapUse) -> &'static str {
    match usage {
        MapUse::Base => tr("model_options.map_base"),
        MapUse::Normal => tr("model_options.map_normal"),
        MapUse::Gloss => tr("model_options.map_gloss"),
        MapUse::Detail => tr("model_options.map_detail"),
        MapUse::DetailNormal => tr("model_options.map_detail_normal"),
        MapUse::DetailGloss => tr("model_options.map_detail_gloss"),
        MapUse::Mask => tr("model_options.map_mask"),
        MapUse::Environment => tr("model_options.map_environment"),
        MapUse::Other => tr("model_options.map_other"),
    }
}

fn shader_hint(kind: &material_table::MaterialKind) -> String {
    let mut maps: Vec<&str> = Vec::new();
    for (_, usage, ..) in kind.maps() {
        if !maps.contains(&use_text(usage)) {
            maps.push(use_text(usage));
        }
    }
    trf(
        "model_options.shader_hint",
        &[
            ("n", &kind.count),
            ("maps", &maps.join(", ")),
            ("records", &kind.records.join(", ")),
        ],
    )
}

fn transparency_combo(ui: &mut egui::Ui, made: &mut Made) -> bool {
    let mut changed = false;
    let text = |t: &str| match t {
        "opaque" => tr("model_options.opaque"),
        "cutout" => tr("model_options.cutout"),
        "blend" => tr("model_options.blend"),
        _ => tr("model_options.as_file"),
    };
    let can: Vec<&str> = Transparency::ALL
        .into_iter()
        .filter(|&t| made.shader == AUTO || material_table::find(&made.shader, Some(t)).is_ok())
        .map(Transparency::name)
        .collect();
    egui::ComboBox::from_id_salt("transparency")
        .selected_text(text(&made.transparency))
        .show_ui(ui, |ui| {
            for t in std::iter::once("").chain(can) {
                changed |= ui
                    .selectable_value(&mut made.transparency, t.to_owned(), text(t))
                    .changed();
            }
        });
    changed
}

fn params_ui(ui: &mut egui::Ui, made: &mut Made) -> bool {
    let mut changed = false;
    let wanted = made.transparency.parse().ok();
    let Ok(kind) = material_table::find(&made.shader, wanted) else {
        return false;
    };
    let mut seen: Vec<&str> = Vec::new();
    egui::Grid::new("params grid")
        .num_columns(3)
        .striped(true)
        .show(ui, |ui| {
            for p in &kind.params {
                if seen.contains(&p.name.as_str()) {
                    continue;
                }
                seen.push(&p.name);
                ui.monospace(&p.name);
                match &p.value {
                    KindValue::Numbers(usual) => {
                        let usual = usual
                            .iter()
                            .map(f32::to_string)
                            .collect::<Vec<_>>()
                            .join(",");
                        let value = made.params.entry(p.name.clone()).or_default();
                        changed |= ui
                            .add(
                                doctor_toolkit_mods::theme::line_edit(value)
                                    .hint_text(usual)
                                    .desired_width(160.0),
                            )
                            .lost_focus();
                        ui.label("");
                    }
                    KindValue::Map { usage, .. } => {
                        let value = made.params.get(&p.name).cloned().unwrap_or_default();
                        ui.horizontal(|ui| {
                            ui.label(if value.is_empty() {
                                tr("model_options.map_of_file").to_owned()
                            } else {
                                value.trim_start_matches('@').to_owned()
                            });
                            // A cube map cannot be given as a picture.
                            if *usage != MapUse::Environment
                                && ui.button(tr("model_options.choose_picture")).clicked()
                                && let Some(path) = rfd::FileDialog::new()
                                    .add_filter(
                                        tr("wizard.retexture.images_filter"),
                                        &picture::EXTENSIONS,
                                    )
                                    .pick_file()
                            {
                                made.params
                                    .insert(p.name.clone(), format!("@{}", path.display()));
                                changed = true;
                            }
                            if !value.is_empty() && ui.button("×").clicked() {
                                made.params.remove(&p.name);
                                changed = true;
                            }
                        });
                        ui.label(RichText::new(use_text(*usage)).weak());
                    }
                }
                ui.end_row();
            }
        });
    changed
}

/// The sizes of the two models in words, and their boxes over each other
/// from the front and from the side.
pub(crate) fn sizes_ui(ui: &mut egui::Ui, sizes: &Sizes) {
    const NEW: Color32 = Color32::from_rgb(90, 170, 255);
    const HEIGHT: f32 = 110.0;
    let old_color = ui.visuals().weak_text_color();
    ui.horizontal_wrapped(|ui| {
        ui.colored_label(
            NEW,
            trf(
                "model_options.size_new",
                &[("size", &size_text(&sizes.new))],
            ),
        );
        ui.colored_label(
            old_color,
            trf(
                "model_options.size_old",
                &[("size", &size_text(&sizes.old))],
            ),
        );
    });
    ui.horizontal(|ui| {
        for (across, title) in [(0, "model_options.front"), (2, "model_options.side")] {
            ui.vertical(|ui| {
                let (rect, _) =
                    ui.allocate_exact_size(egui::vec2(HEIGHT * 1.4, HEIGHT), egui::Sense::hover());
                draw(ui, rect, sizes, across, NEW, old_color);
                ui.label(RichText::new(tr(title)).weak().small());
            });
        }
    });
}

fn draw(
    ui: &egui::Ui,
    rect: egui::Rect,
    sizes: &Sizes,
    across: usize,
    new_color: Color32,
    old_color: Color32,
) {
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, 2.0, ui.visuals().extreme_bg_color);
    // Both boxes and the origin.
    let side = |k: usize| {
        let low = sizes.new.0[k].min(sizes.old.0[k]).min(0.0);
        let high = sizes.new.1[k].max(sizes.old.1[k]).max(0.0);
        (low, high)
    };
    let ((x0, x1), (y0, y1)) = (side(across), side(1));
    let inner = rect.shrink(8.0);
    let scale = (inner.width() / (x1 - x0).max(1e-3)).min(inner.height() / (y1 - y0).max(1e-3));
    let at = |x: f32, y: f32| {
        egui::pos2(
            inner.center().x + (x - (x0 + x1) / 2.0) * scale,
            inner.center().y - (y - (y0 + y1) / 2.0) * scale,
        )
    };
    let of = |b: &Bounds| {
        egui::Rect::from_two_pos(at(b.0[across], b.0[1]), at(b.1[across], b.1[1]))
            // A flat model is still seen.
            .expand(0.5)
    };
    painter.rect_filled(of(&sizes.old), 0.0, old_color.gamma_multiply(0.35));
    painter.rect_stroke(
        of(&sizes.new),
        0.0,
        egui::Stroke::new(1.5, new_color),
        egui::StrokeKind::Middle,
    );
    let origin = at(0.0, 0.0);
    painter.hline(rect.x_range(), origin.y, egui::Stroke::new(0.5, old_color));
    painter.circle_filled(origin, 2.5, Color32::from_rgb(230, 160, 60));
}

/// Axes, scale, turn and origin of a model file; whether they changed.
pub(crate) fn placement_ui(ui: &mut egui::Ui, p: &mut Placement, sizes: Option<&Sizes>) -> bool {
    let mut changed = false;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("model_options.up"));
        for (axis, text) in [(UpAxis::Y, "Y"), (UpAxis::Z, "Z")] {
            changed |= ui.radio_value(&mut p.up, axis, text).changed();
        }
        ui.label(tr("model_options.scale"));
        // Planning is not free: when the number stands, not as it moves.
        let done = |r: egui::Response| r.drag_stopped() || r.lost_focus();
        changed |= done(
            ui.add(
                egui::DragValue::new(&mut p.scale)
                    .speed(0.01)
                    .range(0.0001..=10_000.0),
            ),
        );
        if let Some(scale) = sizes.and_then(|s| s.suggested_scale)
            && ui
                .button(trf("model_options.use_scale", &[("scale", &scale)]))
                .clicked()
        {
            p.scale *= scale;
            changed = true;
        }
        ui.label(tr("model_options.turn"));
        changed |= done(
            ui.add(
                egui::DragValue::new(&mut p.turn)
                    .suffix("°")
                    .range(-360.0..=360.0),
            ),
        );
        ui.label(tr("model_options.pivot"));
        let text = |pivot: Pivot| match pivot {
            Pivot::File => tr("model_options.pivot_file"),
            Pivot::Base => tr("model_options.pivot_base"),
            Pivot::Center => tr("model_options.pivot_center"),
            Pivot::Model => tr("model_options.pivot_model"),
        };
        egui::ComboBox::from_id_salt("model options pivot")
            .selected_text(text(p.pivot))
            .show_ui(ui, |ui| {
                for pivot in Pivot::ALL {
                    changed |= ui
                        .selectable_value(&mut p.pivot, pivot, text(pivot))
                        .changed();
                }
            });
    });
    if let Some(sizes) = sizes {
        sizes_ui(ui, sizes);
    }
    changed
}

/// What went where, for the lines of a plan.
pub(crate) fn object_lines(plan: &ImportPlan) -> Vec<String> {
    plan.summary
        .objects
        .iter()
        .map(|o| {
            let place = if o.collision {
                tr("model_options.for_collision").to_owned()
            } else if o.meshes.is_empty() {
                tr("model_options.for_nothing").to_owned()
            } else {
                o.meshes.join(", ")
            };
            format!("{} → {place}", o.object)
        })
        .collect()
}

/// The states the import adds and when the game shows them, for the lines of
/// a plan.
fn condition_text(w: &doctor_toolkit::resource::metamodel_states::When) -> String {
    use doctor_toolkit::resource::metamodel_states::{DISTANCE, FAR, HEALTH};
    let (key, max) = if w.variable.eq_ignore_ascii_case(DISTANCE) {
        ("ux.distance", FAR)
    } else if w.variable.eq_ignore_ascii_case(HEALTH) {
        ("ux.health", 100.0)
    } else {
        return w.to_string();
    };
    let end = if w.to.is_finite() { w.to } else { max };
    let range = if end == w.from {
        w.from.to_string()
    } else {
        format!("{}–{end}", w.from)
    };
    trf(key, &[("range", &range)])
}

pub(crate) fn state_lines(plan: &ImportPlan) -> Vec<String> {
    let mut out = plan.summary.made_levels.clone();
    for s in &plan.summary.new_states {
        let key = if s.updated {
            "model_options.state_updated"
        } else {
            "model_options.state_added"
        };
        let shown = if s.conditions.is_empty() {
            tr("ux.always").to_owned()
        } else {
            s.conditions
                .iter()
                .map(condition_text)
                .collect::<Vec<_>>()
                .join(", ")
        };
        out.push(trf(key, &[("state", &s.name), ("shown", &shown)]));
        out.extend(s.changed.iter().map(|c| format!("  {c}")));
    }
    out
}
