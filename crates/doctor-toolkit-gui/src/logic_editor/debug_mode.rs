//! Debugging of a mission in the «Run» panel: how much of the logic the run
//! plays, what the goals wait for, a trace of the running game and what
//! differs from it ([`doctor_toolkit::logic_graph::run::coverage`], `why`,
//! `versus`).

use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{Receiver, TryRecvError, channel};
use std::time::{Duration, Instant};

use doctor_toolkit::live::record::{GameTrace, Recorder};
use doctor_toolkit::live::{Client, Endpoint};
use doctor_toolkit::logic_graph::run::coverage::Gap;
use doctor_toolkit::logic_graph::run::why::{self, Goal, GoalState, Hold, Outside, Wait};
use doctor_toolkit::logic_graph::run::{
    self, Actor, Coverage, Level, Run,
    versus::{self, DifferenceKind, Versus},
};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Color32, RichText};

use super::LogicEditor;
use super::scenario::{self, Quality};
use crate::node_graph::{Badge, Graph};

const PARTLY_COLOR: Color32 = doctor_toolkit_mods::WARN;
const SKIPPED_COLOR: Color32 = Color32::from_rgb(150, 150, 150);
const DIFFERS_COLOR: Color32 = doctor_toolkit_mods::BAD;

/// What the right half of the panel shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(super) enum Tab {
    #[default]
    State,
    Coverage,
    Goals,
    Game,
    Compare,
}

/// What a thread that talks to the game answers.
enum Answer {
    Messages(usize),
    Trace(Box<GameTrace>, Option<String>),
    Goals(Vec<Goal>),
    Failed(String),
}

#[derive(Default)]
pub(super) struct DebugTools {
    pub tab: Tab,
    pub report: Option<super::comparison::Report>,
    coverage: Option<Coverage>,
    /// Steps of the run the goals were asked at.
    goals_at: Option<u64>,
    goals: Vec<Goal>,
    /// The goals are of the running game, not of the run.
    goals_live: bool,
    texts: HashMap<u32, String>,
    seconds: f32,
    file: String,
    asked: Option<Receiver<Answer>>,
    stop: Arc<AtomicBool>,
    recording: bool,
    destination: Option<(PathBuf, Option<scenario::Context>)>,
    quality: Option<Quality>,
    link: String,
    versus: Option<Versus>,
    status: String,
}

/// What the user asked for in the panel.
pub(super) enum Asked {
    Select(usize),
    Compare,
    Record,
    LiveGoals,
}

impl DebugTools {
    /// The run began anew or its logic changed.
    pub fn reset(&mut self) {
        self.coverage = None;
        self.goals_at = None;
        self.versus = None;
        self.report = None;
        self.quality = None;
        self.link.clear();
        self.goals.clear();
        self.texts.clear();
        self.goals_live = false;
    }
}

/// Why the run leaves something out, in the language of the window.
pub(super) fn gap_text(g: &Gap) -> String {
    let (name, list) = g.parts();
    trf(&format!("logic_debug.gap_{name}"), &[("list", &list)])
}

fn hold_text(h: &Hold) -> String {
    let (name, args) = h.parts();
    let args: Vec<(&str, &dyn std::fmt::Display)> = args
        .iter()
        .map(|(k, v)| (*k, v as &dyn std::fmt::Display))
        .collect();
    trf(&format!("logic_debug.hold_{name}"), &args)
}

fn level_text(l: Level) -> &'static str {
    match l {
        Level::Modelled => tr("logic_debug.modelled"),
        Level::Partly => tr("logic_debug.partly"),
        Level::Skipped => tr("logic_debug.skipped"),
    }
}

/// The badge of an object the run does not play whole.
pub(super) fn level_badge(a: &Actor) -> Option<Badge> {
    let (text, color) = match a.level() {
        Level::Modelled => return None,
        Level::Partly => (tr("logic_debug.badge_partly"), PARTLY_COLOR),
        Level::Skipped => (tr("logic_debug.badge_skipped"), SKIPPED_COLOR),
    };
    let why: Vec<String> = a.gaps.iter().map(gap_text).collect();
    Some(Badge {
        text: text.into(),
        color,
        tooltip: format!("{}\n{}", level_text(a.level()), why.join("\n")),
    })
}

