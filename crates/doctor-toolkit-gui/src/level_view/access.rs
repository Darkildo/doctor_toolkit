//! Entrance, destination and local static accessibility in the Zones panel.
//! The expensive work runs against an immutable copy of the collision world.
use super::{LevelView, ObjRef, walk::Built};
use crate::render::LineVertex;
use doctor_toolkit::level::{
    Level, Side,
    reach::Nets,
    walk::{
        access::{self, AreaMap, DoorState, Doors, Issue, Target},
        physics::{BodySize, V3},
    },
};
use doctor_toolkit::resource::graph::{Graph, TYPE_GRAPH, graph_flags};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf};
use std::collections::HashSet;
use std::sync::{
    Arc,
    atomic::{AtomicBool, Ordering},
    mpsc::{self, Receiver, TryRecvError},
};

#[derive(Default)]
pub(super) struct Access {
    a: Option<V3>,
    b: Option<V3>,
    radius: Option<f32>,
    doors: DoorState,
    job: Option<Job>,
    report: Option<Report>,
    status: Option<&'static str>,
    pub revision: u64,
}

struct Job {
    rx: Receiver<Report>,
    cancelled: Arc<AtomicBool>,
}

impl Drop for Job {
    fn drop(&mut self) {
        self.cancelled.store(true, Ordering::Relaxed);
    }
}

struct Report {
    rows: Vec<(ObjRef, Vec<Issue>)>,
    lines: Vec<LineVertex>,
    count: usize,
    limited: bool,
    graphs: usize,
    door_count: usize,
    uncertain: bool,
    failed: usize,
    route: Option<(bool, Option<bool>)>,
}

fn text(issue: &Issue) -> String {
    tr(match issue {
        Issue::HighStep(h) => return trf("access.step", &[("m", &format!("{h:.2}"))]),
        Issue::MissingInterior(s) => {
            return trf("access.interior", &[("hash", &format!("{s:08x}"))]);
        }
        Issue::UnknownMotion => "access.unknown_motion",
        Issue::HingeEstimate => "access.hinge",
        Issue::MissingDoorCollision => "access.no_leaf",
        Issue::Locked => "access.locked",
        Issue::PlayerOnly => "access.player_only",
        Issue::NoSignal => "access.no_signal",
        Issue::Disabled => "access.disabled",
        Issue::NoOutput => "access.no_output",
        Issue::Inside => "access.inside",
        Issue::NoFloor => "access.no_floor",
        Issue::AboveFloor => "access.above_floor",
        Issue::BelowFloor => "access.below_floor",
        Issue::NoApproach => "access.no_approach",
        Issue::OffGraph => "access.off_graph",
    })
    .to_owned()
}

