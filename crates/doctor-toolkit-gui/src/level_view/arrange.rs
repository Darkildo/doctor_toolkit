//! A non-writing selection review. Preview instances never replace the
//! originals, change picking or enter the editor's undo stack.
use super::{LevelAction, LevelView, ObjRef, Side, math, scene};
use crate::render::Instance;
use doctor_toolkit::level::{
    arrange::{self, Axis, Item, Plan, Rule, Skip},
    compose,
};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use std::collections::HashSet;

pub(super) struct Review {
    revision: u64,
    selection: u64,
    refs: Vec<ObjRef>,
    items: Vec<Item>,
    rule: Rule,
    plan: Option<Plan>,
}

impl Review {
    fn valid(&self, level: &LevelView) -> bool {
        level.side == Side::Edited
            && self.revision == level.revision()
            && self.selection == level.selection_serial()
            && level.drag.is_none()
            && level.preview.is_empty()
            && self.refs.iter().zip(&self.items).all(|(&r, item)| {
                level.is_object_hidden(r) == item.hidden
                    && level.is_object_locked(r) == item.locked
                    && level.object(r).is_some_and(|o| o.transform == item.matrix)
            })
    }

    fn compute(&self, level: &mut LevelView) -> Option<Plan> {
        if self.rule != Rule::Ground {
            return Some(arrange::plan(&self.items, self.rule, |_, _| None));
        }
        let mut bounds = math::Aabb::EMPTY;
        let mut skip = HashSet::new();
        for (r, item) in self.refs.iter().zip(&self.items) {
            if let Ok(m) = item.movable() {
                bounds.add_point([m[3][0], m[3][1], m[3][2]]);
                skip.insert((r.group, r.object));
            }
        }
        if !bounds.is_empty() && !level.walk.is_ready() {
            if let (Some(loaded), Some(input)) = (&level.level, &level.input) {
                level
                    .walk
                    .prepare(loaded, &level.catalog, &input.parents, bounds.center());
                level.walk.poll_build();
            }
            if level.walk.building() {
                return None;
            }
        }
        let renderer = level.gpu.as_ref().map(|g| g.lock());
        Some(arrange::plan(&self.items, self.rule, |index, m| {
            if !level.walk.is_ready() {
                return None;
            }
            let mut bounds = math::Aabb::EMPTY;
            if let (Some(indices), Some(renderer)) =
                (level.by_object.get(&self.refs[index]), &renderer)
            {
                for &i in indices {
                    let item = &level.items[i];
                    if let Some(mesh) = renderer.mesh_data(item.mesh) {
                        bounds.union(&mesh.bounds().transformed(&item.world));
                    }
                }
            }
            let (x, bottom, z) = if bounds.is_empty() {
                (m[3][0], m[3][1], m[3][2])
            } else {
                let [x, _, z] = bounds.center();
                (x, bounds.min[1], z)
            };
            let hit = level
                .walk
                .ground_below([x, bottom + 0.05, z], &|o| skip.contains(&o))?;
            Some(m[3][1] + (hit - bottom))
        }))
    }

    fn action(&self, level: &LevelView) -> Option<LevelAction> {
        if !self.valid(level) {
            return None;
        }
        let mut actions = vec![];
        for &(i, matrix) in &self.plan.as_ref()?.moved {
            let r = self.refs[i];
            if !level.can_edit_object(r) {
                return None;
            }
            let (group, object) = level.location_of(r)?;
            actions.push(LevelAction::SetTransform {
                group,
                object,
                matrix,
            });
        }
        (!actions.is_empty()).then(|| LevelAction::Many {
            label: trn("view.transformed_label", actions.len() as u64, &[]),
            actions,
        })
    }

    fn rows(&self, level: &LevelView, ui: &mut egui::Ui, plan: &Plan) {
        let axis = self.rule.component();
        let name = |i: usize| {
            let r = self.refs[i];
            let label = level.object(r).map(|o| o.name.as_str()).unwrap_or_default();
            format!("{} · #{} / {}", label, r.group, r.object)
        };
        ui.label(trf(
            "arrange.count",
            &[
                ("moved", &plan.moved.len()),
                ("skipped", &plan.skipped.len()),
            ],
        ));
        egui::ScrollArea::vertical().max_height(240.).show_rows(
            ui,
            20.,
            plan.moved.len() + plan.skipped.len(),
            |ui, range| {
                for row in range {
                    let text = if let Some((i, m)) = plan.moved.get(row) {
                        let before = self.items[*i].matrix.expect("placed")[3][axis];
                        let after = m[3][axis];
                        format!(
                            "{} · {} {before:.3} → {after:.3}",
                            name(*i),
                            ["X", "Y", "Z"][axis]
                        )
                    } else {
                        let (i, why) = plan.skipped[row - plan.moved.len()];
                        let reason = tr(match why {
                            Skip::Hidden => "details.hidden",
                            Skip::Locked => "details.locked",
                            Skip::NoPlacement => "arrange.unplaced",
                            Skip::NoGround => "arrange.no_ground",
                            Skip::Unchanged => "arrange.unchanged",
                        });
                        format!("{} · {reason}", name(i))
                    };
                    ui.add(egui::Label::new(&text).truncate())
                        .on_hover_text(&text);
                }
            },
        );
    }
}

