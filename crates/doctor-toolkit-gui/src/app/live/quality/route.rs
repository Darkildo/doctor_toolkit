//! Route recording runs on the existing Live thread. The UI owns each job,
//! so changing project or cancelling cannot send work to another session.
use super::{BrowserApp, Level, shared, tr};
use doctor_toolkit::live::{
    Client,
    route::{Delta, Display, Grid, MAX_SAMPLES, Mismatch, Route, Summary},
};
use doctor_toolkit_mods::WARN;
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

pub(in crate::app::live) struct Recording {
    slot: usize,
    route: Option<Route>,
    count: usize,
    grids: Vec<Grid>,
    due: Instant,
    failed: Option<String>,
}

impl Recording {
    pub(in crate::app::live) fn poll(&mut self, client: &mut Client) {
        let Some(route) = &mut self.route else {
            return;
        };
        if self.due > Instant::now() || self.failed.is_some() || route.count() >= self.count {
            return;
        }
        self.due += Duration::from_secs(1);
        if let Err(e) = route.capture(client, &self.grids) {
            self.failed = Some(e.to_string());
        }
    }
}

/// Complete trips never change. Avoid sorting minutes of frame intervals
/// on each repaint while the user is looking at the results.
#[derive(Default)]
struct Results {
    routes: [Option<Route>; 2],
    summaries: [Option<Summary>; 2],
    comparison: Option<Result<Delta, Mismatch>>,
}

impl Results {
    fn replace(&mut self, slot: usize, route: Option<Route>) {
        self.summaries[slot] = route.as_ref().map(Route::summary);
        self.routes[slot] = route;
        self.comparison = self.routes[0]
            .as_ref()
            .zip(self.routes[1].as_ref())
            .map(|(a, b)| a.compare(b));
    }

    fn any(&self) -> bool {
        self.routes.iter().any(Option::is_some)
    }
}

#[derive(Default)]
pub(super) struct Trips {
    results: Results,
    active: Option<Arc<Mutex<Recording>>>,
    display: Display,
    count: usize,
    uncapped: bool,
}

impl Trips {
    pub(super) fn collect(&mut self, app: &mut BrowserApp) {
        let Some(active) = self.active.clone() else {
            return;
        };
        let Ok(mut job) = active.try_lock() else {
            return;
        };
        let connected = {
            let s = shared(&app.play.live.shared);
            s.connected
                && s.route
                    .as_ref()
                    .is_some_and(|job| job.ptr_eq(&Arc::downgrade(&active)))
        };
        if let Some(reason) = job.failed.take() {
            app.notify(Level::Error, reason);
        } else if job.route.as_ref().is_some_and(|r| r.count() == job.count) {
            self.results.replace(job.slot, job.route.take());
            app.notify(Level::Info, tr("live.profile_done").to_owned());
        } else if !connected {
            app.notify(Level::Error, tr("quality.route_lost").to_owned());
        } else {
            return;
        }
        self.active = None;
    }

    fn start(&mut self, app: &BrowserApp, slot: usize, city: &str) {
        let grid = app.game.as_deref().and_then(|game| {
            let ws = app.workspace_for_reading().ok()?;
            Grid::read(game, &ws, city).ok()
        });
        let job = Arc::new(Mutex::new(Recording {
            slot,
            route: Some(Route::new(self.display, self.uncapped)),
            count: self.count,
            grids: grid.into_iter().collect(),
            due: Instant::now(),
            failed: None,
        }));
        let mut s = shared(&app.play.live.shared);
        if s.connected && s.profile_ok && s.hello.as_ref().is_some_and(|h| h.edition_ok) {
            s.route = Some(Arc::downgrade(&job));
            self.active = Some(job);
            self.results.replace(slot, None);
        }
    }

    pub(super) fn show(
        &mut self,
        app: &BrowserApp,
        ui: &mut egui::Ui,
        available: bool,
        city: &str,
    ) {
        if self.count == 0 {
            self.count = 12;
        }
        ui.strong(tr("quality.routes"));
        ui.weak(tr("quality.route_hint"));
        if self.active.is_some() {
            ui.horizontal_wrapped(|ui| {
                if let Some(active) = self.active.as_ref()
                    && let Ok(job) = active.try_lock()
                    && let Some(route) = &job.route
                {
                    ui.label(format!(
                        "{}   {} / {}",
                        ["A", "B"][job.slot],
                        route.count(),
                        self.count
                    ));
                } else {
                    ui.spinner();
                }
                if ui.button(tr("quality.route_cancel")).clicked() {
                    self.active = None;
                }
            });
        } else {
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("quality.route_points"));
                ui.add(egui::DragValue::new(&mut self.count).range(2..=MAX_SAMPLES));
                ui.selectable_value(&mut self.display, Display::Windowed, tr("quality.windowed"));
                ui.selectable_value(
                    &mut self.display,
                    Display::Fullscreen,
                    tr("quality.fullscreen"),
                );
            });
            ui.checkbox(&mut self.uncapped, tr("quality.route_uncapped"));
            ui.horizontal_wrapped(|ui| {
                for (i, key) in ["quality.route_a", "quality.route_b"].iter().enumerate() {
                    if ui
                        .add_enabled(available, egui::Button::new(tr(key)))
                        .clicked()
                    {
                        self.start(app, i, city);
                    }
                }
                if self.results.any() && ui.button(tr("quality.route_clear")).clicked() {
                    self.results = Results::default();
                }
            });
        }
        if self.results.any() {
            table(ui, &self.results);
        }
    }
}