struct Check {
    level: Arc<doctor_toolkit::level::LevelSource>,
    streams: Vec<usize>,
    ws: Option<Workspace>,
    built: Arc<Built>,
    body: BodySize,
    radius: f32,
    a: V3,
    b: Option<V3>,
    targets: Vec<Target>,
    doors: DoorState,
}
impl Check {
    fn run(self, cancelled: &AtomicBool) -> Option<Report> {
        let doors = Doors::simulate(&self.built.world, &self.targets, self.doors);
        let world = doors.changed.as_ref().unwrap_or(&self.built.world);
        let mut failed = self.built.stats.failed;
        let map = AreaMap::explore(world, &self.body, self.a, self.radius, || {
            cancelled.load(Ordering::Relaxed)
        });
        let mut loaded = HashSet::new();
        let mut graphs = Vec::new();
        let game = &self.level.game;
        // A newly placed house can have a graph that isn't in the game
        // index yet. Staged/applied graphs may be present in both sources.
        let mut removed = HashSet::new();
        let mut seen = HashSet::new();
        if let Some(ws) = &self.ws {
            for c in ws
                .changes()
                .filter(|c| c.key.type_id == TYPE_GRAPH && (c.removed || c.is_added()))
            {
                if cancelled.load(Ordering::Relaxed) {
                    return None;
                }
                let Some(s) = game
                    .find_stream(&c.key.stream)
                    .filter(|s| self.streams.contains(s))
                else {
                    continue;
                };
                if c.removed {
                    removed.insert((
                        s,
                        doctor_toolkit::resource::simgroup::Guid(
                            doctor_toolkit::create::guid_bytes(&c.key.ids),
                        ),
                    ));
                    continue;
                }
                match ws
                    .data(&c.key)
                    .ok()
                    .flatten()
                    .and_then(|d| Graph::parse(&d).ok())
                {
                    Some(g)
                        if g.flags & graph_flags::GROUND_PATHING != 0
                            && seen.insert((s, g.guid)) =>
                    {
                        graphs.push((s, g))
                    }
                    Some(_) => {}
                    None => failed += 1,
                }
            }
        }
        let need_doors = self.targets.iter().any(|t| {
            matches!(
                t.kind,
                access::Kind::Door {
                    stream: Some(_),
                    ..
                }
            )
        });
        for &s in &self.streams {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            if need_doors && let Ok(Some(hash)) = game.stream_hash(&game.streams()[s].stream_name())
            {
                loaded.insert(hash);
            }
            for r in self.level.lookup.in_stream(s, TYPE_GRAPH) {
                let bytes = match &self.ws {
                    Some(ws) if s < game.disk_stream_count() => ws.current_data(game, s, r),
                    _ => self.level.resource_data(doctor_toolkit::level::Location {
                        stream: s,
                        resource: r,
                    }),
                };
                match bytes.and_then(|data| Graph::parse(&data)) {
                    Ok(g)
                        if g.flags & graph_flags::GROUND_PATHING != 0
                            && !removed.contains(&(s, g.guid))
                            && seen.insert((s, g.guid)) =>
                    {
                        graphs.push((s, g))
                    }
                    Ok(_) => {}
                    Err(_) => failed += 1,
                }
            }
        }
        let nets = Nets::of(graphs);
        let mut lines = Vec::new();
        let mut line = |a, b, color| {
            lines.push(LineVertex::new(a, color));
            lines.push(LineVertex::new(b, color));
        };
        let [x, y, z] = self.a;
        line(self.a, [x, y + 1.5, z], [45, 255, 90, 255]);
        if let Some([x, y, z]) = self.b {
            line([x, y, z], [x, y + 1.5, z], [50, 120, 255, 255]);
        }
        for &[x, y, z] in &map.obstacles {
            line([x, y, z], [x, y + 0.4, z], [255, 110, 50, 255]);
        }
        let mut rows = Vec::new();
        let mut uncertain = !doors.issues.is_empty() || map.count() == 0;
        for t in self.targets.iter().take(access::MAX_TARGETS) {
            if cancelled.load(Ordering::Relaxed) {
                return None;
            }
            let mut issues = access::inspect(world, &self.body, t, &loaded);
            uncertain |= issues
                .iter()
                .any(|issue| matches!(issue, Issue::MissingInterior(_)));
            if let Some(issue) = doors.issues.get(&t.object) {
                issues.push(issue.clone());
            }
            if !map.limited && map.count() > 0 && !map.approach(t, &self.body) {
                issues.push(Issue::NoApproach);
            }
            if matches!(t.kind, access::Kind::Spawn)
                && !nets.is_empty()
                && nets.place(t.at).is_err()
            {
                issues.push(Issue::OffGraph);
            }
            if !issues.is_empty() {
                let [x, y, z] = t.at;
                line(t.at, [x, y + 2., z], [255, 50, 70, 255]);
                rows.push((
                    ObjRef {
                        group: t.object.0,
                        object: t.object.1,
                    },
                    issues,
                ));
            }
        }
        let route = self.b.map(|b| {
            let path = map.path(b, 0.30, 0.30, 0.30);
            if let Some(path) = &path {
                let lift = |[x, y, z]: V3| [x, y + 0.12, z];
                for pair in path.windows(2) {
                    line(lift(pair[0]), lift(pair[1]), [55, 230, 150, 255]);
                }
            }
            let nav = (!nets.is_empty()).then(|| nets.way(self.a, b).is_ok());
            (path.is_some(), nav)
        });
        let limited = map.limited
            || self
                .b
                .is_some_and(|p| (self.a[0] - p[0]).hypot(self.a[2] - p[2]) > self.radius)
            || self.targets.len() > access::MAX_TARGETS;
        Some(Report {
            rows,
            lines,
            count: map.count(),
            limited,
            failed,
            graphs: nets.counts().0,
            door_count: doors.count,
            uncertain,
            route,
        })
    }
}