impl LevelView {
    pub(crate) fn arrange_button(&mut self, ui: &mut egui::Ui) {
        if self.filter.selection.len() > 1
            && self.side == Side::Edited
            && ui
                .add_enabled(
                    !self.busy()
                        && self.preview.is_empty()
                        && self.drag.is_none()
                        && !self.walk.active,
                    egui::Button::new(tr("arrange.title")),
                )
                .clicked()
        {
            self.start_arrangement(Rule::Center(Axis::X));
        }
    }

    fn start_arrangement(&mut self, rule: Rule) {
        let refs: Vec<_> = self.selection().into_iter().collect();
        let items = refs
            .iter()
            .map(|&r| Item {
                matrix: self.object(r).and_then(|o| o.transform),
                hidden: self.is_object_hidden(r),
                locked: self.is_object_locked(r),
            })
            .collect();
        self.arrangement = Some(Review {
            revision: self.revision(),
            selection: self.selection_serial(),
            refs,
            items,
            rule,
            plan: None,
        });
        self.refill = true;
        self.ctx.request_repaint();
    }

    pub(super) fn arrangement_ui(&mut self, ui: &mut egui::Ui) -> Option<LevelAction> {
        let mut review = self.arrangement.take()?;
        if !review.valid(self) {
            self.show_note(tr("arrange.changed").into());
            self.refill = true;
            return None;
        }
        let mut open = true;
        let mut apply = false;
        let mut cancel = false;
        crate::app::theme::window(ui.ctx(), tr("arrange.title"))
            .id(ui.scope_id().with("arrange"))
            .default_width(430.)
            .open(&mut open)
            .show(ui.ctx(), |ui| {
                ui.weak(tr("arrange.hint"));
                let old = review.rule;
                egui::Grid::new("place axes").show(ui, |ui| {
                    for (text, rule) in [
                        ("arrange.min", Rule::Min as fn(Axis) -> Rule),
                        ("arrange.center", Rule::Center),
                        ("arrange.max", Rule::Max),
                        ("arrange.distribute", Rule::Distribute),
                    ] {
                        ui.label(tr(text));
                        for (axis, name) in [(Axis::X, "X"), (Axis::Y, "Y"), (Axis::Z, "Z")] {
                            ui.selectable_value(&mut review.rule, rule(axis), name);
                        }
                        ui.end_row();
                    }
                });
                ui.selectable_value(&mut review.rule, Rule::Ground, tr("arrange.ground"))
                    .on_hover_text(tr("arrange.ground_hint"));
                if old != review.rule || review.plan.is_none() {
                    review.plan = review.compute(self);
                    self.refill = true;
                    ui.ctx()
                        .request_repaint_after(std::time::Duration::from_millis(100));
                }
                if let Some(plan) = &review.plan {
                    if review.rule == Rule::Ground
                        && let Some(error) = self.walk.build_error()
                    {
                        ui.colored_label(ui.visuals().warn_fg_color, error);
                    }
                    review.rows(self, ui, plan);
                } else {
                    ui.spinner();
                    ui.label(tr("view.ground_building"));
                }
                ui.horizontal(|ui| {
                    apply = ui
                        .add_enabled(
                            review.plan.as_ref().is_some_and(|p| !p.moved.is_empty()),
                            egui::Button::new(tr("arrange.apply")),
                        )
                        .clicked();
                    cancel = ui.button(tr("dialog.cancel")).clicked();
                });
            });
        if apply || cancel || !open {
            self.refill = true;
            self.ctx.request_repaint();
            if apply {
                return review.action(self);
            }
        } else {
            self.arrangement = Some(review);
        }
        None
    }

    pub(super) fn add_arranged(&mut self) {
        let Some(review) = &self.arrangement else {
            return;
        };
        let Some(plan) = &review.plan else { return };
        for &(i, matrix) in &plan.moved {
            if let Some(indices) = self.by_object.get(&review.refs[i]) {
                for &index in indices {
                    let item = &self.items[index];
                    if item.lod.is_some_and(|lod| lod[0] > 0.) {
                        continue;
                    }
                    self.scene.instances.push(Instance {
                        mesh: item.mesh,
                        transform: scene::flatten(&compose(&item.local, &matrix)),
                        tint: [0.3, 1.3, 1.5, 1.0],
                    });
                }
            }
        }
    }
}

#[cfg(test)]
impl LevelView {
    pub(crate) fn review_placement_for_test(&mut self, rule: Rule) {
        self.start_arrangement(rule);
        let mut review = self.arrangement.take().unwrap();
        review.plan = review.compute(self);
        self.arrangement = Some(review);
    }

    pub(crate) fn confirm_placement_for_test(&mut self) -> Option<LevelAction> {
        self.arrangement.take()?.action(self)
    }
}