fn endpoint(root: &std::path::Path) -> Endpoint {
    // The same place the window itself was told to look at.
    let spec = std::env::var("DOCTOR_TOOLKIT_GUI_LIVE").unwrap_or_default();
    let (port, token) = spec.split_once(':').unwrap_or((spec.as_str(), ""));
    match port.trim().parse() {
        Ok(port) => Endpoint {
            port,
            token: token.trim().to_owned(),
        },
        Err(_) => Endpoint::of_game(root),
    }
}

fn connect(e: &Endpoint) -> Result<Client, String> {
    Client::connect(e, "doctor-toolkit editor", Duration::from_secs(20)).map_err(|e| e.to_string())
}

impl LogicEditor {
    /// The badges of the coverage and of what differs from the game.
    pub(super) fn debug_highlight(&self, shown: &mut Graph) {
        let (Some(r), Some(graph)) = (&self.runm.run, &self.graph) else {
            return;
        };
        let mut badges: HashMap<usize, Vec<Badge>> = HashMap::new();
        for a in r.actors() {
            if let (Some(b), Some(n)) = (level_badge(a), graph.node_of(a.location, a.object)) {
                badges.entry(n).or_default().push(b);
            }
        }
        if let Some(v) = &self.runm.debug.versus {
            let first = v.first.and_then(|i| v.differences.get(i));
            let mut by_actor: HashMap<usize, Vec<String>> = HashMap::new();
            for d in &v.differences {
                if let Some(a) = d.actor {
                    by_actor.entry(a).or_default().push(difference_text(d));
                }
            }
            for (i, texts) in by_actor {
                let Some(n) = r
                    .actors()
                    .get(i)
                    .and_then(|a| graph.node_of(a.location, a.object))
                else {
                    continue;
                };
                let is_first = first.is_some_and(|d| d.actor == Some(i));
                badges.entry(n).or_default().push(Badge {
                    text: if is_first {
                        tr("logic_debug.badge_first").into()
                    } else {
                        tr("logic_debug.badge_differs").into()
                    },
                    color: DIFFERS_COLOR,
                    tooltip: texts.into_iter().take(12).collect::<Vec<_>>().join("\n"),
                });
            }
        }
        for node in &mut shown.nodes {
            if let Some(b) = badges.remove(&(node.id.0 as usize)) {
                node.badges.extend(b);
            }
        }
    }

    /// Takes what a thread answered.
    pub(super) fn debug_poll(&mut self, ctx: &egui::Context, ws: Option<&Workspace>) {
        let mut trace = None;
        let d = &mut self.runm.debug;
        let Some(rx) = &d.asked else { return };
        loop {
            match rx.try_recv() {
                Ok(Answer::Messages(n)) => {
                    d.status = trf("logic_debug.recording", &[("n", &n)]);
                }
                Ok(Answer::Trace(t, broken)) => {
                    trace = Some(t);
                    d.status = broken.unwrap_or_default();
                    d.asked = None;
                    break;
                }
                Ok(Answer::Goals(g)) => {
                    d.goals = g;
                    d.goals_live = true;
                    d.status.clear();
                    d.asked = None;
                    break;
                }
                Ok(Answer::Failed(e)) => {
                    d.status = e;
                    d.asked = None;
                    break;
                }
                Err(TryRecvError::Empty) => {
                    ctx.request_repaint_after(Duration::from_millis(200));
                    return;
                }
                Err(TryRecvError::Disconnected) => {
                    d.asked = None;
                    break;
                }
            }
        }
        d.recording = false;
        if self.runm.debug.goals_live {
            self.name_goals(ws);
        }
        if let Some(mut t) = trace {
            let Some((path, context)) = self.runm.debug.destination.take() else {
                return;
            };
            let current = self.runm.lab.current.as_ref();
            let same = context
                .as_ref()
                .zip(current)
                .is_some_and(|(a, b)| a.same_graph(b));
            t.scope = context.as_ref().map(|c| c.scope.clone());
            if same && let Some(r) = &self.runm.run {
                for e in &mut t.events {
                    if e.name.is_none() {
                        e.name = r.message_name(e.hash).map(str::to_owned);
                    }
                }
            }
            let bytes = t.to_text();
            let quality = self
                .graph
                .as_ref()
                .filter(|_| same)
                .map(|g| Quality::count(&t, g));
            if let Err(e) = scenario::export(&path, bytes.as_bytes(), context.as_ref(), quality) {
                self.runm.debug.status = e;
            }
            if same {
                self.debug_compare(&t, ws);
                self.runm.debug.link =
                    scenario::linked(&path, bytes.as_bytes(), self.runm.lab.current.as_ref());
            } else {
                self.runm.debug.status = tr("logic_check.other").into();
            }
        }
    }