impl Access {
    pub fn invalidate(&mut self) {
        self.job = None;
        self.report = None;
        self.status = None;
        self.revision += 1;
    }
    pub fn lines(&self) -> &[LineVertex] {
        self.report.as_ref().map_or(&[], |r| &r.lines)
    }
    fn start(&mut self, input: Check, ctx: egui::Context) {
        self.invalidate();
        let cancelled = Arc::new(AtomicBool::new(false));
        let stop = cancelled.clone();
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            if let Some(result) = input.run(&stop) {
                let _ = tx.send(result);
            }
            ctx.request_repaint();
        });
        self.job = Some(Job { rx, cancelled });
    }
    fn poll(&mut self) {
        let Some(job) = &self.job else { return };
        match job.rx.try_recv() {
            Ok(r) => self.report = Some(r),
            Err(TryRecvError::Disconnected) => self.status = Some("access.stopped"),
            Err(TryRecvError::Empty) => return,
        }
        self.job = None;
        self.revision += 1;
    }
    fn point(
        ui: &mut egui::Ui,
        name: &str,
        p: &mut Option<V3>,
        here: Option<V3>,
        selected: Option<V3>,
    ) -> bool {
        let old = *p;
        ui.push_id(name, |ui| {
            ui.horizontal_wrapped(|ui| {
                ui.strong(name);
                if ui
                    .add_enabled(here.is_some(), egui::Button::new(tr("access.here")))
                    .clicked()
                {
                    *p = here;
                }
                if ui
                    .add_enabled(selected.is_some(), egui::Button::new(tr("access.selected")))
                    .clicked()
                {
                    *p = selected;
                }
            });
            if let Some(point) = p {
                ui.horizontal_wrapped(|ui| {
                    for v in point {
                        ui.add(egui::DragValue::new(v).speed(0.1).max_decimals(2));
                    }
                });
            }
        });
        old != *p
    }

    fn result(&self, ui: &mut egui::Ui, level: &Level) -> Option<ObjRef> {
        if let Some(msg) = self.status {
            ui.label(tr(msg));
        }
        let report = self.report.as_ref()?;
        if report.count == 0 {
            ui.colored_label(ui.visuals().warn_fg_color, tr("access.bad_start"));
        }
        if report.limited || report.failed > 0 {
            ui.label(trf("access.partial", &[("n", &report.failed)]));
        }
        ui.label(trf(
            "access.total",
            &[
                ("cells", &report.count),
                ("graphs", &report.graphs),
                ("issues", &report.rows.len()),
            ],
        ));
        ui.small(trf("access.door_count", &[("n", &report.door_count)]));
        if let Some((found, nav)) = report.route {
            ui.strong(tr(
                if report.uncertain || (!found && (report.failed > 0 || report.limited)) {
                    if found {
                        "access.estimate"
                    } else {
                        "access.unknown"
                    }
                } else if found {
                    "access.way"
                } else {
                    "access.no_way"
                },
            ));
            ui.label(tr(match nav {
                Some(true) => "access.nav",
                Some(false) => "access.no_nav",
                None => "access.unknown_nav",
            }));
        }
        let mut go = None;
        for (r, issues) in &report.rows {
            let Some(o) = level
                .groups
                .get(r.group)
                .and_then(|g| g.objects.get(r.object))
            else {
                continue;
            };
            let title = format!(
                "{} #{}:{} {}",
                o.class_name.unwrap_or("?"),
                r.group,
                r.object,
                o.name
            );
            if ui.button(title).clicked() {
                go = Some(*r);
            }
            for i in issues {
                ui.label(text(i));
            }
        }
        go
    }
}

