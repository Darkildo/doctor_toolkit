use doctor_toolkit::car::density::{CAR_CAP, PEDESTRIAN_CAP};
use doctor_toolkit::level::quality::{CITIES, LODS, Preset, REQUEST, Settings};
use doctor_toolkit::mods::InstalledMod;
use doctor_toolkit::world_settings::{self, Report, Request};
use egui::{Context, DragValue, Grid, ScrollArea, Slider, Ui};

use super::{Action, Draft, Window};
use crate::i18n::{tr, trf};
use crate::widgets::{Prominence, action_button, modal};
use crate::{BAD, WARN};

fn cities() -> [&'static str; 3] {
    [tr("quality.ny"), tr("quality.miami"), tr("quality.cuba")]
}

/// A city mod stores its recipe in the description. Show players the
/// validated settings in their language while keeping exports unchanged.
pub(crate) fn profile_details(m: &InstalledMod) -> Option<String> {
    let request = super::recipe(m)?;
    let city = CITIES.iter().position(|&city| city == request.city)?;
    let mut lines = vec![cities()[city].to_owned()];
    if let Some(q) = request.quality {
        let [high, medium, low] = q.mb;
        lines.push(format!(
            "{} · {high} / {medium} / {low}",
            tr("player_world.memory")
        ));
        let limits = q.cap.map(|n| match n {
            None => tr("player_world.keep").to_owned(),
            _ => cap_text(n),
        });
        lines.push(format!(
            "{} · {}",
            tr("quality.distance"),
            limits.join(" / ")
        ));
    }
    if let Some(cars) = request.cars {
        lines.push(format!("{} · {cars}", tr("player_world.cars")));
    }
    if let Some(people) = request.pedestrians {
        lines.push(format!("{} · {people}", tr("player_world.pedestrians")));
    }
    if let Some(range) = request.range_percent {
        lines.push(format!("{} · {range} %", tr("player_world.range")));
    }
    Some(lines.join("\n"))
}

impl Window {
    pub(super) fn show(
        &mut self,
        ctx: &Context,
        restore: bool,
        lock: Option<&str>,
    ) -> Option<Action> {
        let mut action = None;
        let size = ctx.content_rect().size();
        let response = modal(ctx, "player-world").show(ctx, |ui| {
            ui.set_width((size.x - 64.).clamp(240., 580.));
            ui.heading(tr("player_world.title"));
            let cities = cities();
            let reviewing = self.report.is_some();
            if reviewing {
                ui.strong(trf("player_world.summary", &[("city", &cities[self.city])]));
            } else {
                ui.horizontal_wrapped(|ui| {
                    for (i, city) in cities.iter().enumerate() {
                        if ui.selectable_value(&mut self.city, i, *city).changed() {
                            self.error = None;
                        }
                    }
                });
            }
            ui.separator();
            let draft = &mut self.drafts[self.city];
            let version = draft.version();
            let available = !restore && lock.is_none() && version.is_ok();
            ScrollArea::vertical()
                .auto_shrink([false, true])
                .id_salt(("world-body", self.city, reviewing))
                .max_height((size.y - 210.).clamp(92., 640.))
                .show(ui, |ui| {
                    if let Some(error) = &self.error {
                        ui.colored_label(crate::theme::status(ui, BAD), error);
                    }
                    if let Some(reason) = lock {
                        ui.colored_label(crate::theme::status(ui, WARN), reason);
                    }
                    if restore {
                        ui.colored_label(
                            crate::theme::status(ui, WARN),
                            tr("player_world.restore"),
                        );
                        if ui
                            .add_enabled(lock.is_none(), egui::Button::new(tr("mods.unapply")))
                            .on_hover_text(tr("mods.unapply_hint"))
                            .clicked()
                        {
                            action = Some(Action::Restore);
                        }
                    }
                    if let Err(error) = &version {
                        ui.colored_label(crate::theme::status(ui, BAD), error);
                    }
                    if let Some(report) = &self.report {
                        review(ui, report, draft, version.as_deref().ok());
                    } else {
                        if let Some(toggle) = profile(ui, draft) {
                            action = Some(toggle);
                        }
                        let request = &mut draft.request;
                        let before = request.clone();
                        ui.push_id(self.city, |ui| edit(ui, request));
                        if before != *request {
                            self.error = None;
                        }
                    }
                });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if let Some(report) = &self.report {
                    if report.resources > 0 {
                        let label = if matches!(draft.existing, Ok(Some(_))) {
                            tr("player_world.update")
                        } else {
                            tr("player_world.install")
                        };
                        if action_button(ui, available, label, Prominence::Main).clicked() {
                            action = Some(Action::Install);
                        }
                    }
                    if ui.button(tr("player_world.edit")).clicked() {
                        self.report = None;
                    }
                } else if action_button(ui, available, tr("player_world.preview"), Prominence::Main)
                    .clicked()
                {
                    action = Some(Action::Preview);
                }
                if ui.button(tr("tab.close")).clicked() {
                    action = Some(Action::Close);
                }
            });
        });
        if response.should_close() {
            Some(Action::Close)
        } else {
            action
        }
    }
}

