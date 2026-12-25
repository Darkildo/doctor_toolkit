//! Cover points (`covernodetable`) in the level view: shown with the way
//! they shoot, picked, moved with the gizmo, turned, added, copied and
//! removed. Every edit is one [`LevelAction::Cover`]
//! (`doctor_toolkit::resource::doc::cover`).

use doctor_toolkit::resource::doc::cover::{self, CoverEdit, CoverKind};
use doctor_toolkit::resource::points::Point;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::RichText;

use super::{LevelAction, LevelView, math};
use crate::render::LineVertex;

/// A point: its table in the level and its number there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub struct PointRef {
    pub table: usize,
    pub point: usize,
}

/// A click selects a point this close on the screen (points).
const PICK_RADIUS: f32 = 10.0;
/// Where the arrow of a point is, and how long it is.
const HEIGHT: f32 = 1.0;
const ARROW: f32 = 1.2;
const COLOR: [u8; 4] = [80, 215, 240, 255];
const SELECTED: [u8; 4] = [255, 230, 40, 255];

pub struct CoverLayer {
    /// Clicks pick points before objects.
    pub edit: bool,
    pub selected: Option<PointRef>,
    /// Where a point is being dragged.
    pub preview: Option<(PointRef, [f32; 3])>,
    /// Changes when the drawn lines change.
    pub generation: u64,
    kind: CoverKind,
    /// The table new points go into.
    table: usize,
    /// Fields of the selected point while they are edited.
    fields: Option<(PointRef, [f32; 3], f32)>,
}

impl Default for CoverLayer {
    fn default() -> Self {
        Self {
            edit: true,
            selected: None,
            preview: None,
            generation: 0,
            kind: CoverKind::Over,
            table: 0,
            fields: None,
        }
    }
}

fn kind_name(kind: CoverKind) -> &'static str {
    tr(match kind {
        CoverKind::Over => "cover.over",
        CoverKind::Right => "cover.right",
        CoverKind::Left => "cover.left",
        CoverKind::StepOut => "cover.step_out",
    })
}

fn kind_box(ui: &mut egui::Ui, id: &str, kind: &mut CoverKind) {
    egui::ComboBox::from_id_salt(id)
        .selected_text(kind_name(*kind))
        .show_ui(ui, |ui| {
            for k in CoverKind::ALL {
                ui.selectable_value(kind, k, kind_name(k));
            }
        });
}

impl LevelView {
    fn cover_point(&self, r: PointRef) -> Option<&Point> {
        self.level
            .as_ref()?
            .points
            .get(r.table)?
            .points
            .get(r.point)
    }

    /// Where a point is, also while it is dragged.
    pub(super) fn cover_position(&self, r: PointRef) -> Option<[f32; 3]> {
        match self.cover.preview {
            Some((p, at)) if p == r => Some(at),
            _ => Some(self.cover_point(r)?.position),
        }
    }

    pub(super) fn cover_select(&mut self, r: Option<PointRef>) {
        if self.cover.selected != r {
            self.cover.selected = r;
            self.cover.generation += 1;
        }
    }

    fn cover_points(&self) -> impl Iterator<Item = (PointRef, &Point)> {
        self.level
            .iter()
            .flat_map(|l| l.points.iter().enumerate())
            .flat_map(|(table, t)| {
                t.points
                    .iter()
                    .enumerate()
                    .map(move |(point, p)| (PointRef { table, point }, p))
            })
    }

    pub(super) fn cover_lines(&self) -> Vec<LineVertex> {
        let mut out = Vec::new();
        if !self.filter.points {
            return out;
        }
        for (r, p) in self.cover_points() {
            let Some(at) = self.cover_position(r) else {
                continue;
            };
            let color = if self.cover.selected == Some(r) {
                SELECTED
            } else {
                COLOR
            };
            let mut line = |a, b| out.extend([a, b].map(|p| LineVertex::new(p, color)));
            let from = [at[0], at[1] + HEIGHT, at[2]];
            let [right, _, ahead] = p.rotation;
            let to = math::add(from, math::scale(ahead, ARROW));
            line(from, to);
            for side in [-0.25, 0.25] {
                let back = math::add(math::scale(ahead, -0.3), math::scale(right, side));
                line(to, math::add(to, back));
            }
            // The side it leans to.
            let side = match CoverKind::of(p.kind) {
                Some(CoverKind::Right) => 0.7,
                Some(CoverKind::Left) => -0.7,
                Some(CoverKind::StepOut) => 2.25,
                _ => 0.0,
            };
            if side != 0.0 {
                line(from, math::add(from, math::scale(right, side)));
            }
        }
        out
    }

    /// The shown point nearest to `pos` on the screen.
    pub(super) fn cover_pick(
        &self,
        to_screen: &dyn Fn([f32; 3]) -> Option<[f32; 2]>,
        pos: [f32; 2],
    ) -> Option<PointRef> {
        if !self.filter.points || !self.cover.edit {
            return None;
        }
        self.cover_points()
            .filter_map(|(r, p)| {
                let s = to_screen([p.position[0], p.position[1] + HEIGHT, p.position[2]])?;
                let d = (s[0] - pos[0]).hypot(s[1] - pos[1]);
                (d <= PICK_RADIUS).then_some((d, r))
            })
            .min_by(|a, b| a.0.total_cmp(&b.0))
            .map(|(_, r)| r)
    }

