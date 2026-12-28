//! The visual script editor: a graph of nodes ([`doctor_toolkit::script`])
//! drawn with the node-graph widget, compiled to Lua on every edit.
//!
//! Left: the node palette. Centre: the graph (right click adds nodes, wires
//! join typed pins, errors show as badges on the nodes). Right: the selected
//! node's settings and input values, and the script's start settings.
//! Bottom: diagnostics, the generated Lua and a dry run against the mock
//! game. The editor never touches the game or the workspace itself: Deploy
//! and Remove are returned as [`ScriptAction`]s for the app to record.

use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};

use doctor_toolkit::script::graph::{Link, Node, PinRef, PinType, ScriptGraph, Variable};
use doctor_toolkit::script::library::{self, Category, ParamKind};
use doctor_toolkit::script::sim::SimEvent;
use doctor_toolkit::script::trial::{self, TrialEntry, TrialSource};
use doctor_toolkit::script::{Compiled, Severity, compile};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::{Color32, Pos2, RichText};
use serde_json::Value as Json;

use crate::node_graph::{
    self as ng, Badge, ContextTarget, GraphEvent, GraphView, NodeId, PinAddr, Wire, WireStyle,
};

/// What the app should do for the editor.
pub enum ScriptAction {
    /// Put the compiled script into the level stream `stream`.
    Deploy {
        stream: String,
        graph: Box<ScriptGraph>,
        chunk: Vec<u8>,
    },
    /// Take the script out of `stream`.
    Remove { stream: String, name: String },
}

/// A command of the "File ▾" menu.
#[derive(Clone, Copy, PartialEq, Eq)]
enum FileCmd {
    New,
    Open,
    Save,
    SaveAs,
}

/// The keys of the editor, for its "?" (stage 56).
pub const KEYS: &[(&str, &str)] = &[
    ("F / Home", "keys.frame"),
    ("Delete", "keys.delete"),
    ("Ctrl+D", "keys.duplicate"),
    ("Ctrl+A", "keys.select_all"),
    ("Ctrl+C / Ctrl+V", "keys.copy_paste"),
    ("Ctrl+Z / Ctrl+Y", "keys.script_undo"),
    ("RMB", "keys.add_node"),
];

/// One continuous edit: typing into a field or dragging a value.
#[derive(Debug, Clone, PartialEq)]
struct Gesture {
    /// What is edited: a node, the settings.
    place: String,
    focused: Option<egui::Id>,
    /// When the button that is still down was pressed.
    pressed: Option<f64>,
}

impl Gesture {
    fn of(ctx: &egui::Context, place: String) -> Self {
        Self {
            place,
            focused: ctx.memory(|m| m.focused()),
            pressed: ctx.input(|i| i.pointer.press_start_time()),
        }
    }

    /// Whether this edit goes on with the one before.
    fn continues(&self, last: &Self) -> bool {
        self == last && (self.focused.is_some() || self.pressed.is_some())
    }
}

/// See [`ScriptEditor::pins_text`].
struct PinsText {
    node: u32,
    param: &'static str,
    text: String,
}

/// Tabs of the bottom panel.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Bottom {
    Problems,
    Lua,
    Run,
    /// The script's journal in the running game (stage 35).
    Game,
}

pub struct ScriptEditor {
    // File-independent baseline for undo and crash recovery.
    recorded: ScriptGraph,
    pub open: bool,
    graph: ScriptGraph,
    /// File the graph was opened from or saved to.
    pub path: Option<PathBuf>,
    view: GraphView,
    shown: ng::Graph,
    /// Index of `graph.links` for every wire of `shown`.
    wire_links: Vec<usize>,
    compiled: Compiled,
    selected: Option<u32>,
    filter: String,
    bottom: Bottom,
    /// Level stream to deploy to.
    pub stream: String,
    steps: String,
    run_log: Vec<String>,
    clipboard: Vec<Node>,
    clipboard_links: Vec<Link>,
    undo: Vec<ScriptGraph>,
    redo: Vec<ScriptGraph>,
    /// The field or drag the last step of `undo` belongs to: the next edits
    /// of it join the step.
    gesture: Option<Gesture>,
    /// The text of a list of pins while it is typed (`name:type` lines); it
    /// becomes the list when the field loses the focus.
    pins_text: Option<PinsText>,
    /// New or Open waits for the answer about the edits not saved.
    ask: Option<FileCmd>,
    pub status: String,
    dirty: bool,
    /// The script in the running game: nodes that fired, errors, breakpoints.
    pub live: crate::script_live::ScriptLive,
}

impl Default for ScriptEditor {
    fn default() -> Self {
        Self::new(starter())
    }
}

/// A new script: On start → File probe.
fn starter() -> ScriptGraph {
    let mut g = ScriptGraph::new("my_script");
    let a = g.add(Node::new(0, "event.load", [0.0, 0.0]));
    let b = g.add(Node::new(0, "debug.probe", [260.0, 0.0]).input("tag", "my_script_started"));
    g.connect((a, "then"), (b, "exec"));
    g
}

/// Number of a pin type for the widget (same number ⇔ wires may join).
fn pin_ty(t: PinType) -> u32 {
    match t {
        PinType::Any => ng::ANY,
        other => PinType::DATA
            .iter()
            .position(|d| *d == other)
            .map_or(100, |i| i as u32 + 1),
    }
}

fn pin_color(t: PinType) -> Color32 {
    match t {
        PinType::Exec => Color32::from_gray(235),
        PinType::Number => Color32::from_rgb(120, 200, 120),
        PinType::Bool => Color32::from_rgb(220, 90, 90),
        PinType::String => Color32::from_rgb(230, 120, 220),
        PinType::Position => Color32::from_rgb(240, 200, 80),
        PinType::Group => Color32::from_rgb(90, 200, 230),
        PinType::Any => Color32::from_gray(150),
    }
}

fn header_color(c: Category) -> Color32 {
    match c {
        Category::Event => Color32::from_rgb(140, 40, 40),
        Category::Flow => Color32::from_rgb(70, 70, 80),
        Category::Value | Category::Math | Category::Logic | Category::Text => {
            Color32::from_rgb(50, 90, 60)
        }
        Category::Variable => Color32::from_rgb(60, 80, 120),
        Category::Game | Category::Group => Color32::from_rgb(100, 80, 40),
        Category::Message | Category::Timer => Color32::from_rgb(40, 90, 110),
        Category::Audio => Color32::from_rgb(90, 60, 110),
        Category::Lua | Category::Debug | Category::Comment => Color32::from_rgb(80, 80, 80),
    }
}

fn json_text(v: &Json) -> String {
    match v {
        Json::String(s) => s.clone(),
        Json::Null => String::new(),
        other => other.to_string(),
    }
}

impl ScriptEditor {
    pub fn new(graph: ScriptGraph) -> Self {
        let compiled = compile(&graph);
        let mut e = Self {
            open: false,
            recorded: graph.clone(),
            graph,
            path: None,
            view: GraphView::default(),
            shown: ng::Graph::default(),
            wire_links: Vec::new(),
            compiled,
            selected: None,
            filter: String::new(),
            bottom: Bottom::Problems,
            stream: "gf2/globals_global".into(),
            steps: "wait:1".into(),
            run_log: Vec::new(),
            clipboard: Vec::new(),
            clipboard_links: Vec::new(),
            undo: Vec::new(),
            redo: Vec::new(),
            gesture: None,
            pins_text: None,
            ask: None,
            status: String::new(),
            dirty: false,
            live: crate::script_live::ScriptLive::default(),
        };
        e.rebuild();
        e.view.frame_all();
        e
    }

    /// Opens a graph (replacing the current one, saved or not). The
    /// clipboard stays: nodes are copied from script to script.
    pub fn load(&mut self, graph: ScriptGraph, path: Option<PathBuf>) {
        let old = std::mem::replace(self, Self::new(graph));
        self.stream = old.stream;
        self.steps = old.steps;
        self.clipboard = old.clipboard;
        self.clipboard_links = old.clipboard_links;
        self.path = path;
        self.open = true;
    }