fn table(ui: &mut egui::Ui, results: &Results) {
    let delta = match results.comparison.as_ref() {
        Some(Ok(d)) => Some(d),
        Some(Err(why)) => {
            let key = match why {
                Mismatch::FrameCap => "quality.route_cap",
                Mismatch::Incomplete => "quality.route_short",
                Mismatch::Display => "quality.route_display",
                Mismatch::Position => "quality.route_position",
                Mismatch::Time => "quality.route_time",
                Mismatch::City | Mismatch::Clock => "quality.different",
            };
            ui.colored_label(doctor_toolkit_mods::theme::status(ui, WARN), tr(key));
            None
        }
        None => None,
    };
    let samples = &results.summaries;
    if samples.iter().flatten().any(|s| s.near_limit) {
        ui.colored_label(
            doctor_toolkit_mods::theme::status(ui, WARN),
            tr("quality.risk"),
        );
    }
    if samples.iter().flatten().any(|s| s.inconsistent_memory) {
        ui.weak(tr("quality.wine"));
    }
    if results.comparison.is_none() && samples.iter().flatten().any(|s| !s.uncapped_confirmed) {
        ui.weak(tr("quality.route_cap"));
    }
    egui::ScrollArea::horizontal()
        .id_salt("lod-routes-scroll")
        .show(ui, |ui| {
            egui::Grid::new("lod-routes").striped(true).show(ui, |ui| {
                ui.strong(tr("quality.metric"));
                ui.strong("A");
                ui.strong("B");
                ui.strong("Δ B−A");
                ui.end_row();
                let mut row =
                    |label: &str, get: &dyn Fn(&Summary) -> Option<String>, diff: Option<f64>| {
                        ui.label(label);
                        for s in samples {
                            ui.monospace(s.as_ref().and_then(get).unwrap_or_else(|| "—".into()));
                        }
                        ui.monospace(diff.map_or_else(|| "—".into(), |v| format!("{v:+.1}")));
                        ui.end_row();
                    };
                let n = |v: Option<f64>| v.map(|v| format!("{v:.1}"));
                let d = delta;
                row(
                    tr("quality.route_count"),
                    &|s| Some(format!("{} / {}", s.points, s.frames)),
                    None,
                );
                row(
                    tr("quality.route_sync"),
                    &|s| Some(format!("{} / {}", s.vsync?, s.windowed_limiter?)),
                    None,
                );
                row("FPS", &|s| n(s.fps), d.map(|d| d.fps));
                row("p50 (ms)", &|s| n(s.p50_ms), d.map(|d| d.p50_ms));
                row("p95 (ms)", &|s| n(s.p95_ms), d.map(|d| d.p95_ms));
                row("p99 (ms)", &|s| n(s.p99_ms), d.map(|d| d.p99_ms));
                row(
                    tr("quality.route_slow"),
                    &|s| Some(s.frames_over_50_ms?.to_string()),
                    d.map(|d| d.frames_over_50_ms as f64),
                );
                row(
                    tr("quality.route_hitch"),
                    &|s| Some(s.frames_over_100_ms?.to_string()),
                    d.map(|d| d.frames_over_100_ms as f64),
                );
                row("max (ms)", &|s| n(s.max_ms), d.map(|d| d.max_ms));
                row(
                    tr("quality.route_peak"),
                    &|s| n(s.peak_committed_mib),
                    d.and_then(|d| d.peak_committed_mib),
                );
                row(
                    tr("quality.route_free"),
                    &|s| n(s.min_free_mib),
                    d.and_then(|d| d.min_free_mib),
                );
                row(
                    tr("quality.route_block"),
                    &|s| n(s.min_largest_free_mib),
                    None,
                );
                row(
                    tr("quality.textures"),
                    &|s| Some(format!("{} (+{})", s.peak_textures?, s.spare_textures?)),
                    None,
                );
                row(
                    tr("quality.route_streams"),
                    &|s| Some(s.peak_streams?.to_string()),
                    d.map(|d| d.peak_streams as f64),
                );
                for (i, lod) in ["≈ High", "≈ Medium", "≈ Low"].iter().enumerate() {
                    row(
                        lod,
                        &|s| {
                            Some(format!(
                                "{} / {} (+{})",
                                s.estimated_lod_peaks?[i],
                                s.lod_limits?[i],
                                s.estimated_lod_spare?[i]
                            ))
                        },
                        None,
                    );
                }
            });
        });
    ui.weak(tr("quality.route_estimates"));
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replacing_a_route_drops_its_summary_and_comparison() {
        let mut results = Results::default();
        for i in [0, 1] {
            results.replace(i, Some(Route::new(Display::Windowed, false)));
        }
        assert!(matches!(
            results.comparison,
            Some(Err(Mismatch::Incomplete))
        ));
        results.replace(0, None);
        assert!(results.comparison.is_none());
        assert!(results.summaries[0].is_none());
        assert!(results.summaries[1].is_some());
        assert!(results.any());
    }
}