    /// Runs the logic along a trace; the run of the panel becomes that one.
    fn debug_compare(&mut self, trace: &GameTrace, ws: Option<&Workspace>) {
        let (Some(game), Some(index), Some(spec)) = (&self.game, &self.index, &self.spec) else {
            return;
        };
        match run::load(game, index, ws, spec) {
            Ok((input, errors)) => {
                let context = self.runm.lab.source.capture(&input, errors.len(), ws);
                self.runm.lab.begin(context, None);
                let (v, run) = versus::versus(input, trace);
                self.runm.set_run(run);
                self.runm.debug.quality = self.graph.as_ref().map(|g| Quality::count(trace, g));
                self.runm.debug.versus = Some(v);
                self.runm.debug.tab = Tab::Game;
                self.rebuild_shown_keep_positions();
            }
            Err(e) => self.runm.debug.status = e.to_string(),
        }
    }

    fn name_goals(&mut self, ws: Option<&Workspace>) {
        let (Some(game), Some(index)) = (&self.game, &self.index) else {
            return;
        };
        let d = &mut self.runm.debug;
        let ids: Vec<u32> = d
            .goals
            .iter()
            .filter_map(|g| g.text_id)
            .filter(|id| !d.texts.contains_key(id))
            .collect();
        if !ids.is_empty()
            && let Ok(found) = doctor_toolkit::mission::texts(game, index, ws, &ids)
        {
            d.texts.extend(found);
        }
        let texts = &d.texts;
        why::name_goals(&mut d.goals, &|id| texts.get(&id).cloned());
    }

    pub(super) fn debug_asked(&mut self, asked: Asked, ws: Option<&Workspace>) {
        match asked {
            Asked::Select(i) => self.run_select(i),
            Asked::Compare => {
                let path = PathBuf::from(self.runm.debug.file.trim());
                match std::fs::read_to_string(&path)
                    .map_err(|e| e.to_string())
                    .and_then(|text| {
                        GameTrace::parse(&text)
                            .map(|trace| (trace, text))
                            .map_err(|e| e.to_string())
                    }) {
                    Ok((t, text)) => {
                        self.runm.debug.status.clear();
                        self.debug_compare(&t, ws);
                        self.runm.debug.link = scenario::linked(
                            &path,
                            text.as_bytes(),
                            self.runm.lab.current.as_ref(),
                        );
                    }
                    Err(e) => self.runm.debug.status = e,
                }
            }
            Asked::Record => self.debug_record(ws),
            Asked::LiveGoals => self.debug_live_goals(ws),
        }
    }