    pub fn discard_draft(&mut self) {
        self.load(self.recorded.clone(), self.path.clone());
    }

    pub fn recovery_edit(&self) -> Option<crate::views::RecoveryEdit> {
        self.has_unsaved_edits()
            .then(|| crate::views::RecoveryEdit::Graph {
                recorded: self.recorded.to_json(),
                source: self.graph.to_json(),
                pins: self
                    .pins_text
                    .as_ref()
                    .map(|p| (p.node, p.param.into(), p.text.clone())),
            })
    }

    /// The journal never supplies a filesystem path. A recovered graph
    /// starts untitled. Only a file opened by the user may be compared.
    pub fn recovery_target(
        &self,
        edit: &crate::views::RecoveryEdit,
    ) -> Option<(String, Option<Self>)> {
        let crate::views::RecoveryEdit::Graph {
            recorded,
            source,
            pins,
        } = edit
        else {
            return None;
        };
        let base = ScriptGraph::from_json(recorded).ok()?;
        let graph = ScriptGraph::from_json(source).ok()?;
        if self.has_unsaved_edits() {
            return Some((self.graph.to_json(), None));
        }
        if let Some(path) = &self.path {
            let file = std::fs::File::open(path).ok()?;
            use std::io::Read;
            let mut raw = String::new();
            file.take(16 * 1024 * 1024 + 1)
                .read_to_string(&mut raw)
                .ok()?;
            let current = ScriptGraph::from_json(&raw).ok()?.to_json();
            if current != *recorded || self.recorded.to_json() != *recorded {
                return Some((current, None));
            }
        } else if self.open && self.recorded.to_json() != *recorded {
            return Some((self.recorded.to_json(), None));
        }
        let mut recovered = Self::new(graph);
        if let Some((node, name, text)) = pins {
            let def = library::get(&recovered.graph.node(*node)?.kind)?;
            let p = def
                .params
                .iter()
                .find(|p| p.name == name && p.kind == ParamKind::Pins)?;
            recovered.pins_text = Some(PinsText {
                node: *node,
                param: p.name,
                text: text.clone(),
            });
            recovered.selected = Some(*node);
        }
        recovered.recorded = base.clone();
        recovered.undo.push(base);
        recovered.dirty = true;
        recovered.open = true;
        Some((recorded.clone(), Some(recovered)))
    }

    pub fn graph(&self) -> &ScriptGraph {
        &self.graph
    }

    /// Shows the script's journal in the game (the bottom panel).
    pub fn show_game_journal(&mut self) {
        self.bottom = Bottom::Game;
    }

    /// Prints and Lua errors of the running game (stage 35).
    pub fn live_feed(&mut self, events: &[doctor_toolkit::live::proto::Event]) {
        self.live.feed(&self.graph, &self.compiled, events);
    }

    /// Whether the graph has edits its file does not.
    pub fn has_unsaved_edits(&self) -> bool {
        self.dirty || self.pins_text.is_some()
    }

    /// Saves the script to its file; asks for one when it has none. Returns
    /// whether it is saved: `false` when the user did not choose a file or
    /// it cannot be written (`status` says why, the file stays as it was).
    pub fn save(&mut self) -> bool {
        self.save_as(self.path.clone())
    }

    /// [`Self::save`] into `path`, or into a file the user chooses.
    fn save_as(&mut self, path: Option<PathBuf>) -> bool {
        let path = path.or_else(|| {
            rfd::FileDialog::new()
                .add_filter(tr("script.graph_filter"), &["json"])
                .set_file_name(format!("{}.json", self.graph.name))
                .save_file()
        });
        path.is_some_and(|p| self.save_to(p))
    }

    fn save_to(&mut self, path: PathBuf) -> bool {
        self.commit_pins();
        match write_file(&path, self.graph.to_json().as_bytes()) {
            Ok(()) => {
                self.status = trf("script.saved", &[("path", &path.display())]);
                self.path = Some(path);
                self.recorded = self.graph.clone();
                self.dirty = false;
                true
            }
            Err(e) => {
                self.status = trf(
                    "script.not_saved",
                    &[("path", &path.display()), ("error", &e)],
                );
                false
            }
        }
    }

    /// Records the graph before an edit (undo) and recompiles after it.
    fn edit(&mut self, f: impl FnOnce(&mut ScriptGraph)) {
        self.edit_in(None, f);
    }

    /// [`Self::edit`]; an edit that goes on with the gesture of the last one
    /// joins its undo step.
    fn edit_in(&mut self, gesture: Option<Gesture>, f: impl FnOnce(&mut ScriptGraph)) {
        let before = self.graph.clone();
        f(&mut self.graph);
        if self.graph != before {
            let joins = match (&gesture, &self.gesture) {
                (Some(new), Some(last)) => new.continues(last) && !self.undo.is_empty(),
                _ => false,
            };
            self.gesture = gesture;
            if !joins {
                self.undo.push(before);
            }
            if self.undo.len() > 200 {
                self.undo.remove(0);
            }
            self.redo.clear();
            self.dirty = true;
            self.changed();
        }
    }

    fn changed(&mut self) {
        self.compiled = compile(&self.graph);
        self.rebuild();
    }

    pub fn undo(&mut self) {
        self.commit_pins();
        self.gesture = None;
        if let Some(g) = self.undo.pop() {
            self.redo.push(std::mem::replace(&mut self.graph, g));
            self.dirty = true;
            self.changed();
        }
    }

    pub fn redo(&mut self) {
        self.commit_pins();
        self.gesture = None;
        if let Some(g) = self.redo.pop() {
            self.undo.push(std::mem::replace(&mut self.graph, g));
            self.dirty = true;
            self.changed();
        }
    }

    /// Makes the list of pins of the text typed into its field.
    fn commit_pins(&mut self) {
        let Some(p) = self.pins_text.take() else {
            return;
        };
        let list = parse_pins(&p.text);
        self.edit(|g| {
            let Some(n) = g.node_mut(p.node) else { return };
            let current = library::get(&n.kind).map(|def| library::param(n, def, p.param));
            if current.as_ref().map(pins_as_text) != Some(pins_as_text(&list)) {
                n.params.insert(p.param.into(), list);
            }
        });
    }

