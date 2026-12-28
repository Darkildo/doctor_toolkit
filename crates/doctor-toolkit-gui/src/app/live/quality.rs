//! Per-city streaming settings and two comparable samples from the Live link.
//! The samples belong to the editor so A survives a game restart.

mod route;
use super::{BrowserApp, Cmd, Level, shared, tr};
use doctor_toolkit::level::quality::{CITIES, LODS, Preset, Preview, REQUEST, Settings};
pub(super) use doctor_toolkit::live::quality::Capture;
use doctor_toolkit::live::quality::Run;
use doctor_toolkit_mods::WARN;
pub(super) use route::Recording;
use std::path::PathBuf;

#[derive(Default)]
pub(super) struct Panel {
    project: Option<PathBuf>,
    city: usize,
    edit: Option<(Preview, Settings)>,
    runs: [Option<Run>; 2],
    trips: route::Trips,
}

impl Panel {
    fn read(&mut self, app: &BrowserApp) -> Result<(), String> {
        self.edit = None;
        let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
        let ws = app.workspace_for_reading()?;
        let preview = Preview::read(game, &ws, CITIES[self.city]).map_err(|e| e.to_string())?;
        let current = preview.current;
        self.edit = Some((preview, current));
        Ok(())
    }

    fn apply(&mut self, app: &mut BrowserApp) -> Result<(), String> {
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        let Some((view, next)) = &self.edit else {
            return Ok(());
        };
        let ws = app.workspace_mut()?;
        if view
            .apply(&game, ws, *next)
            .map_err(|e| e.to_string())?
            .is_some()
        {
            app.after_edit(game.find_stream(&view.city));
            app.notify(Level::Info, tr("quality.recorded").to_owned());
        }
        self.read(app)
    }

    pub(super) fn show(&mut self, app: &mut BrowserApp, ui: &mut egui::Ui, busy: bool) {
        let project = app.workspace_dir();
        if self.project != project {
            *self = Self {
                project,
                ..Self::default()
            };
        }
        let (capture, available) = {
            let mut s = shared(&app.play.live.shared);
            (
                s.capture.take(),
                s.connected && s.profile_ok && s.hello.as_ref().is_some_and(|h| h.edition_ok),
            )
        };
        if let Some(raw) = capture {
            let slot = usize::from(raw.second);
            self.runs[slot] = Some(raw.summary(
                app.game.as_deref(),
                app.index.as_deref(),
                app.workspace_for_reading().ok().as_ref(),
            ));
        }
        self.trips.collect(app);
        egui::CollapsingHeader::new(tr("quality.title"))
            .id_salt("lod-profile")
            .show(ui, |ui| {
                ui.horizontal_wrapped(|ui| {
                    for (i, key) in ["quality.ny", "quality.miami", "quality.cuba"]
                        .iter()
                        .enumerate()
                    {
                        if ui.selectable_value(&mut self.city, i, tr(key)).changed() {
                            self.edit = None;
                        }
                    }
                    if ui.button(tr("quality.read")).clicked()
                        && let Err(e) = self.read(app)
                    {
                        app.notify(Level::Error, e);
                    }
                });
                if let Some((view, next)) = &mut self.edit
                    && settings(ui, view, next)
                    && let Err(e) = self.apply(app)
                {
                    app.notify(Level::Error, e);
                }
                ui.separator();
                self.trips
                    .show(app, ui, available && !busy, CITIES[self.city]);
                ui.separator();
                ui.strong(tr("quality.compare"));
                if available {
                    ui.label(tr("quality.compare_hint"));
                    ui.horizontal_wrapped(|ui| {
                        for (second, key) in
                            [(false, "quality.capture_a"), (true, "quality.capture_b")]
                        {
                            if ui.add_enabled(!busy, egui::Button::new(tr(key))).clicked() {
                                self.runs[usize::from(second)] = None;
                                app.play.live.send(Cmd::Capture(second));
                            }
                        }
                    });
                } else {
                    ui.weak(tr("quality.offline"));
                }
                if self.runs.iter().any(Option::is_some) {
                    compare(ui, &self.runs);
                    if ui.button(tr("quality.clear")).clicked() {
                        self.runs = [None, None];
                    }
                }
            });
    }
}