    fn debug_record(&mut self, ws: Option<&Workspace>) {
        if self.runm.debug.recording {
            self.runm.debug.stop.store(true, Ordering::Relaxed);
            return;
        }
        let Some(game) = &self.game else { return };
        let endpoint = endpoint(game.root());
        if self.runm.debug.file.trim().is_empty() {
            self.runm.debug.file = self.trace_path();
        }
        let mut context = self.runm.lab.current.clone();
        if let Some(c) = &mut context
            && let Err(e) = self.runm.lab.source.identify(c, ws)
        {
            self.runm.debug.status = e;
            return;
        }
        let d = &mut self.runm.debug;
        let seconds = f64::from(d.seconds.clamp(1.0, 600.0));
        d.stop = Arc::new(AtomicBool::new(false));
        let stop = Arc::clone(&d.stop);
        let (tx, rx) = channel();
        d.asked = Some(rx);
        d.recording = true;
        d.destination = Some((PathBuf::from(d.file.trim()), context));
        d.status = tr("logic_debug.connecting").to_owned();
        std::thread::spawn(move || {
            let mut client = match connect(&endpoint) {
                Ok(c) => c,
                Err(e) => return drop(tx.send(Answer::Failed(e))),
            };
            if !client.has_journal() {
                let e = tr("logic_debug.old_module").to_owned();
                return drop(tx.send(Answer::Failed(e)));
            }
            let mut recorder = Recorder::new();
            let end = Instant::now() + Duration::from_secs_f64(seconds);
            let mut broken = None;
            while Instant::now() < end && !stop.load(Ordering::Relaxed) {
                if let Err(e) = recorder.poll(&mut client) {
                    broken = Some(e.to_string());
                    break;
                }
                if tx
                    .send(Answer::Messages(recorder.trace().events.len()))
                    .is_err()
                {
                    return;
                }
                std::thread::sleep(Duration::from_millis(100));
            }
            let trace = recorder.finish();
            let _ = tx.send(match broken {
                Some(e) if trace.events.is_empty() => Answer::Failed(e),
                broken => Answer::Trace(Box::new(trace), broken),
            });
        });
    }

    fn trace_path(&self) -> String {
        self.workspace_dir
            .as_ref()
            .map(|dir| {
                dir.join("logic_traces")
                    .join(format!("{}.json", super::file_key(&self.scope_text)))
                    .display()
                    .to_string()
            })
            .unwrap_or_default()
    }

    fn debug_live_goals(&mut self, ws: Option<&Workspace>) {
        let (Some(game), Some(index), Some(spec)) = (&self.game, &self.index, &self.spec) else {
            return;
        };
        let input = match run::load(game, index, ws, spec) {
            Ok((input, _)) => input,
            Err(e) => {
                self.runm.debug.status = e.to_string();
                return;
            }
        };
        let endpoint = endpoint(game.root());
        let (tx, rx) = channel();
        let d = &mut self.runm.debug;
        d.asked = Some(rx);
        d.status = tr("logic_debug.connecting").to_owned();
        std::thread::spawn(move || {
            let answer = connect(&endpoint).and_then(|mut client| {
                run::state::of_game(input, &mut client)
                    .map(|run| why::why(&run, None))
                    .map_err(|e| e.to_string())
            });
            let _ = tx.send(match answer {
                Ok(goals) => Answer::Goals(goals),
                Err(e) => Answer::Failed(e),
            });
        });
    }

    /// Goals of the run as it stands now.
    pub(super) fn debug_prepare(&mut self, ws: Option<&Workspace>) {
        let Some(r) = &self.runm.run else { return };
        let d = &mut self.runm.debug;
        if d.seconds < 1.0 {
            d.seconds = 30.0;
        }
        match d.tab {
            Tab::Coverage if d.coverage.is_none() => d.coverage = Some(Coverage::of(r)),
            Tab::Goals if !d.goals_live && d.goals_at != Some(r.steps()) => {
                d.goals_at = Some(r.steps());
                d.goals = why::why(r, None);
                self.name_goals(ws);
            }
            Tab::Game if d.file.is_empty() => {
                let path = self.trace_path();
                self.runm.debug.file = path;
            }
            _ => {}
        }
    }
}