    /// The widget's graph from the script graph.
    fn rebuild(&mut self) {
        let mut shown = ng::Graph::default();
        let mut pins: HashMap<u32, (Vec<library::Pin>, Vec<library::Pin>)> = HashMap::new();
        for n in &self.graph.nodes {
            let Some(def) = library::get(&n.kind) else {
                let mut node = ng::Node::new(NodeId(u64::from(n.id)), format!("? {}", n.kind));
                node.pos = Pos2::new(n.pos[0], n.pos[1]);
                node.header_color = Color32::DARK_RED;
                shown.nodes.push(node);
                continue;
            };
            if def.category == Category::Comment {
                let w = n.param_f64("width").unwrap_or(300.0) as f32;
                let h = n.param_f64("height").unwrap_or(120.0) as f32;
                shown.comments.push(ng::Comment {
                    id: u64::from(n.id),
                    rect: egui::Rect::from_min_size(
                        Pos2::new(n.pos[0], n.pos[1]),
                        egui::vec2(w, h),
                    ),
                    text: n.param_str("text").unwrap_or_default().to_owned(),
                    color: Color32::from_rgba_unmultiplied(90, 110, 150, 60),
                });
                continue;
            }
            let (ins, outs) = library::pins(&self.graph, n).unwrap_or_default();
            let mut node = ng::Node::new(NodeId(u64::from(n.id)), def.title);
            node.pos = Pos2::new(n.pos[0], n.pos[1]);
            node.header_color = header_color(def.category);
            node.subtitle = format!("#{} {}", n.id, def.kind);
            for p in def.params {
                if matches!(p.kind, ParamKind::Pins | ParamKind::Code) {
                    continue;
                }
                let v = library::param(n, def, p.name);
                let text = json_text(&v);
                if !text.is_empty() {
                    node.lines.push(format!("{}: {text}", p.label));
                }
            }
            if !def.verified {
                node.badges.push(Badge {
                    text: "?".into(),
                    color: Color32::from_rgb(150, 150, 150),
                    tooltip: tr("script.unverified").to_owned(),
                });
            }
            for p in &ins {
                let linked = self
                    .graph
                    .links
                    .iter()
                    .any(|l| l.to.0 == n.id && l.to.1 == p.name);
                let mut pin = ng::Pin::new(p.label.clone(), pin_ty(p.ty)).color(pin_color(p.ty));
                if p.ty != PinType::Exec {
                    let value = n.inputs.get(&p.name).map(json_text);
                    pin.set = value.is_some();
                    let label = match &value {
                        Some(v) if !linked => format!("{} = {v}", p.label),
                        _ => p.label.clone(),
                    };
                    pin.label = label;
                    pin = pin.tooltip(format!("{} ({})", p.name, p.ty.name()));
                }
                node.inputs.push(pin);
            }
            for p in &outs {
                node.outputs.push(
                    ng::Pin::new(p.label.clone(), pin_ty(p.ty))
                        .color(pin_color(p.ty))
                        .tooltip(format!("{} ({})", p.name, p.ty.name())),
                );
            }
            for d in self.compiled.for_node(n.id) {
                let (text, color) = match d.severity {
                    Severity::Error => ("!", Color32::from_rgb(230, 60, 60)),
                    Severity::Warning => ("!", Color32::from_rgb(230, 180, 60)),
                };
                node.badges.push(Badge {
                    text: text.into(),
                    color,
                    tooltip: d.message.clone(),
                });
            }
            pins.insert(n.id, (ins, outs));
            shown.nodes.push(node);
        }
        let mut wire_links = Vec::new();
        for (i, l) in self.graph.links.iter().enumerate() {
            let (Some((_, outs)), Some((ins, _))) = (pins.get(&l.from.0), pins.get(&l.to.0)) else {
                continue;
            };
            let (Some(a), Some(b)) = (
                outs.iter().position(|p| p.name == l.from.1),
                ins.iter().position(|p| p.name == l.to.1),
            ) else {
                continue;
            };
            let ty = outs[a].ty;
            let mut w = Wire::new(
                (NodeId(u64::from(l.from.0)), a),
                (NodeId(u64::from(l.to.0)), b),
            );
            w.color = pin_color(ty);
            if ty == PinType::Exec {
                w.style = WireStyle::Solid;
            }
            shown.wires.push(w);
            wire_links.push(i);
        }
        self.shown = shown;
        self.wire_links = wire_links;
    }

    /// Places the nodes in layers along the wires (the logic graph's layout).
    fn auto_layout(&mut self) {
        let pos = ng::layered(&self.shown, None, &ng::LayoutOptions::default());
        self.edit(|g| {
            for n in &mut g.nodes {
                if let Some(p) = pos.get(&NodeId(u64::from(n.id))) {
                    n.pos = [p.x, p.y];
                }
            }
        });
        self.view.frame_all();
    }

    fn pin_name(&self, addr: PinAddr) -> Option<(u32, String, PinType)> {
        let id = u32::try_from(addr.node.0).ok()?;
        let n = self.graph.node(id)?;
        let (ins, outs) = library::pins(&self.graph, n)?;
        let p = if addr.output { outs } else { ins }
            .into_iter()
            .nth(addr.pin)?;
        Some((id, p.name, p.ty))
    }

    fn add_node(&mut self, kind: &str, at: Pos2) {
        let mut node = Node::new(0, kind, [at.x, at.y]);
        if let Some(def) = library::get(kind) {
            for p in def.params {
                if let Ok(v) = serde_json::from_str::<Json>(p.default) {
                    node.params.insert(p.name.to_owned(), v);
                }
            }
        }
        let mut id = 0;
        self.edit(|g| id = g.add(node));
        self.selected = Some(id);
        self.view.set_selection([NodeId(u64::from(id))]);
    }

    fn on_event(&mut self, event: GraphEvent) {
        match event {
            GraphEvent::Selection(ids) => {
                self.selected = ids.first().and_then(|id| u32::try_from(id.0).ok());
            }
            GraphEvent::Activate(id) => self.selected = u32::try_from(id.0).ok(),
            GraphEvent::Moved(ids) => {
                let pos: BTreeMap<u32, Pos2> = ids
                    .iter()
                    .filter_map(|id| Some((u32::try_from(id.0).ok()?, self.shown.node(*id)?.pos)))
                    .collect();
                self.edit(|g| {
                    for n in &mut g.nodes {
                        if let Some(p) = pos.get(&n.id) {
                            n.pos = [p.x, p.y];
                        }
                    }
                });
            }
            GraphEvent::CommentsChanged => {
                let comments: BTreeMap<u32, (egui::Rect, String)> = self
                    .shown
                    .comments
                    .iter()
                    .filter_map(|c| Some((u32::try_from(c.id).ok()?, (c.rect, c.text.clone()))))
                    .collect();
                // Comments moved with their nodes: take the node positions too.
                let pos: BTreeMap<u32, Pos2> = self
                    .shown
                    .nodes
                    .iter()
                    .filter_map(|n| Some((u32::try_from(n.id.0).ok()?, n.pos)))
                    .collect();
                self.edit(|g| {
                    for n in &mut g.nodes {
                        if let Some((r, text)) = comments.get(&n.id) {
                            n.pos = [r.min.x, r.min.y];
                            n.params
                                .insert("width".into(), Json::from(f64::from(r.width())));
                            n.params
                                .insert("height".into(), Json::from(f64::from(r.height())));
                            n.params.insert("text".into(), Json::from(text.clone()));
                        } else if let Some(p) = pos.get(&n.id) {
                            n.pos = [p.x, p.y];
                        }
                    }
                });
            }
            GraphEvent::Connect { from, to } => {
                let (Some(a), Some(b)) = (self.pin_name(from), self.pin_name(to)) else {
                    return;
                };
                self.edit(|g| {
                    // An exec output goes to one place, a data input takes one wire.
                    if a.2 == PinType::Exec {
                        g.links.retain(|l| !(l.from.0 == a.0 && l.from.1 == a.1));
                    } else {
                        g.links.retain(|l| !(l.to.0 == b.0 && l.to.1 == b.1));
                    }
                    g.links.push(Link {
                        from: PinRef(a.0, a.1),
                        to: PinRef(b.0, b.1),
                    });
                });
            }
            GraphEvent::Disconnect { wire } => {
                if let Some(&i) = self.wire_links.get(wire) {
                    self.edit(|g| {
                        g.links.remove(i);
                    });
                }
            }
            GraphEvent::Delete(ids) => {
                let ids: Vec<u32> = ids.iter().filter_map(|i| u32::try_from(i.0).ok()).collect();
                self.edit(|g| {
                    for id in &ids {
                        g.remove(*id);
                    }
                });
                self.selected = None;
            }
            GraphEvent::Copy(ids) => self.copy(&ids),
            GraphEvent::Paste(at) => self.paste(at),
        }
    }

    fn copy(&mut self, ids: &[NodeId]) {
        let ids: Vec<u32> = ids.iter().filter_map(|i| u32::try_from(i.0).ok()).collect();
        self.clipboard = self
            .graph
            .nodes
            .iter()
            .filter(|n| ids.contains(&n.id))
            .cloned()
            .collect();
        self.clipboard_links = self
            .graph
            .links
            .iter()
            .filter(|l| ids.contains(&l.from.0) && ids.contains(&l.to.0))
            .cloned()
            .collect();
        self.status = trf(
            "script.copied",
            &[(
                "nodes",
                &trn("count.nodes", self.clipboard.len() as u64, &[]),
            )],
        );
    }

