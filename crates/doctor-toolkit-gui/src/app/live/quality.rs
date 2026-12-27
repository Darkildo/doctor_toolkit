//! Per-city streaming settings and two comparable samples from the Live link.
//! The samples belong to the editor so A survives a game restart.

use super::{BrowserApp, Client, Cmd, Level, live, proto, shared, tr};
use doctor_toolkit::level::{
    quality::{CITIES, LODS, Preset, Preview, REQUEST, Settings},
    world_grid,
};
use doctor_toolkit::workspace::key::normalize_stream;
use doctor_toolkit_mods::WARN;
use proto::profile::{Profile, Stats, TEXTURES};
use std::collections::HashSet;
use std::path::PathBuf;

const FRAMES: usize = 120;

#[derive(Default)]
pub(super) struct Panel {
    project: Option<PathBuf>,
    city: usize,
    edit: Option<(Preview, Settings)>,
    runs: [Option<Run>; 2],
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
            self.runs[slot] = Some(raw.summary(app));
        }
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
            ("quality.economy", Preset::Economy),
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
        ui.colored_label(WARN, tr("quality.memory_risk"));
    }
    if next.cap != view.current.cap || next.cap.iter().any(|m| *m != Some(0)) {
        ui.colored_label(WARN, tr("quality.experimental"));
    }
    if view.validate(*next).is_err() {
        ui.colored_label(WARN, tr("quality.invalid"));
        return false;
    }
    ui.add_enabled(
        *next != view.current,
        egui::Button::new(tr("quality.apply")),
    )
    .clicked()
}

/// Network reads only on the link thread. No pause, sampling or writes.
pub(super) struct Capture {
    second: bool,
    position: Option<[f32; 3]>,
    names: HashSet<String>,
    profile: Profile,
    edition: String,
}

impl Capture {
    pub(super) fn read(client: &mut Client, second: bool) -> Result<Self, live::LinkError> {
        let position = client.player()?.map(|p| p.position);
        let names = client
            .streams()?
            .into_iter()
            .map(|s| normalize_stream(&s.name))
            .collect();
        let profile = client.profile(false, true, 0)?;
        Ok(Self {
            second,
            position,
            names,
            profile,
            edition: client.hello().edition.clone(),
        })
    }

    fn summary(&self, app: &BrowserApp) -> Run {
        let mut run = Run::of(self);
        if let (Some(game), Some(index)) = (&app.game, &app.index) {
            let streams: HashSet<_> = game
                .streams()
                .iter()
                .enumerate()
                .filter_map(|(i, f)| self.names.contains(&f.stream_name()).then_some(i as u32))
                .collect();
            if !streams.is_empty() {
                run.values[8] = Some(
                    index
                        .entries
                        .iter()
                        .filter(|e| streams.contains(&e.stream))
                        .count() as f64,
                );
            }
            if let Some(city) = run.city
                && let Ok(ws) = app.workspace_for_reading()
                && let Ok(view) = Preview::read(game, &ws, city)
                && let Ok(names) = world_grid::stream_names(game, &ws)
                && let Ok(grids) = world_grid::level_grids(game, &ws, city)
            {
                for (i, limit) in view.stream_limit.into_iter().enumerate() {
                    if let Some(grid) = grids
                        .iter()
                        .find(|g| g.grid.main_lod_mask() == Some(1 << i))
                    {
                        let n = grid
                            .grid
                            .cells
                            .iter()
                            .filter_map(|c| names.get(&c.stream_hash.0))
                            .filter(|s| self.names.contains(&normalize_stream(s)))
                            .count();
                        run.values[9 + i] = Some(n as f64);
                        run.near_limit |= n * 10 >= limit as usize * 9;
                    }
                }
            }
        }
        run
    }
}

#[derive(Default)]
struct Run {
    city: Option<&'static str>,
    position: Option<[f32; 3]>,
    edition: String,
    clock: proto::profile::Clock,
    values: [Option<f64>; 12],
    near_limit: bool,
    inconsistent_memory: bool,
}

impl Run {
    fn of(c: &Capture) -> Self {
        let profile = &c.profile;
        let mut r = Self {
            city: {
                let mut cities = CITIES.into_iter().filter(|city| c.names.contains(*city));
                cities.next().filter(|_| cities.next().is_none())
            },
            position: c.position,
            edition: c.edition.clone(),
            clock: profile.clock,
            ..Self::default()
        };
        let frames = &profile.present_interval_us;
        if profile.present_hooked
            && frames.len() >= FRAMES
            && let Some(s) = Stats::of(&frames[frames.len() - FRAMES..])
            && s.total_us > 0
        {
            r.values[0] = Some(s.per_second());
            r.values[1] = Some(f64::from(s.p95_us) / 1000.);
            r.values[2] = Some(f64::from(s.max_us) / 1000.);
        }
        if let Some(m) = profile.memory.filter(|m| m.finished) {
            r.values[3] = Some(m.committed as f64 / 1048576.);
            // Wine may count almost all free space as reserved. If the
            // two queries disagree substantially, do not infer fragmentation
            // from VirtualQuery (docs/analysis/performance.md §5).
            r.inconsistent_memory =
                m.total_virtual > 0 && m.free.abs_diff(m.avail_virtual) > 64 << 20;
            let free = if m.total_virtual > 0 {
                m.avail_virtual
            } else {
                m.free
            };
            r.values[4] = Some(free as f64 / 1048576.);
            r.near_limit |= free < 256 << 20;
            if !r.inconsistent_memory {
                r.values[5] = Some(m.largest_free as f64 / 1048576.);
                r.near_limit |= m.largest_free < 64 << 20;
            }
        }
        if let Some(t) = &profile.textures {
            r.values[6] = Some(f64::from(t.taken));
            r.near_limit |= t.taken as usize * 10 >= TEXTURES * 9;
        }
        r.values[7] = Some(c.names.len() as f64);
        r
    }