/// The row of tabs of the right half.
pub(super) fn tabs(ui: &mut egui::Ui, d: &mut DebugTools) {
    ui.horizontal_wrapped(|ui| {
        for (tab, key) in [
            (Tab::State, "logic_debug.tab_state"),
            (Tab::Coverage, "logic_debug.tab_coverage"),
            (Tab::Goals, "logic_debug.tab_goals"),
            (Tab::Game, "logic_debug.tab_game"),
            (Tab::Compare, "logic_check.tab"),
        ] {
            ui.selectable_value(&mut d.tab, tab, tr(key))
                .on_hover_text(tr(&format!("{key}_hint")));
        }
    });
}

/// The body of a tab other than the state of the run.
pub(super) fn body(ui: &mut egui::Ui, d: &mut DebugTools, r: &Run) -> Option<Asked> {
    match d.tab {
        Tab::State => None,
        Tab::Coverage => coverage(ui, d, r),
        Tab::Goals => goals(ui, d),
        Tab::Game => game(ui, d),
        Tab::Compare => {
            if let Some(report) = &d.report {
                report.ui(ui, r)
            } else {
                ui.small(tr("logic_check.tab_hint"));
                None
            }
        }
    }
}

fn coverage(ui: &mut egui::Ui, d: &DebugTools, r: &Run) -> Option<Asked> {
    let c = d.coverage.as_ref()?;
    let mut asked = None;
    ui.label(RichText::new(trf("logic_debug.covers", &[("percent", &c.percent)])).strong())
        .on_hover_text(tr("logic_debug.covers_hint"));
    ui.label(trf(
        "logic_debug.covers_counts",
        &[
            ("modelled", &c.modelled),
            ("partly", &c.partly),
            ("skipped", &c.skipped_senders),
            ("silent", &c.skipped_silent),
        ],
    ));
    egui::ScrollArea::vertical()
        .id_salt("run-coverage")
        .auto_shrink(false)
        .show(ui, |ui| {
            if !c.lost.is_empty() {
                ui.label(RichText::new(tr("logic_debug.lost")).strong())
                    .on_hover_text(tr("logic_debug.lost_hint"));
                for l in &c.lost {
                    let from = l.from.first().and_then(|&i| r.actors().get(i));
                    let text = format!(
                        "{} · {}",
                        l.message,
                        from.map(Actor::label).unwrap_or_default()
                    );
                    if ui
                        .selectable_label(false, RichText::new(text).small())
                        .clicked()
                        && let Some(&i) = l.from.first()
                    {
                        asked = Some(Asked::Select(i));
                    }
                }
                ui.separator();
            }
            for row in c.classes.iter().filter(|c| c.level != Level::Modelled) {
                let color = match row.level {
                    Level::Partly => PARTLY_COLOR,
                    _ => SKIPPED_COLOR,
                };
                ui.label(
                    RichText::new(format!(
                        "{} × {} · {}",
                        row.class,
                        row.objects,
                        level_text(row.level)
                    ))
                    .color(color)
                    .small(),
                );
                for g in &row.gaps {
                    ui.label(RichText::new(format!("    {}", gap_text(g))).small());
                }
            }
        });
    asked
}