    fn paste(&mut self, at: Pos2) {
        if self.clipboard.is_empty() {
            return;
        }
        let min_x = self
            .clipboard
            .iter()
            .map(|n| n.pos[0])
            .fold(f32::MAX, f32::min);
        let min_y = self
            .clipboard
            .iter()
            .map(|n| n.pos[1])
            .fold(f32::MAX, f32::min);
        let (nodes, links) = (self.clipboard.clone(), self.clipboard_links.clone());
        let mut new_ids = Vec::new();
        self.edit(|g| {
            let mut map = HashMap::new();
            for n in nodes {
                let mut m = n.clone();
                m.pos = [n.pos[0] - min_x + at.x, n.pos[1] - min_y + at.y];
                let id = g.add(m);
                map.insert(n.id, id);
                new_ids.push(id);
            }
            for l in links {
                g.links.push(Link {
                    from: PinRef(map[&l.from.0], l.from.1),
                    to: PinRef(map[&l.to.0], l.to.1),
                });
            }
        });
        self.view
            .set_selection(new_ids.iter().map(|&i| NodeId(u64::from(i))));
    }

    /// Draws the editor. Returns what the app should do.
    /// The editor in its tab; `details`: the shared Details panel shows
    /// the inspector, so the editor leaves its right column out (stage 56).
    pub fn show(&mut self, ui: &mut egui::Ui, details: bool) -> Option<ScriptAction> {
        let mut action = None;
        self.toolbar(ui, &mut action);
        self.ask_ui(ui.ctx());
        egui::Panel::left("script-palette")
            .resizable(true)
            .default_size(200.0)
            .show(ui, |ui| self.palette(ui));
        if !details {
            egui::Panel::right("script-inspector")
                .resizable(true)
                .default_size(300.0)
                .show(ui, |ui| {
                    egui::ScrollArea::vertical()
                        .auto_shrink(false)
                        .show(ui, |ui| self.inspector(ui));
                });
        }
        egui::Panel::bottom("script-bottom")
            .resizable(true)
            .default_size(180.0)
            .show(ui, |ui| self.bottom_panel(ui));
        let mut menu: Option<MenuCmd> = None;
        let clipboard = !self.clipboard.is_empty();
        let response = self.view.show(ui, &mut self.shown, &mut |ui, target| {
            if let Some(cmd) = context_menu(ui, target, clipboard) {
                menu = Some(cmd);
            }
        });
        self.live.paint(
            ui,
            response.response.rect,
            &self.view,
            &self.shown,
            &self.graph,
        );
        if self.live.animating() {
            ui.ctx().request_repaint();
        }
        for event in response.events {
            self.on_event(event);
        }
        match menu {
            Some(MenuCmd::Add(kind, at)) => self.add_node(kind, at),
            Some(MenuCmd::Paste(at)) => self.paste(at),
            Some(MenuCmd::Delete(id)) => {
                self.edit(|g| g.remove(id));
                self.selected = None;
            }
            Some(MenuCmd::Duplicate(id)) => {
                self.copy(&[NodeId(u64::from(id))]);
                let at = self
                    .graph
                    .node(id)
                    .map_or(Pos2::ZERO, |n| Pos2::new(n.pos[0] + 40.0, n.pos[1] + 40.0));
                self.paste(at);
            }
            Some(MenuCmd::Disconnect(w)) => self.on_event(GraphEvent::Disconnect { wire: w }),
            Some(MenuCmd::Comment) => {
                let ids: Vec<NodeId> = self.view.selection().iter().copied().collect();
                if let Some(c) = self.shown.comment_around(&ids, tr("script.comment")) {
                    let node = Node::new(0, "comment", [c.rect.min.x, c.rect.min.y])
                        .param("text", c.text)
                        .param("width", f64::from(c.rect.width()))
                        .param("height", f64::from(c.rect.height()));
                    self.edit(|g| {
                        g.add(node);
                    });
                }
            }
            Some(MenuCmd::Frame) => self.view.frame_all(),
            None => {}
        }
        // Ctrl+Z and Ctrl+Y come as Edit → Undo and Redo while the tab is
        // in front (`BrowserApp::undo`).
        action
    }

    /// An edit as the name field makes it, for the tests of the app.
    #[cfg(test)]
    pub fn rename_for_test(&mut self, name: &str) {
        self.edit(|g| g.name = name.to_owned());
    }

    /// Whether the editor's own history has a step back or forward.
    pub fn can_undo(&self, redo: bool) -> bool {
        if redo {
            !self.redo.is_empty()
        } else {
            !self.undo.is_empty()
        }
    }

    /// New or Open; asks first when edits would be lost.
    fn replace(&mut self, cmd: FileCmd) {
        if self.has_unsaved_edits() {
            self.ask = Some(cmd);
        } else {
            self.replace_now(cmd);
        }
    }

    fn replace_now(&mut self, cmd: FileCmd) {
        if cmd == FileCmd::New {
            self.load(starter(), None);
            return;
        }
        let Some(p) = rfd::FileDialog::new()
            .add_filter(tr("script.graph_filter"), &["json"])
            .pick_file()
        else {
            return;
        };
        match std::fs::read_to_string(&p)
            .map_err(|e| e.to_string())
            .and_then(|t| ScriptGraph::from_json(&t).map_err(|e| e.to_string()))
        {
            Ok(g) => self.load(g, Some(p)),
            Err(e) => self.status = e,
        }
    }

    /// The question about the edits New or Open would drop.
    fn ask_ui(&mut self, ctx: &egui::Context) {
        let Some(cmd) = self.ask else { return };
        let mut answer = None;
        let modal = egui::Modal::new(egui::Id::unique("script-unsaved")).show(ctx, |ui| {
            ui.set_max_width(420.0);
            ui.heading(tr("script.unsaved_title"));
            ui.label(trf("script.unsaved", &[("name", &self.graph.name)]));
            ui.add_space(8.0);
            ui.horizontal(|ui| {
                for (key, a) in [
                    ("script.save", Answer::Save),
                    ("script.dont_save", Answer::Drop),
                    ("script.cancel", Answer::Cancel),
                ] {
                    if ui.button(tr(key)).clicked() {
                        answer = Some(a);
                    }
                }
            });
        });
        if modal.should_close() {
            answer = answer.or(Some(Answer::Cancel));
        }
        if let Some(answer) = answer {
            self.ask = None;
            if match answer {
                Answer::Save => self.save(),
                Answer::Drop => true,
                Answer::Cancel => false,
            } {
                self.replace_now(cmd);
            }
        }
    }