impl LevelView {
    pub(super) fn access_panel(&mut self, ui: &mut egui::Ui, ws: Option<&Workspace>) {
        let (Some(level), Some(input)) = (&self.level, &self.input) else {
            return;
        };
        ui.style_mut().wrap_mode = Some(egui::TextWrapMode::Wrap);
        ui.small(tr("access.hint"));
        let selected = self
            .filter
            .selected
            .and_then(|r| self.object_transform(r))
            .map(|m| [m[3][0], m[3][1], m[3][2]]);
        let ws = if self.side() == Side::Game { None } else { ws };
        let a = &mut self.access;
        a.poll();
        if !self.walk.is_ready() {
            if self.walk.building() {
                ui.spinner();
                ui.ctx().request_repaint();
            } else if ui.button(tr("access.prepare")).clicked() {
                self.walk
                    .prepare(level, &self.catalog, &input.parents, self.camera.eye);
            }
            if let Some(err) = self.walk.build_error() {
                ui.label(err);
            }
            self.walk.poll_build();
            return;
        }
        let Some(built) = self.walk.current() else {
            return;
        };
        let [x, y, z] = self.camera.eye;
        let here = built
            .world
            .below([x, y, z], 2000.)
            .map(|(d, _)| [x, y - d, z]);
        let changed = Access::point(ui, "A", &mut a.a, here, selected)
            | Access::point(ui, "B", &mut a.b, here, selected);
        let radius = a.radius.get_or_insert(16.);
        ui.spacing_mut().slider_width = (ui.available_width() - 66.).clamp(60., 220.);
        let caption = ui.label(tr("access.radius"));
        let changed = ui
            .add(egui::Slider::new(radius, 2.0..=access::MAX_RADIUS))
            .labelled_by(caption.id)
            .changed()
            || changed;
        let radius = *radius;
        let old = a.doors;
        ui.label(tr("access.doors"));
        ui.horizontal_wrapped(|ui| {
            for (state, key) in [
                (DoorState::Closed, "access.closed"),
                (DoorState::Initial, "access.initial"),
                (DoorState::Open, "access.open"),
            ] {
                ui.selectable_value(&mut a.doors, state, tr(key));
            }
        });
        if changed || old != a.doors {
            a.invalidate();
        }
        if a.job.is_some() {
            ui.spinner();
            if ui.button(tr("access.cancel")).clicked() {
                a.invalidate();
            }
            ui.ctx()
                .request_repaint_after(std::time::Duration::from_millis(100));
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(a.a.is_some(), egui::Button::new(tr("access.scan")))
                .clicked()
                && let Some(from) = a.a
            {
                if built.area.is_some_and(|area| {
                    (area.centre[0] - from[0]).hypot(area.centre[2] - from[2]) + radius
                        > area.radius
                }) {
                    a.status = Some("access.area");
                    return;
                }
                let targets = access::targets(level, from, radius);
                let mut streams = level.streams.clone();
                streams.extend(built.ground_streams.iter().copied());
                streams.sort_unstable();
                streams.dedup();
                let mut body = self.walk.body;
                body.step = body.step.min(0.3);
                a.start(
                    Check {
                        level: level.source.clone(),
                        streams,
                        ws: ws.map(Workspace::reader),
                        built,
                        body,
                        radius,
                        a: from,
                        b: a.b,
                        targets,
                        doors: a.doors,
                    },
                    ui.ctx().clone(),
                );
            }
            if ui.button(tr("access.clear")).clicked() {
                a.invalidate();
                a.a = None;
                a.b = None;
            }
        });
        if let Some(r) = a.result(ui, level) {
            self.walk.exit();
            self.show_collision = true;
            self.focus_on(r);
        }
    }
}

#[cfg(test)]
impl LevelView {
    /// Exercise the panel in isolation, as it appears inside a narrow dock.
    pub(crate) fn world_dock_for_test(
        &mut self,
        ui: &mut egui::Ui,
        ws: Option<&Workspace>,
        building: bool,
    ) {
        if building {
            self.building_panel(ui);
        } else {
            self.access_panel(ui, ws);
        }
    }

    pub(crate) fn access_points_for_test(&mut self, a: V3, b: V3) {
        self.access.a = Some(a);
        self.access.b = Some(b);
        self.access.radius = Some(18.);
        self.walk.radius = 0.;
    }

    pub(crate) fn access_doors_for_test(&self) -> Option<(usize, bool, Option<bool>)> {
        self.access.report.as_ref().map(|report| {
            (
                report.door_count,
                report.uncertain,
                report.route.and_then(|r| r.1),
            )
        })
    }

    pub(crate) fn access_result_for_test(&self) -> Option<(bool, usize, usize)> {
        self.access.report.as_ref().map(|report| {
            (
                report.route.is_some_and(|r| r.0),
                report.count,
                self.access.lines().len(),
            )
        })
    }
}