fn profile(ui: &mut Ui, draft: &Draft) -> Option<Action> {
    let mut action = None;
    if let Ok(Some(existing)) = &draft.existing {
        ui.horizontal_wrapped(|ui| {
            let state = tr(if existing.enabled {
                "player_world.on"
            } else {
                "player_world.off"
            });
            ui.strong(trf(
                "player_world.profile",
                &[("version", &existing.version), ("state", &state)],
            ));
            let toggle = tr(if existing.enabled {
                "player_world.disable"
            } else {
                "player_world.enable"
            });
            if ui
                .button(toggle)
                .on_hover_text(tr("player_world.toggle_hint"))
                .clicked()
                && let Ok(id) = world_settings::mod_id(&draft.request.city)
            {
                action = Some(Action::Toggle(id, !existing.enabled));
            }
        });
    }
    ui.label(tr("player_world.intro"));
    action
}

fn edit(ui: &mut Ui, request: &mut Request) {
    ui.add_space(6.);
    let mut graphics = request.quality.is_some();
    if ui
        .checkbox(&mut graphics, tr("player_world.graphics"))
        .changed()
    {
        request.quality = graphics.then(|| Settings {
            cap: [None; 3],
            ..Preset::Stock.settings(&request.city)
        });
    }
    if let Some(next) = &mut request.quality {
        quality(ui, &request.city, next);
    }
    ui.weak(tr("player_world.distance"));
    ui.separator();
    ui.strong(tr("player_world.traffic"));
    ui.label(tr("player_world.periods"));
    ui.spacing_mut().slider_width = (ui.available_width() - 230.).clamp(84., 230.);
    ui.horizontal_wrapped(|ui| {
        if let Some(n) = option(ui, &mut request.cars, 6, tr("player_world.cars")) {
            ui.add(Slider::new(n, 1..=CAR_CAP));
        }
    });
    ui.horizontal_wrapped(|ui| {
        if let Some(n) = option(
            ui,
            &mut request.pedestrians,
            15,
            tr("player_world.pedestrians"),
        ) {
            ui.add(Slider::new(n, 1..=PEDESTRIAN_CAP));
        }
    });
    ui.horizontal_wrapped(|ui| {
        if let Some(n) = option(
            ui,
            &mut request.range_percent,
            100,
            tr("player_world.range"),
        ) {
            ui.add(Slider::new(n, 75..=125).suffix(" %"));
        }
    });
    ui.weak(tr("player_world.range_hint"));
    warnings(ui, request);
}

fn option<'a, T>(
    ui: &mut Ui,
    value: &'a mut Option<T>,
    initial: T,
    label: &str,
) -> Option<&'a mut T> {
    let mut on = value.is_some();
    if ui.checkbox(&mut on, label).changed() {
        *value = on.then_some(initial);
    }
    value.as_mut()
}

fn quality(ui: &mut Ui, city: &str, next: &mut Settings) {
    ui.horizontal_wrapped(|ui| {
        for (label, preset) in [
            (tr("quality.stock"), Preset::Stock),
            (tr("quality.low_memory"), Preset::LowMemory),
            (tr("quality.economy"), Preset::Economy),
            (tr("quality.balanced_laa"), Preset::BalancedLaa),
            (tr("quality.detail"), Preset::Detail),
        ] {
            ui.selectable_value(next, preset.settings(city), label);
        }
    });
    ui.label(tr("player_world.graphics_hint"));
    let stock = Preset::Stock.settings(city);
    ScrollArea::horizontal().id_salt("lod-edit").show(ui, |ui| {
        Grid::new("world-lod").striped(true).show(ui, |ui| {
            for label in ["LOD", tr("player_world.memory"), tr("quality.distance")] {
                ui.strong(label);
            }
            ui.end_row();
            for (i, lod) in LODS.iter().enumerate() {
                ui.label(lod.to_uppercase());
                let mb = stock.mb[i];
                ui.add(DragValue::new(&mut next.mb[i]).range(mb * 3 / 4..=mb * 3 / 2));
                ui.horizontal(|ui| {
                    let cap = &mut next.cap[i];
                    let label = match *cap {
                        None => tr("player_world.keep"),
                        Some(0) => tr("player_world.uncapped"),
                        Some(_) => tr("player_world.limit"),
                    };
                    egui::ComboBox::from_id_salt(("cap", i))
                        .selected_text(label)
                        .show_ui(ui, |ui| {
                            ui.selectable_value(cap, None, tr("player_world.keep"));
                            ui.selectable_value(cap, Some(0), tr("player_world.uncapped"));
                            let limit = cap.filter(|&c| c > 0).unwrap_or(REQUEST[i]);
                            ui.selectable_value(cap, Some(limit), tr("player_world.limit"));
                        });
                    if let Some(m) = cap
                        && *m != 0
                    {
                        ui.add(DragValue::new(m).range(REQUEST[i] / 2..=REQUEST[i]));
                    }
                });
                ui.end_row();
            }
        });
    });
}