    fn toolbar(&mut self, ui: &mut egui::Ui, action: &mut Option<ScriptAction>) {
        use crate::app::theme::{self, Icon, Tone};
        let mut file = None;
        theme::doc_bar(ui, |ui| {
            theme::menu_button(ui, None, tr("script.file"), "", |ui| {
                for (key, what) in [
                    ("script.new", FileCmd::New),
                    ("script.open", FileCmd::Open),
                    ("script.save", FileCmd::Save),
                    ("script.save_as", FileCmd::SaveAs),
                ] {
                    if ui.button(tr(key)).clicked() {
                        file = Some(what);
                        ui.close();
                    }
                }
            });
            if theme::icon_button(ui, Icon::Save, tr("script.save")) {
                file = Some(FileCmd::Save);
            }
            ui.label(tr("script.name"));
            let mut name = self.graph.name.clone();
            if ui
                .add(doctor_toolkit_mods::theme::line_edit(&mut name).desired_width(140.0))
                .changed()
            {
                let gesture = Gesture::of(ui.ctx(), "name".into());
                self.edit_in(Some(gesture), |g| g.name = name);
            }
            theme::separator(ui);
            let undo = theme::tool_button_if(
                ui,
                !self.undo.is_empty(),
                Some(Icon::Undo),
                "",
                false,
                Tone::Plain,
            )
            .on_hover_text(tr("script.undo_hint"));
            if undo.clicked() {
                self.undo();
            }
            let redo = theme::tool_button_if(
                ui,
                !self.redo.is_empty(),
                Some(Icon::Redo),
                "",
                false,
                Tone::Plain,
            )
            .on_hover_text(tr("script.redo_hint"));
            if redo.clicked() {
                self.redo();
            }
            if theme::icon_button(ui, Icon::Frame, tr("script.frame")) {
                self.view.frame_all();
            }
            if theme::tool_button(
                ui,
                Some(Icon::Graph),
                tr("script.auto_layout"),
                false,
                Tone::Plain,
            )
            .clicked()
            {
                self.auto_layout();
            }
            theme::separator(ui);
            ui.label(tr("script.stream"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.stream)
                    .desired_width(200.0)
                    .hint_text("gf2/globals_global"),
            );
            let ok = !self.compiled.has_errors();
            let deploy = theme::tool_button_if(
                ui,
                ok,
                Some(Icon::Apply),
                tr("script.deploy"),
                false,
                Tone::Primary,
            )
            .on_hover_text(tr("script.deploy_hint"));
            if deploy.clicked() {
                self.commit_pins();
            }
            if deploy.clicked()
                && let Some(chunk) = self.compiled.chunk.clone()
            {
                *action = Some(ScriptAction::Deploy {
                    stream: self.stream.trim().to_owned(),
                    graph: Box::new(self.graph.clone()),
                    chunk,
                });
            }
            let more = theme::menu_arrow(ui, Tone::Plain);
            egui::Popup::menu(&more).show(|ui| {
                if ui.button(tr("script.remove")).clicked() {
                    *action = Some(ScriptAction::Remove {
                        stream: self.stream.trim().to_owned(),
                        name: self.graph.chunk_name(),
                    });
                }
            });
            let errors = self.compiled.errors().count();
            let text = if errors == 0 {
                RichText::new(tr("script.compiles")).color(Color32::from_rgb(110, 200, 110))
            } else {
                RichText::new(trn("count.errors", errors as u64, &[]))
                    .color(Color32::from_rgb(230, 80, 80))
            };
            ui.label(text);
            if !self.status.is_empty() {
                ui.label(RichText::new(&self.status).weak());
            }
            theme::help_button(ui, KEYS);
        });
        match file {
            Some(cmd @ (FileCmd::New | FileCmd::Open)) => self.replace(cmd),
            Some(FileCmd::Save) => {
                self.save();
            }
            Some(FileCmd::SaveAs) => {
                self.save_as(None);
            }
            None => {}
        }
    }

    fn palette(&mut self, ui: &mut egui::Ui) {
        ui.add(
            doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                .hint_text(tr("script.search_nodes")),
        );
        let filter = self.filter.to_lowercase();
        let at = self
            .shown
            .bounds()
            .map_or(Pos2::ZERO, |b| Pos2::new(b.min.x, b.max.y + 40.0));
        let mut add = None;
        egui::ScrollArea::vertical()
            .auto_shrink(false)
            .show(ui, |ui| {
                let mut by_cat: BTreeMap<Category, Vec<&library::NodeDef>> = BTreeMap::new();
                for d in library::all() {
                    if filter.is_empty()
                        || d.title.to_lowercase().contains(&filter)
                        || d.kind.contains(&filter)
                    {
                        by_cat.entry(d.category).or_default().push(d);
                    }
                }
                for (cat, defs) in by_cat {
                    egui::CollapsingHeader::new(cat.name())
                        .default_open(!filter.is_empty() || cat == Category::Event)
                        .show(ui, |ui| {
                            for d in defs {
                                let r = ui
                                    .button(d.title)
                                    .on_hover_text(format!("{}\n{}", d.kind, d.help));
                                if r.clicked() {
                                    add = Some(d.kind);
                                }
                            }
                        });
                }
            });
        if let Some(kind) = add {
            self.add_node(kind, at);
        }
    }

    /// F: frames the selected nodes, or the whole script.
    pub fn frame_selection(&mut self) {
        if self.view.selection().is_empty() {
            self.view.frame_all();
        } else {
            self.view.frame_selection();
        }
    }

    /// The selected node's settings, or the script's, for the Details panel.
    pub fn inspector_ui(&mut self, ui: &mut egui::Ui) {
        self.inspector(ui);
    }

    fn inspector(&mut self, ui: &mut egui::Ui) {
        let Some(id) = self.selected.filter(|id| self.graph.node(*id).is_some()) else {
            self.script_settings(ui);
            return;
        };
        let node = self
            .graph
            .node(id)
            .cloned()
            .unwrap_or_else(|| Node::new(id, "", [0.0; 2]));
        let Some(def) = library::get(&node.kind) else {
            ui.label(trf("script.unknown_kind", &[("kind", &node.kind)]));
            return;
        };
        ui.heading(def.title);
        ui.label(RichText::new(format!("#{id} {}", def.kind)).weak());
        ui.label(def.help);
        self.live.node_ui(ui, &self.graph, id);
        if !def.verified {
            ui.label(RichText::new(tr("script.unverified")).italics());
        }
        for d in self.compiled.for_node(id) {
            let color = match d.severity {
                Severity::Error => Color32::from_rgb(230, 80, 80),
                Severity::Warning => Color32::from_rgb(230, 180, 60),
            };
            let pin = d
                .pin
                .as_deref()
                .map(|p| format!("{p}: "))
                .unwrap_or_default();
            ui.colored_label(color, format!("{pin}{}", d.message));
        }
        ui.separator();
        if (self.pins_text.as_ref()).is_some_and(|p| p.node != id) {
            self.commit_pins();
        }
        let mut pins_done = false;
        let mut new_params = node.params.clone();
        for p in def.params {
            let current = library::param(&node, def, p.name);
            ui.label(p.label);
            match p.kind {
                ParamKind::Bool => {
                    let mut b = current.as_bool().unwrap_or(false);
                    if ui.checkbox(&mut b, "").changed() {
                        new_params.insert(p.name.into(), Json::from(b));
                    }
                }
                ParamKind::Number => {
                    let mut x = current.as_f64().unwrap_or(0.0);
                    if ui.add(egui::DragValue::new(&mut x).speed(0.1)).changed() {
                        new_params.insert(p.name.into(), Json::from(x));
                    }
                }
                ParamKind::Code => {
                    let mut text = json_text(&current);
                    if ui
                        .add(
                            egui::TextEdit::multiline(&mut text)
                                .code_editor()
                                .desired_rows(6)
                                .desired_width(f32::INFINITY),
                        )
                        .changed()
                    {
                        new_params.insert(p.name.into(), Json::from(text));
                    }
                }
                ParamKind::Pins => {
                    // name:type, one per line. While it is typed the text is
                    // kept as it is: half a type is not a type yet.
                    let typed = (self.pins_text.as_ref()).filter(|t| t.param == p.name);
                    let mut text = typed.map_or_else(|| pins_as_text(&current), |t| t.text.clone());
                    let field = ui
                        .add(
                            egui::TextEdit::multiline(&mut text)
                                .desired_rows(3)
                                .hint_text("name:number"),
                        )
                        .on_hover_text(tr("script.pins_hint"));
                    if field.changed() {
                        self.pins_text = Some(PinsText {
                            node: id,
                            param: p.name,
                            text,
                        });
                    }
                    pins_done |= field.lost_focus();
                }
                ParamKind::Message => {
                    let mut text = json_text(&current);
                    ui.horizontal(|ui| {
                        if ui
                            .add(doctor_toolkit_mods::theme::line_edit(&mut text))
                            .changed()
                        {
                            new_params.insert(p.name.into(), Json::from(text.clone()));
                        }
                        if let Some(name) = crate::type_picker::message_menu(ui, &text) {
                            new_params.insert(p.name.into(), Json::from(name));
                        }
                    });
                }
                ParamKind::Text | ParamKind::Name => {
                    let mut text = json_text(&current);
                    if ui
                        .add(doctor_toolkit_mods::theme::line_edit(&mut text))
                        .changed()
                    {
                        new_params.insert(p.name.into(), Json::from(text));
                    }
                }
            }
        }
        if pins_done {
            self.commit_pins();
        }
        if new_params != node.params {
            let gesture = Gesture::of(ui.ctx(), format!("params of {id}"));
            self.edit_in(Some(gesture), |g| {
                if let Some(n) = g.node_mut(id) {
                    n.params = new_params;
                }
            });
        }
        // Values of unlinked data inputs.
        let (ins, _) = library::pins(&self.graph, &node).unwrap_or_default();
        let mut new_inputs = node.inputs.clone();
        let mut any = false;
        for p in ins.iter().filter(|p| p.ty != PinType::Exec) {
            let linked = self
                .graph
                .links
                .iter()
                .any(|l| l.to.0 == id && l.to.1 == p.name);
            if linked || matches!(p.ty, PinType::Position | PinType::Group) {
                continue;
            }
            if !any {
                ui.separator();
                ui.label(RichText::new(tr("script.inputs")).strong());
                any = true;
            }
            ui.horizontal(|ui| {
                ui.label(&p.label);
                let current = node
                    .inputs
                    .get(&p.name)
                    .cloned()
                    .or_else(|| library::input_default(def.kind, &p.name));
                match p.ty {
                    PinType::Bool => {
                        let mut b = current.and_then(|v| v.as_bool()).unwrap_or(false);
                        if ui.checkbox(&mut b, "").changed() {
                            new_inputs.insert(p.name.clone(), Json::from(b));
                        }
                    }
                    PinType::Number => {
                        let mut x = current.and_then(|v| v.as_f64()).unwrap_or(0.0);
                        if ui.add(egui::DragValue::new(&mut x).speed(0.1)).changed() {
                            new_inputs.insert(p.name.clone(), Json::from(x));
                        }
                    }
                    _ => {
                        let mut text = current.as_ref().map(json_text).unwrap_or_default();
                        if ui
                            .add(doctor_toolkit_mods::theme::line_edit(&mut text))
                            .changed()
                        {
                            let v = if p.ty == PinType::Any {
                                text.parse::<f64>()
                                    .map_or(Json::from(text.clone()), Json::from)
                            } else {
                                Json::from(text.clone())
                            };
                            new_inputs.insert(p.name.clone(), v);
                        }
                        // The message of "Send message" and its kin: names
                        // of the game to pick from.
                        if def.category == Category::Message
                            && p.name == "message"
                            && let Some(name) = crate::type_picker::message_menu(ui, &text)
                        {
                            new_inputs.insert(p.name.clone(), Json::from(name));
                        }
                    }
                }
            });
        }
        if new_inputs != node.inputs {
            let gesture = Gesture::of(ui.ctx(), format!("inputs of {id}"));
            self.edit_in(Some(gesture), |g| {
                if let Some(n) = g.node_mut(id) {
                    n.inputs = new_inputs;
                }
            });
        }
    }

