//! Compare two seeds with the same site, rules and hand edits. Only the
//! active seed can be applied or exported, and switching never loses pins.
use std::collections::BTreeSet;

use super::*;

#[derive(Default)]
pub(super) struct Variants {
    reference: Option<u64>,
    pub group: BTreeSet<u32>,
}

fn delta(a: &BlockPlan, b: &BlockPlan) -> String {
    let (mut added, mut changed) = (0, 0);
    for lot in &b.lots {
        match a.lots.iter().find(|l| l.id == lot.id) {
            None => added += 1,
            Some(previous) if previous != lot => changed += 1,
            _ => {}
        }
    }
    let removed = a.lots.len() + added - b.lots.len();
    trf(
        "wizard.block.delta",
        &[
            ("added", &added),
            ("changed", &changed),
            ("removed", &removed),
        ],
    )
}

fn pin(plan: &BlockPlan, keep: impl Fn(&Lot) -> bool) -> Result<BlockSpec, String> {
    let mut next = plan.spec.clone();
    for lot in &plan.lots {
        if keep(lot) && !next.pins.iter().any(|p| p.id == lot.id) {
            next.pins.push(lot.clone());
        }
    }
    block::generate(&next).map_err(|e| e.to_string())?;
    Ok(next)
}

impl NewBlock {
    pub(super) fn variants_ui(&mut self, ui: &mut Ui, plan: &BlockPlan) {
        let picks = &mut self.variants.group;
        picks.retain(|id| plan.lots.iter().any(|l| l.id == *id));
        let selected = plan.lots.iter().find(|l| Some(l.id) == self.selected);
        let mut next = None;
        ui.horizontal_wrapped(|ui| {
            if self.variants.reference.is_none() {
                if ui.button(tr("wizard.block.compare")).clicked() {
                    self.variants.reference = Some(self.spec.seed);
                    self.set_seed(self.spec.seed.wrapping_add(1).to_string());
                    self.perspective = false;
                }
            } else {
                if ui.button(tr("wizard.block.swap")).clicked() {
                    let previous = self.variants.reference.replace(self.spec.seed).unwrap();
                    self.set_seed(previous.to_string());
                    self.perspective = false;
                }
                if ui.button(tr("wizard.block.stop_compare")).clicked() {
                    self.variants.reference = None;
                }
            }
            if let Some(selected) = selected
                && ui
                    .button(tr("wizard.block.pin_row"))
                    .on_hover_text(tr("wizard.block.pin_row_hint"))
                    .clicked()
            {
                next = Some(pin(plan, |lot| lot.facing == selected.facing));
            }
            let picks = &self.variants.group;
            if ui
                .add_enabled(
                    !picks.is_empty(),
                    egui::Button::new(format!(
                        "{} ({})",
                        tr("wizard.block.pin_group"),
                        picks.len()
                    )),
                )
                .clicked()
            {
                next = Some(pin(plan, |lot| picks.contains(&lot.id)));
            }
            if !picks.is_empty() && ui.button(tr("wizard.block.clear_group")).clicked() {
                self.variants.group.clear();
            }
            ui.small(tr("wizard.block.group_hint"));
        });
        ui.collapsing(tr("wizard.block.omitted"), |ui| {
            use block::Omission;
            let mut rows = Vec::new();
            if let Err(e) = block::generate_explained(&plan.spec, |id, why| rows.push((id, why))) {
                ui.label(e.to_string());
                return;
            }
            ui.small(tr("wizard.block.omitted_note"));
            rows.sort_by_key(|r| r.0);
            for (id, why) in rows {
                let reason = match why {
                    Omission::Pinned => tr("wizard.block.reason_pin").to_owned(),
                    Omission::Capacity => tr("wizard.block.reason_limit").to_owned(),
                    Omission::Density => tr("wizard.block.reason_density").to_owned(),
                    Omission::Approach(n) => trf("wizard.block.reason_entry", &[("n", &n)]),
                    Omission::Occupied(n) => trf("wizard.block.reason_space", &[("n", &n)]),
                };
                ui.label(format!("#{id} · {reason}"));
            }
        });
        if let Some(result) = next {
            match result {
                Ok(spec) => {
                    self.spec = spec;
                    self.error = None;
                    self.variants.group.clear();
                }
                Err(e) => self.error = Some(e),
            }
        }
    }