fn goals(ui: &mut egui::Ui, d: &mut DebugTools) -> Option<Asked> {
    let mut asked = None;
    ui.horizontal_wrapped(|ui| {
        if ui
            .selectable_label(!d.goals_live, tr("logic_debug.of_run"))
            .clicked()
        {
            d.goals_live = false;
            d.goals_at = None;
        }
        if ui
            .add_enabled(
                d.asked.is_none(),
                egui::Button::selectable(d.goals_live, tr("logic_debug.of_game")),
            )
            .on_hover_text(tr("logic_debug.of_game_hint"))
            .clicked()
        {
            asked = Some(Asked::LiveGoals);
        }
        if !d.status.is_empty() {
            ui.label(RichText::new(&d.status).small());
        }
    });
    egui::ScrollArea::vertical()
        .id_salt("run-goals")
        .auto_shrink(false)
        .show(ui, |ui| {
            if d.goals.is_empty() {
                ui.label(tr("logic_debug.no_goals"));
            }
            for (n, g) in d.goals.iter().enumerate() {
                let title = g
                    .text
                    .as_ref()
                    .map_or_else(|| g.label.clone(), |t| format!("«{t}»"));
                let never = g.wait.as_ref().is_some_and(|w| !w.possible);
                let state = tr(&format!("logic_debug.goal_{}", g.state.name()));
                let mut head = RichText::new(format!("{title}: {state}")).strong();
                if never {
                    head = head.color(ui.visuals().error_fg_color);
                }
                egui::CollapsingHeader::new(head)
                    .id_salt(("goal", n))
                    .default_open(matches!(g.state, GoalState::Shown | GoalState::Checkpoint))
                    .show(ui, |ui| {
                        if never {
                            ui.colored_label(ui.visuals().error_fg_color, tr("logic_debug.never"));
                        }
                        if let Some(i) = g.actor
                            && ui.small_button(tr("logic_debug.show")).clicked()
                        {
                            asked = Some(Asked::Select(i));
                        }
                        if let Some(w) = &g.wait {
                            wait(ui, w, &mut asked);
                        }
                    });
            }
        });
    asked
}

fn wait(ui: &mut egui::Ui, w: &Wait, asked: &mut Option<Asked>) {
    let mut text = trf("logic_debug.waits_for", &[("message", &w.message)]);
    if let Some(d) = w.due {
        text += &trf("logic_debug.due", &[("s", &format!("{d:.1}"))]);
    }
    if w.sent > 0 {
        text += &trf("logic_debug.sent_before", &[("n", &w.sent)]);
    }
    match w.outside {
        Some(Outside::Engine) => text += tr("logic_debug.from_engine"),
        Some(Outside::Nobody) => text += tr("logic_debug.from_nobody"),
        None => {}
    }
    ui.label(RichText::new(text).small());
    if w.senders.is_empty() {
        return;
    }
    ui.indent(ui.next_auto_id(), |ui| {
        for s in &w.senders {
            let holds: Vec<String> = s.holds.iter().map(hold_text).collect();
            let mut text = RichText::new(format!("{}: {}", s.label, holds.join("; "))).small();
            if !s.holds.iter().all(Hold::possible) {
                text = text.color(ui.visuals().error_fg_color);
            }
            if ui
                .add(egui::Label::new(text).sense(egui::Sense::click()))
                .clicked()
            {
                *asked = Some(Asked::Select(s.actor));
            }
            for w in &s.waits {
                ui.indent(ui.next_auto_id(), |ui| wait(ui, w, asked));
            }
        }
    });
}

fn difference_text(d: &versus::Difference) -> String {
    let object = d.object.clone().unwrap_or_default();
    let key = match d.kind {
        DifferenceKind::OnlyRun => "logic_debug.only_run",
        DifferenceKind::OnlyGame => "logic_debug.only_game",
        DifferenceKind::HeardInRun => "logic_debug.heard_run",
        DifferenceKind::HeardInGame => "logic_debug.heard_game",
        DifferenceKind::Variable => "logic_debug.variable_differs",
    };
    let (run, game) = d.values.unwrap_or_default();
    let mut t = trf(
        key,
        &[
            ("what", &d.what),
            ("object", &object),
            ("run", &run),
            ("game", &game),
        ],
    );
    if d.unsure {
        t += tr("logic_debug.unsure");
    }
    format!("{:.3}  {t}", d.time)
}