    fn cover_action(&self, table: usize, edit: CoverEdit, label: String) -> Option<LevelAction> {
        Some(LevelAction::Cover {
            table: self.level.as_ref()?.points.get(table)?.location,
            edits: vec![edit],
            label,
        })
    }

    /// The edit of a point dragged to `to`.
    pub(super) fn cover_moved(&self, r: PointRef, to: [f32; 3]) -> Option<LevelAction> {
        let edit = CoverEdit::Set {
            point: r.point,
            position: Some(to),
            heading: None,
            kind: None,
        };
        self.cover_action(r.table, edit, trf("cover.moved", &[("point", &r.point)]))
    }

    pub(super) fn cover_remove(&mut self) -> Option<LevelAction> {
        let r = self.cover.selected?;
        self.cover_select(None);
        let label = trf("cover.removed", &[("point", &r.point)]);
        self.cover_action(r.table, CoverEdit::Remove { point: r.point }, label)
    }

    /// The panel among the tools of the level: what is shown, a new point,
    /// the selected one.
    pub(super) fn cover_panel(&mut self, ui: &mut egui::Ui) -> Option<LevelAction> {
        if ui
            .checkbox(&mut self.filter.points, tr("level.ai_points"))
            .on_hover_text(tr("level.ai_points_hint"))
            .changed()
        {
            self.cover.generation += 1;
            self.refill = true;
        }
        if !self.filter.points {
            return None;
        }
        ui.checkbox(&mut self.cover.edit, tr("cover.pick"))
            .on_hover_text(tr("cover.pick_hint"));
        let level = self.level.as_ref()?;
        let game = self.input.as_ref()?.game.clone();
        let names: Vec<String> = level
            .points
            .iter()
            .map(|t| match game.streams().get(t.location.stream) {
                Some(s) => format!("{} ({})", s.stream_name(), t.points.len()),
                None => String::new(),
            })
            .collect();
        if names.is_empty() {
            ui.label(RichText::new(tr("cover.none")).weak());
            return None;
        }
        let mut action = None;
        self.cover.table = self.cover.table.min(names.len() - 1);
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("cover-table")
                .selected_text(&names[self.cover.table])
                .show_ui(ui, |ui| {
                    for (i, name) in names.iter().enumerate() {
                        ui.selectable_value(&mut self.cover.table, i, name);
                    }
                });
            kind_box(ui, "cover-new-kind", &mut self.cover.kind);
            if ui
                .button(tr("cover.add"))
                .on_hover_text(tr("cover.add_hint"))
                .clicked()
            {
                let ahead = self.camera.forward();
                let edit = CoverEdit::Add {
                    kind: self.cover.kind,
                    position: math::add(self.camera.eye, math::scale(ahead, 5.0)),
                    heading: ahead[0].atan2(ahead[2]).to_degrees(),
                };
                action = self.cover_action(self.cover.table, edit, tr("cover.added").to_owned());
            }
        });
        let selected = self.cover.selected;
        let Some((r, point)) = selected.and_then(|r| Some((r, self.cover_point(r)?.clone())))
        else {
            ui.label(RichText::new(tr("cover.select_hint")).weak());
            return action;
        };
        ui.separator();
        ui.label(trf(
            "cover.point",
            &[("point", &r.point), ("table", &names[r.table])],
        ));
        let now = (point.position, cover::heading(&point));
        let mut fields = match self.cover.fields {
            Some((of, position, heading)) if of == r => (position, heading),
            _ => now,
        };
        let mut editing = false;
        let mut done = false;
        ui.horizontal(|ui| {
            ui.label(tr("cover.position"));
            for v in &mut fields.0 {
                let field = ui.add(egui::DragValue::new(v).speed(0.05).max_decimals(3));
                editing |= field.has_focus() || field.dragged();
                done |= field.drag_stopped() || field.lost_focus();
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("cover.heading"));
            let field = ui.add(egui::DragValue::new(&mut fields.1).speed(1.0).suffix("°"));
            editing |= field.has_focus() || field.dragged();
            done |= field.drag_stopped() || field.lost_focus();
        });
        self.cover.fields = (editing && !done).then_some((r, fields.0, fields.1));
        let mut kind = CoverKind::of(point.kind).unwrap_or(CoverKind::Over);
        let before = kind;
        ui.horizontal(|ui| {
            ui.label(tr("cover.kind"));
            kind_box(ui, "cover-kind", &mut kind);
        });
        if (done && fields != now) || kind != before {
            let edit = CoverEdit::Set {
                point: r.point,
                position: (fields.0 != now.0).then_some(fields.0),
                heading: (fields.1 != now.1).then_some(fields.1),
                kind: (kind != before).then_some(kind),
            };
            let label = trf("cover.changed", &[("point", &r.point)]);
            action = self.cover_action(r.table, edit, label);
        }
        ui.horizontal(|ui| {
            if ui
                .button(tr("cover.copy"))
                .on_hover_text(tr("cover.copy_hint"))
                .clicked()
            {
                let beside = math::add(point.position, math::scale(point.rotation[0], 1.0));
                let edit = CoverEdit::Copy {
                    point: r.point,
                    position: beside,
                };
                let label = trf("cover.copied", &[("point", &r.point)]);
                action = self.cover_action(r.table, edit, label);
            }
            if ui.button(tr("cover.remove")).clicked() {
                action = self.cover_remove();
            }
        });
        ui.label(RichText::new(tr("cover.more_hint")).weak().small());
        action
    }
}