    fn comparable(&self, b: &Self) -> bool {
        self.city.is_some()
            && self.city == b.city
            && self.edition == b.edition
            && self.clock.back_buffer.is_some()
            && self.clock.back_buffer == b.clock.back_buffer
            && self.clock.vsync == b.clock.vsync
            && self.clock.windowed_limiter == b.clock.windowed_limiter
            && self.clock.fixed_step == b.clock.fixed_step
            && self.clock.sim_hz == b.clock.sim_hz
            && self.position.zip(b.position).is_some_and(|(a, b)| {
                a.into_iter()
                    .zip(b)
                    .map(|(x, y)| (x - y).powi(2))
                    .sum::<f32>()
                    <= 25. * 25.
            })
    }
}

fn compare(ui: &mut egui::Ui, runs: &[Option<Run>; 2]) {
    let both = runs[0].as_ref().zip(runs[1].as_ref());
    let comparable = both.is_some_and(|(a, b)| a.comparable(b));
    if both.is_some() && !comparable {
        ui.colored_label(WARN, tr("quality.different"));
    }
    if runs.iter().flatten().any(|r| r.inconsistent_memory) {
        ui.weak(tr("quality.wine"));
    }
    if runs.iter().flatten().any(|r| r.near_limit) {
        ui.colored_label(WARN, tr("quality.risk"));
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

#[cfg(test)]
mod tests {
    use super::*;
    use proto::profile::{Clock, MemoryMap, TextureUse};

    #[test]
    fn capture_reads_memory_and_streams_without_writes_or_reset() {
        let game = live::fake::FakeGame::start(live::Config {
            port: 0,
            token: "test".into(),
            writes: false,
            ..Default::default()
        })
        .unwrap();
        let mut client = Client::connect(
            &game.endpoint("test"),
            "quality",
            std::time::Duration::from_secs(5),
        )
        .unwrap();
        assert!(!Cmd::Capture(false).writes());
        let a = Capture::read(&mut client, false).unwrap();
        let b = Capture::read(&mut client, true).unwrap();
        assert_eq!(a.profile.reset_at_us, b.profile.reset_at_us);
        let sample = Run::of(&a);
        assert!(sample.values[3].is_some());
        assert_eq!(sample.values[6], Some(5.));
        assert_eq!(
            sample.values[7],
            Some(client.streams().unwrap().len() as f64)
        );
    }

    #[test]
    fn only_complete_samples_count_and_runs_must_match() {
        let mut c = Capture {
            second: false,
            edition: "PC".into(),
            position: Some([0.; 3]),
            names: HashSet::from(["gf2/queens".into()]),
            profile: Profile {
                present_hooked: true,
                present_interval_us: vec![20000; FRAMES - 1],
                memory: Some(MemoryMap::default()),
                clock: Clock {
                    back_buffer: Some([1920, 1080]),
                    ..Default::default()
                },
                ..Default::default()
            },
        };
        let empty = Run::of(&c);
        assert!(empty.values[..7].iter().all(Option::is_none));
        assert!(!empty.near_limit);
        c.profile.memory = Some(MemoryMap {
            finished: true,
            total_virtual: 2047 << 20,
            avail_virtual: 1577 << 20,
            free: 6 << 20,
            largest_free: 1 << 20,
            ..Default::default()
        });
        let wine = Run::of(&c);
        assert!(wine.inconsistent_memory && !wine.near_limit);
        assert_eq!(wine.values[4], Some(1577.));
        assert_eq!(wine.values[5], None);
        c.profile.present_interval_us.push(20000);
        c.profile.textures = Some(TextureUse {
            taken: 3700,
            ..Default::default()
        });
        let a = Run::of(&c);
        assert!(a.near_limit);
        assert_eq!(a.values[0], Some(50.));
        assert_eq!(a.values[2], Some(20.));
        c.position = Some([25., 0., 0.]);
        assert!(a.comparable(&Run::of(&c)));
        c.position = Some([26., 0., 0.]);
        assert!(!a.comparable(&Run::of(&c)));
        c.position = a.position;
        c.profile.clock.back_buffer = None;
        assert!(!a.comparable(&Run::of(&c)));
        c.profile.clock = a.clock;
        c.names = HashSet::from(["gf2/cuba".into()]);
        assert!(!a.comparable(&Run::of(&c)));
        c.names.insert("gf2/queens".into());
        assert!(!a.comparable(&Run::of(&c)));
    }
}