    /// Settings of the whole script (nothing selected).
    fn script_settings(&mut self, ui: &mut egui::Ui) {
        ui.heading(tr("script.settings"));
        let mut g = self.graph.clone();
        ui.checkbox(&mut g.start.on_load, tr("script.on_load"));
        let mut start = g.start.message.clone().unwrap_or_default();
        ui.label(tr("script.start_message"));
        ui.add(doctor_toolkit_mods::theme::line_edit(&mut start));
        g.start.message = Some(start.trim().to_owned()).filter(|s| !s.is_empty());
        let mut stop = g.start.stop_message.clone().unwrap_or_default();
        ui.label(tr("script.stop_message"));
        ui.add(doctor_toolkit_mods::theme::line_edit(&mut stop));
        g.start.stop_message = Some(stop.trim().to_owned()).filter(|s| !s.is_empty());
        ui.checkbox(&mut g.trace_errors, tr("script.trace_errors"))
            .on_hover_text(tr("script.trace_errors_hint"));
        ui.checkbox(&mut g.trace_nodes, tr("debug.trace_nodes"))
            .on_hover_text(tr("debug.trace_nodes_hint"));
        ui.label(tr("script.description"));
        ui.text_edit_multiline(&mut g.description);
        ui.separator();
        ui.label(RichText::new(tr("script.variables")).strong());
        let mut remove = None;
        for (i, v) in g.variables.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut v.name).desired_width(100.0));
                egui::ComboBox::from_id_salt(("var-type", i))
                    .selected_text(v.ty.name())
                    .show_ui(ui, |ui| {
                        for t in PinType::DATA {
                            ui.selectable_value(&mut v.ty, t, t.name());
                        }
                    });
                let mut text = json_text(&v.default);
                if ui
                    .add(doctor_toolkit_mods::theme::line_edit(&mut text).desired_width(60.0))
                    .changed()
                {
                    v.default = match v.ty {
                        PinType::Number => text.parse::<f64>().map_or(Json::Null, Json::from),
                        PinType::Bool => Json::from(text.trim() == "true"),
                        PinType::String => Json::from(text),
                        _ => Json::Null,
                    };
                }
                if ui.small_button("×").clicked() {
                    remove = Some(i);
                }
            });
        }
        if let Some(i) = remove {
            g.variables.remove(i);
        }
        if ui.button(tr("script.add_variable")).clicked() {
            let n = g.variables.len() + 1;
            g.variables.push(Variable {
                name: format!("var{n}"),
                ty: PinType::Number,
                default: Json::from(0),
            });
        }
        if g != self.graph {
            let gesture = Gesture::of(ui.ctx(), "settings".into());
            self.edit_in(Some(gesture), |graph| *graph = g);
        }
    }

    fn bottom_panel(&mut self, ui: &mut egui::Ui) {
        ui.horizontal(|ui| {
            let n = self.compiled.diagnostics.len();
            ui.selectable_value(
                &mut self.bottom,
                Bottom::Problems,
                trf("script.problems", &[("n", &n)]),
            );
            ui.selectable_value(&mut self.bottom, Bottom::Lua, tr("script.lua"));
            ui.selectable_value(&mut self.bottom, Bottom::Run, tr("script.run"));
            ui.selectable_value(&mut self.bottom, Bottom::Game, tr("debug.script_game"));
        });
        ui.separator();
        match self.bottom {
            Bottom::Problems => {
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        if self.compiled.diagnostics.is_empty() {
                            ui.label(tr("script.no_problems"));
                        }
                        let mut select = None;
                        for d in &self.compiled.diagnostics {
                            let color = match d.severity {
                                Severity::Error => Color32::from_rgb(230, 80, 80),
                                Severity::Warning => Color32::from_rgb(230, 180, 60),
                            };
                            if ui
                                .add(
                                    egui::Label::new(RichText::new(d.to_string()).color(color))
                                        .sense(egui::Sense::click()),
                                )
                                .clicked()
                            {
                                select = d.node;
                            }
                        }
                        if let Some(id) = select {
                            self.selected = Some(id);
                            self.view.set_selection([NodeId(u64::from(id))]);
                            self.view.frame_selection();
                        }
                    });
            }
            Bottom::Lua => {
                egui::ScrollArea::both().auto_shrink(false).show(ui, |ui| {
                    let mut text = self.compiled.source.as_str();
                    ui.add(
                        egui::TextEdit::multiline(&mut text)
                            .code_editor()
                            .desired_width(f32::INFINITY),
                    );
                });
            }
            Bottom::Game => {
                if let Some(id) = self.live.journal_ui(ui, &self.graph) {
                    self.selected = Some(id);
                    self.view.set_selection([NodeId(u64::from(id))]);
                    self.view.frame_selection();
                }
            }
            Bottom::Run => {
                ui.horizontal(|ui| {
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut self.steps)
                            .desired_width(420.0)
                            .hint_text("send:iMsgX wait:2 var:name=1 player:1,2,3 relay:a=b stop"),
                    )
                    .on_hover_text(tr("script.steps_hint"));
                    if ui
                        .add_enabled(
                            self.compiled.chunk.is_some(),
                            egui::Button::new(tr("script.run_button")),
                        )
                        .clicked()
                    {
                        self.run_log = self.dry_run();
                    }
                });
                egui::ScrollArea::vertical()
                    .auto_shrink(false)
                    .show(ui, |ui| {
                        for l in &self.run_log {
                            ui.monospace(l);
                        }
                    });
            }
        }
    }

    /// Runs the compiled script against the mock game with the steps.
    fn dry_run(&self) -> Vec<String> {
        let Some(chunk) = &self.compiled.chunk else {
            return vec![tr("script.has_errors").to_owned()];
        };
        // *On start* runs at the first tick of the game.
        let steps: Vec<String> = std::iter::once("wait:0.001")
            .chain(self.steps.split_whitespace())
            .map(str::to_owned)
            .collect();
        match trial::run(&TrialSource::Chunk(chunk.clone()), &steps, None) {
            Ok(report) => report
                .log
                .iter()
                .map(|entry| match entry {
                    TrialEntry::Event(e) => describe(e),
                    TrialEntry::Print { .. } => entry.line(),
                })
                .chain(report.error)
                .collect(),
            Err(e) => vec![e.to_string()],
        }
    }
}

