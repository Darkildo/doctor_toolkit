//! One saved camera pass per loaded set. Render one frame per repaint and
//! send its pixels to a worker; never queue whole galleries of RGBA data.
use super::{LevelView, Sets, tr, trf};
use crate::level_view::camera_route::{Metrics, Pass, Route};
use doctor_toolkit::project::camera_run::{self, Draft, MAX_FRAMES, SIZES};
use serde::{Deserialize, Serialize};
use std::path::Path;
use std::sync::mpsc::{self, Receiver, TryRecvError};

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Stored {
    folder: String,
    report: Report,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
struct Report {
    revision: u64,
    edited: bool,
    route: Route,
    frames: Vec<(String, Metrics)>,
}

fn metrics(m: &Metrics) -> String {
    let gpu = m.recent_gpu_ns.map_or_else(
        || tr("frame_stats.none").to_string(),
        |n| format!("{:.2}", n as f64 / 1e6),
    );
    trf(
        "camera_route.metrics",
        &[
            ("objects", &m.objects),
            ("triangles", &m.triangles),
            ("draws", &m.draws),
            ("cpu", &format!("{:.2}", m.cpu_ms())),
            ("gpu", &gpu),
            (
                "memory",
                &format!(
                    "{:.1}",
                    (m.estimated_mesh_bytes as f64 + m.estimated_texture_bytes as f64) / 1048576.
                ),
            ),
        ],
    )
}

impl Report {
    fn summary(&self) -> String {
        let side = tr(if self.edited {
            "view.my_edits"
        } else {
            "view.as_game"
        });
        let [w, h] = self.route.size;
        let mut lines = vec![
            format!(
                "{side} · {w} × {h} · {} {}",
                tr("camera_route.revision"),
                self.revision
            ),
            tr("camera_route.hint").to_owned(),
        ];
        for (i, ((name, _), (_, m))) in self.route.cameras.iter().zip(&self.frames).enumerate() {
            lines.push(format!("{:02}.png · {name} · {}", i + 1, metrics(m)));
        }
        lines.join("\n")
    }
}

enum Writer {
    Ready(Draft),
    Busy(Receiver<Result<(Draft, String), String>>),
}

struct Running {
    slot: usize,
    pass: Pass,
    frames: Vec<(String, Metrics)>,
    writer: Option<Writer>,
}

impl Running {
    fn start(root: &Path, level: &LevelView, slot: usize, route: &Route) -> Result<Self, String> {
        let pass = route.begin(level)?;
        let draft = Draft::new(root, route.size, route.cameras.len()).map_err(|e| e.to_string())?;
        Ok(Self {
            slot,
            pass,
            frames: vec![],
            writer: Some(Writer::Ready(draft)),
        })
    }

    fn advance(
        &mut self,
        level: &LevelView,
        ctx: &egui::Context,
    ) -> Result<Option<Stored>, String> {
        if self.pass.revision != level.revision()
            || self.pass.edited != (level.side() == doctor_toolkit::level::Side::Edited)
        {
            return Err(tr("camera_route.stale").into());
        }
        let mut draft = match self
            .writer
            .take()
            .ok_or_else(|| tr("camera_route.stale").to_owned())?
        {
            Writer::Ready(draft) => draft,
            Writer::Busy(rx) => match rx.try_recv() {
                Ok(done) => {
                    let (draft, hash) = done?;
                    self.frames.last_mut().expect("pending frame").0 = hash;
                    draft
                }
                Err(TryRecvError::Empty) => {
                    self.writer = Some(Writer::Busy(rx));
                    return Ok(None);
                }
                Err(TryRecvError::Disconnected) => return Err(tr("camera_route.stale").into()),
            },
        };
        let index = self.frames.len();
        if index == self.pass.route.cameras.len() {
            let report = Report {
                revision: self.pass.revision,
                edited: self.pass.edited,
                route: self.pass.route.clone(),
                frames: std::mem::take(&mut self.frames),
            };
            let folder = draft
                .finish(&report.summary(), &report)
                .map_err(|e| e.to_string())?;
            return Ok(Some(Stored { report, folder }));
        }
        let (m, pixels) = self.pass.capture(level, index)?;
        self.frames.push((String::new(), m));
        let (tx, rx) = mpsc::channel();
        let ctx = ctx.clone();
        std::thread::spawn(move || {
            let result = draft
                .frame(&pixels)
                .map(|hash| (draft, hash))
                .map_err(|e| e.to_string());
            if tx.send(result).is_ok() {
                ctx.request_repaint();
            }
        });
        self.writer = Some(Writer::Busy(rx));
        Ok(None)
    }
}

#[derive(Default)]
pub(super) struct Controls {
    size: Option<[u32; 2]>,
    running: Option<Running>,
    selected: usize,
    pictures: [Option<egui::TextureHandle>; 2],
}

impl Controls {
    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        root: &Path,
        level: &LevelView,
        sets: &Sets,
    ) -> Result<Option<Sets>, String> {
        if let Some(run) = &mut self.running {
            let cancel = ui
                .horizontal(|ui| {
                    ui.spinner();
                    ui.label(format!(
                        "{}/{}",
                        run.frames.len(),
                        run.pass.route.cameras.len()
                    ));
                    ui.button(tr("dialog.cancel")).clicked()
                })
                .inner;
            if cancel {
                self.running = None;
                return Ok(None);
            }
            let slot = run.slot;
            let result = run.advance(level, ui.ctx());
            if matches!(result, Ok(None)) {
                return Ok(None);
            }
            self.running = None;
            if let Some(done) = result? {
                self.pictures = [None, None];
                let mut next = sets.clone();
                next.runs[slot] = Some(done);
                return Ok(Some(next));
            }
        }
        let mut next = None;
        ui.weak(tr("camera_route.setup"));
        let size = self
            .size
            .get_or_insert_with(|| sets.route.as_ref().map_or(SIZES[1], |r| r.size));
        let mut save = false;
        ui.horizontal_wrapped(|ui| {
            egui::ComboBox::from_id_salt("pass resolution")
                .selected_text(format!("{} × {}", size[0], size[1]))
                .show_ui(ui, |ui| {
                    for value in SIZES {
                        ui.selectable_value(size, value, format!("{} × {}", value[0], value[1]));
                    }
                });
            save = ui
                .add_enabled(
                    (1..=MAX_FRAMES).contains(&sets.cameras.len()) && !level.busy(),
                    egui::Button::new(tr("camera_route.save")),
                )
                .clicked();
        });
        if save {
            let mut cameras: Vec<_> = sets.cameras.iter().map(|(k, v)| (k.clone(), *v)).collect();
            // Refresh poses and settings without losing a custom ordering.
            if let Some(route) = &sets.route {
                cameras.sort_by_key(|(name, _)| {
                    route
                        .cameras
                        .iter()
                        .position(|(key, _)| name == key)
                        .unwrap_or(usize::MAX)
                });
            }
            let mut saved = sets.clone();
            saved.route = Some(level.camera_route(cameras, *size)?);
            return Ok(Some(saved));
        }
        let Some(route) = &sets.route else {
            return Ok(None);
        };
        let [w, h] = route.size;
        ui.label(format!("{} · {w} × {h}", tr("camera_route.saved")));
        let mut reorder = None;
        egui::ScrollArea::vertical()
            .id_salt("camera order")
            .max_height(105.)
            .show(ui, |ui| {
                for (i, (name, _)) in route.cameras.iter().enumerate() {
                    ui.horizontal(|ui| {
                        if ui.add_enabled(i > 0, egui::Button::new("↑")).clicked() {
                            reorder = Some((i, i - 1));
                        }
                        if ui
                            .add_enabled(i + 1 < route.cameras.len(), egui::Button::new("↓"))
                            .clicked()
                        {
                            reorder = Some((i, i + 1));
                        }
                        ui.label(format!("{}. {name}", i + 1));
                    });
                }
            });
        if let Some((a, b)) = reorder {
            let mut saved = sets.clone();
            saved.route.as_mut().expect("saved").cameras.swap(a, b);
            next = Some(saved);
        }
        let mut start = None;
        ui.horizontal_wrapped(|ui| {
            for (slot, key) in ["camera_route.before", "camera_route.after"]
                .into_iter()
                .enumerate()
            {
                if ui
                    .add_enabled(!level.busy(), egui::Button::new(tr(key)))
                    .clicked()
                {
                    start = Some(slot);
                }
            }
        });
        if let Some(slot) = start {
            self.running = Some(Running::start(root, level, slot, route)?);
            ui.ctx().request_repaint();
        }
        self.results(ui, root, sets)?;
        Ok(next)
    }

    fn results(&mut self, ui: &mut egui::Ui, root: &Path, sets: &Sets) -> Result<(), String> {
        let [first, second] = &sets.runs;
        let count = sets
            .runs
            .iter()
            .flatten()
            .map(|r| r.report.frames.len())
            .max()
            .unwrap_or_default();
        if count == 0 {
            return Ok(());
        }
        ui.small(tr("camera_route.hint"));
        let old = self.selected;
        self.selected = self.selected.min(count - 1);
        let show = ui
            .horizontal_wrapped(|ui| {
                ui.add(egui::Slider::new(&mut self.selected, 0..=count - 1).show_value(false));
                ui.button(format!(
                    "{} {}/{}",
                    tr("camera_route.images"),
                    self.selected + 1,
                    count
                ))
                .clicked()
            })
            .inner;
        if old != self.selected {
            self.pictures = [None, None];
        }
        if let (Some(a), Some(b)) = (first, second) {
            let changed = a.report.route.differences(&b.report.route);
            if changed.is_empty() {
                ui.label(tr("camera_route.same"));
                if let (Some((_, m)), Some((_, n))) = (
                    a.report.frames.get(self.selected),
                    b.report.frames.get(self.selected),
                ) {
                    ui.small(trf(
                        "frame_stats.diff",
                        &[
                            (
                                "objects",
                                &format!("{:+}", n.objects as i128 - m.objects as i128),
                            ),
                            (
                                "triangles",
                                &format!("{:+}", n.triangles as i128 - m.triangles as i128),
                            ),
                            ("cpu", &format!("{:+.2}", n.cpu_ms() - m.cpu_ms())),
                        ],
                    ));
                }
            } else {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    trf(
                        "camera_route.different",
                        &[("changes", &changed.join(", "))],
                    ),
                );
            }
        }

        for (slot, run) in sets.runs.iter().enumerate() {
            let Some(stored) = run else { continue };
            let report = &stored.report;
            let index = self.selected;
            let Some((hash, m)) = report.frames.get(index) else {
                continue;
            };
            let Some((name, _)) = report.route.cameras.get(index) else {
                continue;
            };
            let slot_name = tr(if slot == 0 {
                "camera_route.before"
            } else {
                "camera_route.after"
            });
            let side = tr(if report.edited {
                "view.my_edits"
            } else {
                "view.as_game"
            });
            let [w, h] = report.route.size;
            ui.strong(format!("{slot_name} · {name} · {w} × {h}"));
            ui.small(format!(
                "{side} · {} {} · {}",
                tr("camera_route.revision"),
                report.revision,
                metrics(m)
            ));
            if ui.small_button(tr("prefs.open_folder")).clicked() {
                let path = camera_run::folder(root, &stored.folder).map_err(|e| e.to_string())?;
                crate::app::shell::open_external(path.as_os_str())?;
            }
            if show {
                let (w, h, pixels) = camera_run::load_frame(root, &stored.folder, index, hash)
                    .map_err(|e| e.to_string())?;
                let color = egui::ColorImage::from_rgba_unmultiplied([w, h], &pixels);
                self.pictures[slot] = Some(ui.ctx().load_texture(
                    format!("route-{slot}"),
                    color,
                    egui::TextureOptions::LINEAR,
                ));
            }
            if let Some(texture) = &self.pictures[slot] {
                ui.add(egui::Image::new(texture).max_width(ui.available_width()));
            }
        }
        Ok(())
    }
}