fn warnings(ui: &mut Ui, request: &Request) {
    if let Some(next) = request.quality {
        let stock = Preset::Stock.settings(&request.city);
        if next.mb.iter().zip(stock.mb).any(|(&n, m)| n > m) {
            ui.colored_label(crate::theme::status(ui, WARN), tr("player_world.above"));
        }
        if next.mb.iter().zip(stock.mb).any(|(&n, m)| n < m) {
            ui.colored_label(crate::theme::status(ui, WARN), tr("player_world.below"));
        }
        if next.cap.iter().any(|cap| cap.is_some_and(|n| n != 0)) {
            ui.colored_label(crate::theme::status(ui, WARN), tr("player_world.grid"));
        }
    }
    if request.cars.is_some() || request.pedestrians.is_some() || request.range_percent.is_some() {
        ui.colored_label(crate::theme::status(ui, WARN), tr("player_world.load"));
    }
}

fn cap_text(value: Option<u32>) -> String {
    match value {
        Some(0) => tr("player_world.uncapped").to_owned(),
        Some(n) => n.to_string(),
        None => tr("player_world.mixed").to_owned(),
    }
}

fn range_text(limits: Option<[i32; 2]>) -> String {
    match limits {
        Some([min, max]) if min != max => format!("{min}–{max}"),
        Some([n, _]) => n.to_string(),
        None => tr("player_world.inactive").to_owned(),
    }
}

fn review(ui: &mut Ui, report: &Report, draft: &Draft, version: Option<&str>) {
    let request = &report.request;
    let next = request.quality.unwrap_or(report.current);
    if report.resources > 0
        && let Some(version) = version
    {
        if let Ok(Some(existing)) = &draft.existing {
            ui.colored_label(
                crate::theme::status(ui, WARN),
                trf(
                    "player_world.replace",
                    &[("old", &existing.version), ("new", &version)],
                ),
            );
            if !existing.enabled {
                ui.label(tr("player_world.disabled"));
            }
        } else {
            ui.label(trf("player_world.create", &[("version", &version)]));
        }
    }
    ui.label(tr("player_world.comparison"));
    ScrollArea::horizontal()
        .id_salt("lod-review")
        .show(ui, |ui| {
            Grid::new("world-compare").striped(true).show(ui, |ui| {
                for label in [
                    "LOD",
                    tr("player_world.memory"),
                    tr("quality.distance"),
                    tr("quality.cells"),
                    tr("quality.limit"),
                ] {
                    ui.strong(label);
                }
                ui.end_row();
                for (i, lod) in LODS.iter().enumerate() {
                    ui.label(lod.to_uppercase());
                    ui.label(format!("{} → {}", report.current.mb[i], next.mb[i]));
                    let before = report.current.cap[i];
                    ui.label(format!(
                        "{} → {}",
                        cap_text(before),
                        cap_text(next.cap[i].or(before))
                    ));
                    ui.label(report.outdoor[i].to_string());
                    ui.label(report.stream_limit[i].to_string());
                    ui.end_row();
                }
            });
        });
    ui.separator();
    ui.horizontal_wrapped(|ui| {
        for (label, limits, n) in [
            (tr("player_world.cars"), report.car_range, request.cars),
            (
                tr("player_world.pedestrians"),
                report.pedestrian_range,
                request.pedestrians,
            ),
        ] {
            let from = range_text(limits);
            let to = limits
                .and(n)
                .map_or_else(|| from.clone(), |n| n.to_string());
            ui.label(format!("{label} · {from} → {to}"));
        }
        if let Some(percent) = request.range_percent {
            ui.label(format!("{} · 100 → {percent} %", tr("player_world.range")));
        }
    });
    if request.range_percent.is_some() {
        for manager in &report.distances {
            let category = tr(if manager.cars {
                "player_world.cars"
            } else {
                "player_world.pedestrians"
            });
            ui.strong(category);
            let value = |slot: usize, col: usize| {
                manager.metres[slot].map_or_else(
                    || "—".to_string(),
                    |pair| {
                        format!("{:.2}", pair[col])
                            .trim_end_matches('0')
                            .trim_end_matches('.')
                            .to_string()
                    },
                )
            };
            let interval =
                |base: usize, col: usize| format!("{}–{}", value(base, col), value(base + 1, col));
            for (key, slot) in [
                ("player_world.hidden", 0),
                ("player_world.visible", 2),
                ("player_world.removal", 4),
            ] {
                let show = |col| {
                    if slot == 4 {
                        value(slot, col)
                    } else {
                        interval(slot, col)
                    }
                };
                ui.label(format!(
                    "{} · {} → {}{}",
                    tr(key),
                    show(0),
                    show(1),
                    tr("graphics.world_metres")
                ));
            }
        }
    }
    ui.weak(tr("player_world.limits"));
    ui.label(trf(
        "player_world.affected",
        &[
            ("districts", &report.districts),
            ("periods", &report.changed_periods),
            ("managers", &report.distances.len()),
            ("resources", &report.resources),
        ],
    ));
    if report.resources == 0 {
        ui.weak(tr("player_world.same"));
        return;
    }
    warnings(ui, request);
    ui.separator();
    ui.weak(tr("player_world.undo"));
}