/// The answers to [`ScriptEditor::ask_ui`].
#[derive(Clone, Copy)]
enum Answer {
    Save,
    Drop,
    Cancel,
}

/// A list of pins as `name:type` lines.
fn pins_as_text(list: &Json) -> String {
    library::pin_list(list)
        .iter()
        .map(|p| format!("{}:{}", p.name, p.ty.name()))
        .collect::<Vec<_>>()
        .join("\n")
}

/// The list of pins `name:type` lines stand for.
fn parse_pins(text: &str) -> Json {
    let pin = |l: &str| {
        let (name, ty) = l.split_once(':').unwrap_or((l, "any"));
        let name = name.trim();
        (!name.is_empty()).then(|| serde_json::json!({"name": name, "type": ty.trim()}))
    };
    Json::from(text.lines().filter_map(pin).collect::<Vec<_>>())
}

/// Writes a file through a temporary one beside it: whatever fails, the old
/// file stays whole.
fn write_file(path: &Path, data: &[u8]) -> std::io::Result<()> {
    use std::io::Write;
    // A link stays a link: the file it leads to is written.
    let path = std::fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
    let mut name = path.file_name().unwrap_or_default().to_owned();
    name.push(format!(".tmp{}", std::process::id()));
    let tmp = path.with_file_name(name);
    let written = std::fs::File::create(&tmp)
        .and_then(|mut f| f.write_all(data).and_then(|()| f.sync_all()))
        .and_then(|()| std::fs::rename(&tmp, &path));
    if written.is_err() {
        let _ = std::fs::remove_file(&tmp);
    }
    written
}

fn describe(e: &SimEvent) -> String {
    match e {
        SimEvent::Message {
            time,
            message,
            data,
        } => match data {
            Some(d) => format!("{time:8.3}  send {message} ({d})"),
            None => format!("{time:8.3}  send {message}"),
        },
        SimEvent::Probe { time, file } => format!("{time:8.3}  probe {file}"),
        SimEvent::Variable { time, name, value } => format!("{time:8.3}  set {name} = {value}"),
        SimEvent::Call {
            time,
            function,
            args,
        } => format!("{time:8.3}  {function}({})", args.join(", ")),
        SimEvent::Timer { time, callback } => format!("{time:8.3}  timer {callback}"),
        SimEvent::Error { time, message } => format!("{time:8.3}  error {message}"),
    }
}