    pub(super) fn show_plans(&mut self, ui: &mut Ui, plan: &BlockPlan) {
        let mut current = |ui: &mut Ui| {
            view::top(
                ui,
                plan,
                self.new_land,
                &mut self.selected,
                self.hour,
                &mut self.variants.group,
            );
        };
        let Some(reference) = self.variants.reference else {
            return current(ui);
        };
        let alternate = block::generate(&BlockSpec {
            seed: reference,
            ..plan.spec.clone()
        });
        let alternate = match alternate {
            Ok(p) => p,
            Err(e) => {
                ui.colored_label(ui.visuals().warn_fg_color, e.to_string());
                return current(ui);
            }
        };
        ui.label(delta(&alternate, plan));
        let old = |ui: &mut Ui| {
            ui.strong(format!(
                "{} · {} · {}",
                tr("wizard.block.reference"),
                reference,
                counts(&alternate)
            ));
            view::top(
                ui,
                &alternate,
                self.new_land,
                &mut None,
                self.hour,
                &mut Default::default(),
            );
        };
        let mut new = |ui: &mut Ui| {
            ui.strong(format!(
                "{} · {} · {}",
                tr("wizard.block.active"),
                plan.spec.seed,
                counts(plan)
            ));
            current(ui);
        };
        if ui.available_width() >= 540. {
            ui.columns(2, |cols| {
                old(&mut cols[0]);
                new(&mut cols[1]);
            });
        } else {
            old(ui);
            new(ui);
        }
    }
}

#[test]
fn pinning_street_and_group_preserves_exact_edits_between_seeds() {
    let source = block::generate(&BlockSpec::default()).unwrap();
    let mut first = source.lots[0].clone();
    first.building.door = 1.7;
    let active = block::generate(&BlockSpec {
        pins: vec![first.clone()],
        ..source.spec
    })
    .unwrap();
    let street = pin(&active, |lot| lot.facing == first.facing).unwrap();
    let street = block::generate(&street).unwrap();
    let more: BTreeSet<_> = street.lots.iter().rev().take(3).map(|l| l.id).collect();
    let mut new = pin(&street, |lot| more.contains(&lot.id)).unwrap();
    new.seed += 1;
    let mut skipped = Vec::new();
    let rerolled = block::generate_explained(&new, |id, why| skipped.push((id, why))).unwrap();
    assert_eq!(rerolled, block::generate(&new).unwrap());
    assert!(skipped.contains(&(first.id, block::Omission::Pinned)));
    assert!(rerolled.lots.contains(&first));
    assert!(new.pins.iter().all(|l| rerolled.lots.contains(l)));
    assert!(
        street
            .lots
            .iter()
            .filter(|l| l.facing == first.facing || more.contains(&l.id))
            .all(|l| new.pins.contains(l))
    );
}

#[test]
fn hours_group_and_period_profiles_survive_repeated_rerolls_and_imports() {
    use block::{Purpose, Usage, population::PopulationProfile};
    let initial = block::generate(&BlockSpec::default()).unwrap();
    let mut spec = pin(&initial, |l| initial.lots[..3].contains(l)).unwrap();
    let hours = Usage {
        purpose: Purpose::Story,
        opens: 19,
        closes: 4,
    };
    spec.pins[0].usage = Some(hours);
    spec.pins[0].business = false;
    let mut profile = PopulationProfile::default();
    profile.night.cars = 11;
    profile.day.pedestrians = 22;
    profile.weather.cars = 1;
    spec.population = Some(profile);
    let pins = spec.pins.clone();
    let dir = tempfile::tempdir().unwrap();
    let file = dir.path().join("pins.json");
    for seed in [11, 98, 1] {
        spec.seed = seed;
        let rerolled = block::generate(&spec).unwrap();
        save(&spec, &file).unwrap();
        let imported = block::load(&file).unwrap();
        assert_eq!(imported, rerolled);
        assert!(pins.iter().all(|l| imported.lots.contains(l)));
        assert_eq!(imported.spec.pins, pins);
        assert_eq!(imported.spec.pins[0].usage, Some(hours));
        assert_eq!(imported.spec.population, Some(profile));
        std::fs::write(&file, serde_json::to_vec(&imported).unwrap()).unwrap();
        assert_eq!(block::load(&file).unwrap(), rerolled);
        spec = imported.spec;
    }
}