fn game(ui: &mut egui::Ui, d: &mut DebugTools) -> Option<Asked> {
    let mut asked = None;
    ui.horizontal_wrapped(|ui| {
        ui.add(
            doctor_toolkit_mods::theme::line_edit(&mut d.file)
                .desired_width(260.0)
                .hint_text("trace.json"),
        );
        if ui
            .add_enabled(d.asked.is_none(), egui::Button::new(tr("logic_debug.open")))
            .on_hover_text(tr("logic_debug.open_hint"))
            .clicked()
        {
            asked = Some(Asked::Compare);
        }
        ui.separator();
        ui.add_enabled(
            !d.recording,
            egui::DragValue::new(&mut d.seconds)
                .range(1.0..=600.0)
                .suffix(" s"),
        );
        let text = if d.recording {
            tr("logic_debug.stop")
        } else {
            tr("logic_debug.record")
        };
        if ui
            .add_enabled(d.recording || d.asked.is_none(), egui::Button::new(text))
            .on_hover_text(tr("logic_debug.record_hint"))
            .clicked()
        {
            asked = Some(Asked::Record);
        }
    });
    if !d.status.is_empty() {
        ui.label(RichText::new(&d.status).small());
    }
    let Some(v) = &d.versus else {
        ui.label(RichText::new(tr("logic_debug.game_empty")).small());
        return asked;
    };
    ui.label(trf(
        "logic_debug.agree",
        &[
            ("matched", &v.matched),
            ("variables", &v.variables),
            ("differ", &v.differences.len()),
            ("noise", &v.noise),
        ],
    ));
    egui::ScrollArea::vertical()
        .id_salt("run-versus")
        .auto_shrink(false)
        .show(ui, |ui| {
            ui.small(&d.link);
            if let Some(quality) = d.quality {
                ui.small(quality.label());
            }
            if v.own().count() == 0
                && v.dropped == 0
                && v.folded.is_empty()
                && !v.differences.iter().any(|d| d.unsure)
            {
                ui.label(RichText::new(tr("logic_debug.same")).strong());
            }
            if v.dropped > 0 && d.quality.is_none() {
                ui.label(RichText::new(trf("logic_debug.dropped", &[("n", &v.dropped)])).small());
            }
            for (n, x) in v.differences.iter().enumerate() {
                let mut text = RichText::new(difference_text(x)).small();
                if v.first == Some(n) {
                    text = text.strong().color(ui.visuals().error_fg_color);
                } else if x.follows || x.unsure {
                    text = text.weak();
                }
                let shown = ui.add(egui::Label::new(text).sense(egui::Sense::click()));
                if x.follows {
                    shown.clone().on_hover_text(tr("logic_debug.follows"));
                }
                if shown.clicked()
                    && let Some(i) = x.actor
                {
                    asked = Some(Asked::Select(i));
                }
            }
            egui::CollapsingHeader::new(trf("logic_debug.given", &[("n", &v.given.len())]))
                .id_salt("run-given")
                .show(ui, |ui| {
                    for g in &v.given {
                        let origin = tr(&format!("logic_debug.origin_{}", g.origin.name()));
                        let from = g
                            .from
                            .as_ref()
                            .map(|f| format!(" ({f})"))
                            .unwrap_or_default();
                        ui.label(
                            RichText::new(format!("{:.3}  {} · {origin}{from}", g.time, g.message))
                                .small(),
                        );
                    }
                });
            for e in &v.lua_errors {
                ui.label(RichText::new(e).small().color(ui.visuals().error_fg_color));
            }
        });
    asked
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The keys made from names of the core are in the table of texts.
    #[test]
    fn every_reason_has_a_text() {
        let has = |key: String| {
            let text = tr(&key);
            assert_ne!(text, key, "no text for {key}");
        };
        for n in Gap::NAMES {
            has(format!("logic_debug.gap_{n}"));
        }
        for n in Hold::NAMES {
            has(format!("logic_debug.hold_{n}"));
        }
        for s in GoalState::ALL {
            has(format!("logic_debug.goal_{}", s.name()));
        }
        for o in [
            "engine", "link", "outside", "skipped", "volume", "script", "unknown",
        ] {
            has(format!("logic_debug.origin_{o}"));
        }
        for t in ["state", "coverage", "goals", "game"] {
            has(format!("logic_debug.tab_{t}"));
            has(format!("logic_debug.tab_{t}_hint"));
        }
    }
}