enum MenuCmd {
    Add(&'static str, Pos2),
    Paste(Pos2),
    Delete(u32),
    Duplicate(u32),
    Disconnect(usize),
    Comment,
    Frame,
}

fn context_menu(ui: &mut egui::Ui, target: ContextTarget, clipboard: bool) -> Option<MenuCmd> {
    let mut cmd = None;
    match target {
        ContextTarget::Wire(w) => {
            if ui.button(tr("script.disconnect")).clicked() {
                cmd = Some(MenuCmd::Disconnect(w));
                ui.close();
            }
        }
        ContextTarget::Node(id) => {
            let Ok(id) = u32::try_from(id.0) else {
                return None;
            };
            if ui.button(tr("script.duplicate")).clicked() {
                cmd = Some(MenuCmd::Duplicate(id));
                ui.close();
            }
            if ui.button(tr("script.comment_selection")).clicked() {
                cmd = Some(MenuCmd::Comment);
                ui.close();
            }
            if ui.button(tr("script.delete")).clicked() {
                cmd = Some(MenuCmd::Delete(id));
                ui.close();
            }
        }
        ContextTarget::Pin(_) => {}
        ContextTarget::Canvas(_) | ContextTarget::Comment(_) => {
            let at = match target {
                ContextTarget::Canvas(p) => p,
                _ => Pos2::ZERO,
            };
            if let ContextTarget::Comment(id) = target
                && let Ok(id) = u32::try_from(id)
            {
                if ui.button(tr("script.delete_comment")).clicked() {
                    cmd = Some(MenuCmd::Delete(id));
                    ui.close();
                }
                ui.separator();
            }
            ui.menu_button(tr("script.add_node"), |ui| {
                let mut by_cat: BTreeMap<Category, Vec<&library::NodeDef>> = BTreeMap::new();
                for d in library::all() {
                    by_cat.entry(d.category).or_default().push(d);
                }
                for (cat, defs) in by_cat {
                    ui.menu_button(cat.name(), |ui| {
                        for d in defs {
                            if ui.button(d.title).on_hover_text(d.help).clicked() {
                                cmd = Some(MenuCmd::Add(d.kind, at));
                                ui.close();
                            }
                        }
                    });
                }
            });
            if clipboard && ui.button(tr("script.paste")).clicked() {
                cmd = Some(MenuCmd::Paste(at));
                ui.close();
            }
            if ui.button(tr("script.comment_selection")).clicked() {
                cmd = Some(MenuCmd::Comment);
                ui.close();
            }
            if ui.button(tr("script.frame")).clicked() {
                cmd = Some(MenuCmd::Frame);
                ui.close();
            }
        }
    }
    cmd
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn graph_maps_to_the_widget_and_back() {
        let mut e = ScriptEditor::default();
        assert_eq!(e.shown.nodes.len(), 2);
        assert_eq!(e.shown.wires.len(), 1);
        // Connect a new node's exec input to the probe's exec output.
        e.add_node("action.send_message", Pos2::new(500.0, 0.0));
        let send = e.selected.unwrap();
        let probe = e
            .graph
            .nodes
            .iter()
            .find(|n| n.kind == "debug.probe")
            .unwrap()
            .id;
        let from = PinAddr {
            node: NodeId(u64::from(probe)),
            output: true,
            pin: 0,
        };
        let to = PinAddr {
            node: NodeId(u64::from(send)),
            output: false,
            pin: 0,
        };
        e.on_event(GraphEvent::Connect { from, to });
        assert_eq!(e.graph.links.len(), 2);
        assert_eq!(e.shown.wires.len(), 2);
        // Disconnect the new wire, undo, redo.
        let w = e
            .wire_links
            .iter()
            .position(|&i| e.graph.links[i].to.0 == send)
            .unwrap();
        e.on_event(GraphEvent::Disconnect { wire: w });
        assert_eq!(e.graph.links.len(), 1);
        e.undo();
        assert_eq!(e.graph.links.len(), 2);
        e.redo();
        assert_eq!(e.graph.links.len(), 1);
        // Copy and paste the two nodes keeps their link.
        e.copy(&[NodeId(1), NodeId(2)]);
        e.paste(Pos2::new(0.0, 300.0));
        assert_eq!(e.graph.nodes.len(), 5);
        assert_eq!(e.graph.links.len(), 2);
        // Delete removes nodes and their links.
        e.on_event(GraphEvent::Delete(vec![NodeId(1)]));
        assert_eq!(e.graph.links.len(), 1);
        assert!(e.dirty);
    }

    #[test]
    fn dry_run_logs_what_the_script_does() {
        let e = ScriptEditor {
            steps: "wait:1".into(),
            ..Default::default()
        };
        let log = e.dry_run();
        assert!(
            log.iter()
                .any(|l| l.contains("doctor_probe_my_script_started.lua")),
            "{log:?}"
        );
    }

    /// Draws the inspector for one frame with this input.
    fn inspect(e: &mut ScriptEditor, ctx: &egui::Context, events: Vec<egui::Event>) {
        let input = egui::RawInput {
            screen_rect: Some(egui::Rect::from_min_size(
                Pos2::ZERO,
                egui::vec2(400.0, 900.0),
            )),
            events,
            ..Default::default()
        };
        let mut output = ctx.run_ui(input, |ui| e.inspector_ui(ui));
        output.textures_delta.clear();
    }

    fn click(at: Pos2, pressed: bool) -> Vec<egui::Event> {
        vec![
            egui::Event::PointerMoved(at),
            egui::Event::PointerButton {
                pos: at,
                button: egui::PointerButton::Primary,
                pressed,
                modifiers: egui::Modifiers::NONE,
            },
        ]
    }

    fn letter(c: char) -> Vec<egui::Event> {
        vec![egui::Event::Text(c.to_string())]
    }

    /// Clicks down the inspector until a letter typed into the text field
    /// there does what `wanted` looks for.
    fn focus_a_field(
        e: &mut ScriptEditor,
        ctx: &egui::Context,
        wanted: impl Fn(&ScriptEditor) -> bool,
    ) {
        inspect(e, ctx, vec![]);
        for y in (0..900).step_by(6) {
            let at = Pos2::new(60.0, y as f32);
            inspect(e, ctx, click(at, true));
            inspect(e, ctx, click(at, false));
            inspect(e, ctx, letter('x'));
            if wanted(e) {
                return;
            }
        }
        panic!("no such field in the inspector");
    }

    fn pins_node() -> (ScriptEditor, u32, &'static str) {
        let (kind, param) = library::all()
            .iter()
            .find_map(|d| {
                let p = d.params.iter().find(|p| p.kind == ParamKind::Pins)?;
                Some((d.kind, p.name))
            })
            .expect("a node with a list of pins");
        let mut e = ScriptEditor::default();
        e.add_node(kind, Pos2::ZERO);
        let id = e.selected.unwrap();
        let node = e.graph.node_mut(id).unwrap();
        node.params.insert(param.into(), parse_pins(""));
        (e, id, param)
    }

    #[test]
    fn unfinished_pins_survive_and_file_changes_block_recovery() {
        let (mut original, id, param) = pins_node();
        let tmp = tempfile::tempdir().unwrap();
        let path = tmp.path().join("graph.json");
        assert!(original.save_to(path.clone()));
        original.pins_text = Some(PinsText {
            node: id,
            param,
            text: "speed:num".into(),
        });
        let draft = original.recovery_edit().unwrap();
        let mut current = ScriptEditor::default();
        current.load(original.recorded.clone(), Some(path.clone()));
        let (_, editor) = current.recovery_target(&draft).unwrap();
        let recovered = editor.unwrap();
        assert_eq!(recovered.pins_text.as_ref().unwrap().text, "speed:num");
        assert_eq!(recovered.selected, Some(id));
        assert!(recovered.path.is_none());
        let changed = ScriptGraph::new("changed_externally").to_json();
        std::fs::write(&path, &changed).unwrap();
        let (comparison, replacement) = current.recovery_target(&draft).unwrap();
        assert!(replacement.is_none());
        assert_eq!(comparison, changed);
        assert_eq!(std::fs::read_to_string(path).unwrap(), changed);
    }

    /// Pins of a Lua node are typed a letter at a time.
    #[test]
    fn a_list_of_pins_can_be_typed() {
        let (mut e, id, param) = pins_node();
        let ctx = egui::Context::default();
        focus_a_field(&mut e, &ctx, |e| e.pins_text.is_some());
        for c in "speed:number".chars() {
            inspect(&mut e, &ctx, letter(c));
        }
        assert!(e.has_unsaved_edits());
        // Another node is selected: what was typed is taken.
        e.selected = Some(1);
        inspect(&mut e, &ctx, vec![]);
        let pins = e.graph.node(id).unwrap().params[param].clone();
        assert_eq!(pins_as_text(&pins), "xspeed:number");
        e.undo();
        assert_eq!(pins_as_text(&e.graph.node(id).unwrap().params[param]), "");
    }

    #[test]
    fn typing_into_a_field_is_one_undo_step() {
        let mut e = ScriptEditor::default();
        let before = e.graph.clone();
        let ctx = egui::Context::default();
        focus_a_field(&mut e, &ctx, |e| e.graph.start.message.is_some());
        for c in "started".chars() {
            inspect(&mut e, &ctx, letter(c));
        }
        assert_eq!(e.graph.start.message.as_deref(), Some("xstarted"));
        let steps = e.undo.len();
        assert_eq!(e.undo[steps - 1].start.message, before.start.message);
        e.undo();
        e.redo();
        // After an undo a new step begins.
        inspect(&mut e, &ctx, letter('x'));
        assert_eq!(e.undo.len(), steps + 1);
    }

    #[test]
    fn new_and_open_ask_about_unsaved_edits() {
        let mut e = ScriptEditor::default();
        e.edit(|g| g.name = "work".into());
        e.copy(&[NodeId(1)]);
        e.replace(FileCmd::New);
        assert_eq!(e.graph.name, "work", "nothing is dropped without an answer");
        assert!(e.ask == Some(FileCmd::New) && e.has_unsaved_edits());
        // Without edits there is nothing to ask; the clipboard stays.
        let dir = std::env::temp_dir().join(format!("dt-script-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        e.path = Some(dir.join("work.json"));
        e.ask = None;
        assert!(e.save());
        e.replace(FileCmd::New);
        assert!(e.ask.is_none() && e.path.is_none());
        assert_eq!(e.graph.name, starter().name);
        assert_eq!(e.clipboard.len(), 1);
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// A write that fails half way leaves the file as it was.
    #[test]
    fn a_failed_save_keeps_the_old_file() {
        let dir = std::env::temp_dir().join(format!("dt-script-save-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.json");
        let mut e = ScriptEditor {
            path: Some(path.clone()),
            ..Default::default()
        };
        assert!(e.save());
        let old = std::fs::read(&path).unwrap();
        // The temporary file cannot be made: the disk is as good as full.
        let tmp = dir.join(format!("a.json.tmp{}", std::process::id()));
        std::fs::create_dir(&tmp).unwrap();
        e.edit(|g| g.name = "other".into());
        assert!(!e.save());
        assert!(e.has_unsaved_edits() && e.status.contains("a.json"));
        assert_eq!(std::fs::read(&path).unwrap(), old);
        std::fs::remove_dir(&tmp).unwrap();
        assert!(e.save() && !e.has_unsaved_edits());
        let saved = ScriptGraph::from_json(&std::fs::read_to_string(&path).unwrap()).unwrap();
        assert_eq!(saved.name, "other");
        std::fs::remove_dir_all(dir).unwrap();
    }
}