fn settings(ui: &mut egui::Ui, view: &Preview, next: &mut Settings) -> bool {
    ui.horizontal_wrapped(|ui| {
        for (key, p) in [
            ("quality.stock", Preset::Stock),
            ("quality.low_memory", Preset::LowMemory),
            ("quality.economy", Preset::Economy),
            ("quality.balanced_laa", Preset::BalancedLaa),
            ("quality.detail", Preset::Detail),
        ] {
            ui.selectable_value(next, p.settings(&view.city), tr(key));
        }
    });
    ui.weak(tr("quality.hint"));
    egui::ScrollArea::horizontal()
        .id_salt("lod-values-scroll")
        .show(ui, |ui| {
            egui::Grid::new("quality-values")
                .striped(true)
                .show(ui, |ui| {
                    for name in [
                        "LOD",
                        tr("quality.cells"),
                        tr("quality.mb"),
                        tr("quality.distance"),
                        tr("quality.limit"),
                    ] {
                        ui.strong(name);
                    }
                    ui.end_row();
                    for (i, lod) in LODS.iter().enumerate() {
                        ui.label(*lod);
                        ui.label(view.outdoor[i].to_string());
                        ui.add(
                            egui::DragValue::new(&mut next.mb[i])
                                .range(view.budget_range(i))
                                .clamp_existing_to_range(false),
                        );
                        if let Some(m) = &mut next.cap[i] {
                            ui.horizontal(|ui| {
                                ui.add(egui::DragValue::new(m).range(0..=REQUEST[i]));
                                if ui
                                    .small_button("↺")
                                    .on_hover_text(tr("quality.remove_cap"))
                                    .clicked()
                                {
                                    *m = 0;
                                }
                            });
                        } else if ui.button(tr("quality.mixed")).clicked() {
                            next.cap[i] = Some(0);
                        }
                        ui.label(view.stream_limit[i].to_string());
                        ui.end_row();
                    }
                });
        });
    ui.weak(tr("quality.ranges"));
    let stock = Preset::Stock.settings(&view.city);
    if next.mb.iter().zip(stock.mb).any(|(&n, m)| n > m) {
        ui.colored_label(
            doctor_toolkit_mods::theme::status(ui, WARN),
            tr("quality.memory_risk"),
        );
    }
    if next.mb.iter().zip(stock.mb).any(|(&n, m)| n < m) {
        ui.weak(tr("quality.reload_risk"));
    }
    if next.cap != view.current.cap || next.cap.iter().any(|m| *m != Some(0)) {
        ui.colored_label(
            doctor_toolkit_mods::theme::status(ui, WARN),
            tr("quality.experimental"),
        );
    }
    if view.validate(*next).is_err() {
        ui.colored_label(
            doctor_toolkit_mods::theme::status(ui, WARN),
            tr("quality.invalid"),
        );
        return false;
    }
    ui.add_enabled(
        *next != view.current,
        egui::Button::new(tr("quality.apply")),
    )
    .clicked()
}

fn compare(ui: &mut egui::Ui, runs: &[Option<Run>; 2]) {
    let both = runs[0].as_ref().zip(runs[1].as_ref());
    let comparable = both.is_some_and(|(a, b)| a.comparable(b));
    if both.is_some() && !comparable {
        ui.colored_label(
            doctor_toolkit_mods::theme::status(ui, WARN),
            tr("quality.different"),
        );
    }
    if runs.iter().flatten().any(|r| r.inconsistent_memory) {
        ui.weak(tr("quality.wine"));
    }
    if runs.iter().flatten().any(|r| r.near_limit) {
        ui.colored_label(
            doctor_toolkit_mods::theme::status(ui, WARN),
            tr("quality.risk"),
        );
    }
    egui::ScrollArea::horizontal()
        .id_salt("lod-runs-scroll")
        .show(ui, |ui| {
            egui::Grid::new("quality-runs")
                .striped(true)
                .show(ui, |ui| {
                    ui.label(tr("quality.metric"));
                    ui.strong("A");
                    ui.strong("B");
                    ui.strong("Δ B−A");
                    ui.end_row();
                    ui.label(tr("quality.city"));
                    for r in runs {
                        ui.label(r.as_ref().and_then(|r| r.city).unwrap_or("—"));
                    }
                    ui.label("");
                    ui.end_row();
                    for (i, key) in [
                        "FPS",
                        "p95 (ms)",
                        "max (ms)",
                        tr("quality.committed"),
                        tr("quality.free"),
                        tr("quality.block"),
                        tr("quality.textures"),
                        tr("quality.streams"),
                        tr("quality.assets"),
                        "≈ High",
                        "≈ Medium",
                        "≈ Low",
                    ]
                    .iter()
                    .enumerate()
                    {
                        ui.label(*key);
                        let row = runs
                            .each_ref()
                            .map(|r| r.as_ref().and_then(|r| r.values[i]));
                        for value in row {
                            ui.monospace(value.map_or_else(
                                || "—".into(),
                                |v| {
                                    if i < 6 {
                                        format!("{v:.1}")
                                    } else {
                                        format!("{v:.0}")
                                    }
                                },
                            ));
                        }
                        let delta = row[0]
                            .zip(row[1])
                            .filter(|_| comparable)
                            .map(|(a, b)| b - a);
                        ui.monospace(delta.map_or_else(|| "—".into(), |v| format!("{v:+.1}")));
                        ui.end_row();
                    }
                });
        });
    ui.weak(tr("quality.estimates"));
}

#[test]
fn capturing_a_live_sample_is_read_only() {
    assert!(!Cmd::Capture(false).writes());
}
