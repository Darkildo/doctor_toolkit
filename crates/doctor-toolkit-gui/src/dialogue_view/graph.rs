//! The conversation as a graph: nodes with what is said and answered, wires
//! drawn from a branch to where it leads, new nodes from the context menu.

use doctor_toolkit::dialogue::check::Level;
use doctor_toolkit::dialogue::edit::{Place, TreeEdit};
use doctor_toolkit::dialogue::{run, variables};
use doctor_toolkit::resource::dlg::{
    Dialogue, KIND_CHOICE, KIND_END, KIND_LINE, LINE_SPEAKER, OPTION_TIMEOUT, PLAYER_OPTIONS, Test,
};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::Color32;

use super::form::{Form, What};
use super::{DialogueView, Edit, place_name};
use crate::node_graph::{
    self, Badge, ContextTarget, Graph, GraphEvent, GraphView, LayoutOptions, Node, NodeId, Pin,
    Wire, WireStyle,
};

/// Letters of a line of text in a node, and lines at most.
const WIDTH: usize = 40;
const LINES: usize = 4;
/// The least zoom a graph opens with.
const READABLE: f32 = 0.7;

pub(super) const PLAYER: Color32 = Color32::from_rgb(52, 92, 140);
pub(super) const NPC: Color32 = Color32::from_rgb(110, 62, 110);
pub(super) const CHOICE: Color32 = Color32::from_rgb(140, 96, 30);
pub(super) const LOGIC: Color32 = Color32::from_rgb(56, 104, 66);
const END: Color32 = Color32::from_rgb(80, 80, 80);

#[derive(Default)]
pub(super) struct Canvas {
    pub view: GraphView,
    pub shown: Graph,
    /// The branch every output pin of a node stands for; `None`: the pin
    /// that makes one more option.
    branches: Vec<Vec<Option<usize>>>,
    /// The graph has to be made anew.
    pub stale: bool,
    /// Place the nodes anew as well.
    pub arrange: bool,
    /// The nodes were placed: choose what of them is shown.
    opened: bool,
}

impl Canvas {
    /// The whole graph, or, when its words would be too small to read, the
    /// start of the conversation.
    fn open_view(&mut self, size: egui::Vec2) {
        self.opened = false;
        let wide = (self.shown.bounds())
            .is_some_and(|b| size.x < b.width() * READABLE || size.y < b.height() * READABLE);
        match self.shown.nodes.first() {
            Some(start) if wide => {
                let at = start.rect().left_center().to_vec2();
                self.view.zoom = READABLE;
                self.view.pan = egui::vec2(24.0, size.y / 2.0) - at * READABLE;
            }
            _ => self.view.frame_all(),
        }
    }

    /// The view and the places of the nodes, for the next version.
    pub fn kept(&self) -> Self {
        let mut view = GraphView::default();
        view.pan = self.view.pan;
        view.zoom = self.view.zoom;
        Self {
            view,
            shown: self.shown.clone(),
            branches: Vec::new(),
            stale: true,
            arrange: false,
            opened: false,
        }
    }
}

/// What the context menu was asked for.
enum Pick {
    Add(What, Option<Place>),
    Option(usize),
    Remove(usize),
    RemoveOption(usize, usize),
    ToEnd(usize, usize),
    Arrange,
    FrameAll,
}

/// The buttons of new nodes; `on` is where the chosen one is put.
fn add_menu(ui: &mut egui::Ui, on: Option<Place>) -> Option<Pick> {
    let mut pick = None;
    for what in What::ALL {
        if ui.button(tr(what.key())).clicked() {
            pick = Some(Pick::Add(what, on.clone()));
            ui.close();
        }
    }
    pick
}

/// `text` in lines of a node.
fn wrapped(text: &str) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for word in text.split_whitespace() {
        match out.last_mut() {
            Some(line) if line.chars().count() + word.chars().count() < WIDTH => {
                line.push(' ');
                line.push_str(word);
            }
            _ => out.push(word.to_owned()),
        }
    }
    if out.len() > LINES {
        out.truncate(LINES);
        out[LINES - 1].push('…');
    }
    out
}

/// The branches of a node a pin is drawn for.
fn branches(d: &Dialogue, i: usize) -> Vec<Option<usize>> {
    let n = &d.nodes[i];
    if n.kind == KIND_CHOICE {
        let used = |o: usize| {
            d.option_label(i, o).is_some() || n.children.get(o).copied().flatten().is_some()
        };
        let mut out: Vec<Option<usize>> = PLAYER_OPTIONS
            .into_iter()
            .filter(|&o| used(o))
            .map(Some)
            .collect();
        let full = out.len() == PLAYER_OPTIONS.len();
        if run::timed(d, i) || used(OPTION_TIMEOUT) {
            out.push(Some(OPTION_TIMEOUT));
        }
        if !full {
            out.push(None);
        }
        return out;
    }
    if n.children.len() == 2 && Test::of(n).is_some() {
        // The met branch first, as a condition is read.
        return vec![Some(1), Some(0)];
    }
    (0..n.children.len()).map(Some).collect()
}

impl DialogueView {
    fn graph_node(&self, i: usize) -> Node {
        let d = &self.dialogue;
        let n = &d.nodes[i];
        let (title, color, lines) = match n.kind {
            KIND_LINE => {
                let speaker = n.word(LINE_SPEAKER).unwrap_or(0);
                let color = if speaker == 1 { PLAYER } else { NPC };
                let words = self.words(i);
                let lines = match &words {
                    Some(text) => wrapped(text),
                    None => vec![self.event_of(i)],
                };
                (self.who(speaker), color, lines)
            }
            KIND_CHOICE => (tr("dialogue.choice").to_owned(), CHOICE, Vec::new()),
            KIND_END => (tr("dialogue.end").to_owned(), END, Vec::new()),
            _ => (self.logic_text(i), LOGIC, Vec::new()),
        };
        let mut node = Node::new(NodeId(i as u64), format!("#{i}  {title}"));
        node.header_color = color;
        node.lines = lines;
        if n.kind == KIND_LINE {
            node.subtitle = self.event_of(i);
        }
        if n.kind == KIND_CHOICE {
            let seconds = f32::from_bits(n.word(0).unwrap_or(0));
            if seconds >= 0.0 {
                node.subtitle = trf("dialogue.seconds", &[("s", &seconds)]);
            }
        }
        node.inputs.push(Pin::new("", 0));
        for branch in &self.canvas.branches[i] {
            node.outputs.push(match branch {
                None => Pin::new(tr("dialogue.add_option_pin"), 0)
                    .color(Color32::from_rgb(120, 170, 120))
                    .tooltip(tr("dialogue.add_option_hint")),
                Some(b) => {
                    let label = match n.kind {
                        KIND_CHOICE if *b == OPTION_TIMEOUT => {
                            tr("dialogue.place.timeout").to_owned()
                        }
                        KIND_CHOICE => {
                            let text = self.branch_label(i, *b);
                            let short: String = text.chars().take(WIDTH).collect();
                            format!("{}: {short}", place_name(*b))
                        }
                        _ if n.children.len() == 2 => tr(if *b == 1 {
                            "dialogue.met"
                        } else {
                            "dialogue.otherwise"
                        })
                        .to_owned(),
                        _ => String::new(),
                    };
                    Pin::new(label, 0).set(n.children.get(*b).copied().flatten().is_some())
                }
            });
        }
        if i == 0 {
            node.badges.push(Badge {
                text: tr("dialogue.start_badge").to_owned(),
                color: Color32::from_rgb(120, 190, 120),
                tooltip: tr("dialogue.start_hint").to_owned(),
            });
        }
        let mut issues = self.issues.iter().filter(|x| x.node == Some(i)).peekable();
        if let Some(first) = issues.peek() {
            let color = match first.level {
                Level::Error => Color32::from_rgb(220, 80, 70),
                Level::Warning => Color32::from_rgb(225, 170, 60),
                Level::Note => Color32::from_rgb(120, 150, 190),
            };
            node.badges.push(Badge {
                text: "!".to_owned(),
                color,
                tooltip: issues
                    .map(|x| x.text.as_str())
                    .collect::<Vec<_>>()
                    .join("\n"),
            });
        }
        node.ghost = !self.reached.get(i).copied().unwrap_or(true);
        node
    }

    fn rebuild_graph(&mut self) {
        let n = self.dialogue.nodes.len();
        self.canvas.branches = (0..n).map(|i| branches(&self.dialogue, i)).collect();
        let nodes: Vec<Node> = (0..n).map(|i| self.graph_node(i)).collect();
        let mut wires = Vec::new();
        for (i, node) in nodes.iter().enumerate() {
            for (pin, branch) in self.canvas.branches[i].iter().enumerate() {
                let to = branch.and_then(|b| self.dialogue.nodes[i].children.get(b).copied());
                let Some(to) = to.flatten().filter(|&t| t < n) else {
                    continue;
                };
                let mut wire = Wire::new((NodeId(i as u64), pin), (NodeId(to as u64), 0));
                wire.color = node.header_color.gamma_multiply(1.6);
                if *branch == Some(OPTION_TIMEOUT) && self.dialogue.nodes[i].kind == KIND_CHOICE {
                    wire.style = WireStyle::Dashed;
                }
                wires.push(wire);
            }
        }
        let old = std::mem::take(&mut self.canvas.shown);
        let keep = !self.canvas.arrange && old.nodes.len() == n;
        self.canvas.shown = Graph {
            nodes,
            wires,
            comments: Vec::new(),
        };
        if keep {
            for (node, was) in self.canvas.shown.nodes.iter_mut().zip(&old.nodes) {
                node.pos = was.pos;
            }
        } else {
            let first = old.nodes.is_empty() || self.canvas.arrange;
            let at = node_graph::layered(&self.canvas.shown, None, &LayoutOptions::default());
            for node in &mut self.canvas.shown.nodes {
                if let Some(p) = at.get(&node.id) {
                    node.pos = *p;
                }
            }
            if first {
                self.canvas.opened = true;
            } else {
                self.canvas
                    .view
                    .set_selection([NodeId(self.selected as u64)]);
                self.canvas.view.frame_selection();
            }
        }
        self.canvas
            .view
            .set_selection([NodeId(self.selected as u64)]);
        self.canvas.stale = false;
        self.canvas.arrange = false;
    }

    /// The branch output `pin` of node `node` stands for.
    fn branch_of(&self, node: NodeId, pin: usize) -> Option<Option<usize>> {
        self.canvas.branches.get(node.0 as usize)?.get(pin).copied()
    }

    pub(super) fn show_graph(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        if self.canvas.stale || self.canvas.shown.nodes.len() != self.dialogue.nodes.len() {
            self.rebuild_graph();
        }
        if self
            .canvas
            .view
            .selection()
            .iter()
            .all(|n| n.0 as usize != self.selected)
        {
            self.canvas
                .view
                .set_selection([NodeId(self.selected as u64)]);
        }
        ui.horizontal_wrapped(|ui| {
            for what in What::ALL {
                if ui
                    .button(tr(what.key()))
                    .on_hover_text(tr("dialogue.add_after_hint"))
                    .clicked()
                {
                    self.add_after_selected(what);
                }
            }
            ui.weak(tr("dialogue.graph_hint"));
        });
        if self.canvas.opened {
            self.canvas.open_view(ui.available_size());
        }
        let mut pick = None;
        let d = &self.dialogue;
        let branches = &self.canvas.branches;
        let mut menu = |ui: &mut egui::Ui, target: ContextTarget| match target {
            ContextTarget::Canvas(_) | ContextTarget::Comment(_) => {
                pick = add_menu(ui, None);
                ui.separator();
                if ui.button(tr("dialogue.arrange")).clicked() {
                    pick = Some(Pick::Arrange);
                    ui.close();
                }
                if ui.button(tr("dialogue.frame_all")).clicked() {
                    pick = Some(Pick::FrameAll);
                    ui.close();
                }
            }
            ContextTarget::Node(id) => {
                let i = id.0 as usize;
                let Some(n) = d.nodes.get(i) else { return };
                match n.kind {
                    KIND_CHOICE => {
                        if branches[i].contains(&None)
                            && ui.button(tr("dialogue.add_option")).clicked()
                        {
                            pick = Some(Pick::Option(i));
                            ui.close();
                        }
                    }
                    KIND_END => {}
                    _ => {
                        ui.weak(tr("dialogue.add_after"));
                        let on = branches[i].first().copied().flatten().map(|b| on(i, b));
                        pick = add_menu(ui, on);
                    }
                }
                if i == 0 {
                    ui.separator();
                    ui.weak(tr("dialogue.add_before_start"));
                    let start = Place {
                        node: "start".into(),
                        branch: 0,
                    };
                    pick = add_menu(ui, Some(start)).or(pick.take());
                }
                if n.kind != KIND_END {
                    ui.separator();
                    if ui.button(tr("dialogue.remove_node")).clicked() {
                        pick = Some(Pick::Remove(i));
                        ui.close();
                    }
                }
            }
            ContextTarget::Pin(at) if at.output => {
                let i = at.node.0 as usize;
                match branches.get(i).and_then(|b| b.get(at.pin)).copied() {
                    Some(Some(b)) => {
                        ui.weak(tr("dialogue.add_here"));
                        pick = add_menu(ui, Some(on(i, b)));
                        ui.separator();
                        if ui.button(tr("dialogue.to_end")).clicked() {
                            pick = Some(Pick::ToEnd(i, b));
                            ui.close();
                        }
                        if d.nodes[i].kind == KIND_CHOICE
                            && b != OPTION_TIMEOUT
                            && ui.button(tr("dialogue.remove_option")).clicked()
                        {
                            pick = Some(Pick::RemoveOption(i, b));
                            ui.close();
                        }
                    }
                    Some(None) if ui.button(tr("dialogue.add_option")).clicked() => {
                        pick = Some(Pick::Option(i));
                        ui.close();
                    }
                    Some(None) | None => {}
                }
            }
            ContextTarget::Pin(_) | ContextTarget::Wire(_) => {
                ui.weak(tr("dialogue.wire_hint"));
            }
        };
        let response = self.canvas.view.show(ui, &mut self.canvas.shown, &mut menu);
        if let Some(pick) = pick {
            self.pick(pick, edit);
        }
        for event in response.events {
            match event {
                GraphEvent::Connect { from, to } => {
                    let (i, to) = (from.node.0 as usize, to.node.0 as usize);
                    match self.branch_of(from.node, from.pin) {
                        Some(Some(b)) => self.link(i, b, to, edit),
                        Some(None) => self.form = Some(Form::option(i, Some(to))),
                        None => {}
                    }
                }
                GraphEvent::Disconnect { wire } => {
                    let from = self.canvas.shown.wires.get(wire).map(|w| w.from);
                    if let Some((node, pin)) = from
                        && let Some(Some(b)) = self.branch_of(node, pin)
                    {
                        self.pick(Pick::ToEnd(node.0 as usize, b), edit);
                    }
                }
                GraphEvent::Delete(nodes) => {
                    let edits: Vec<TreeEdit> = nodes
                        .iter()
                        .map(|n| n.0 as usize)
                        .filter(|&i| self.dialogue.nodes[i].kind != KIND_END)
                        .map(|i| TreeEdit::Remove {
                            node: i.into(),
                            to: None,
                        })
                        .collect();
                    if !edits.is_empty() {
                        let label = trf("dialogue.op_tree", &[("name", &self.dref.name)]);
                        self.change(edits, label, edit);
                    }
                }
                GraphEvent::Selection(nodes) => {
                    if let Some(n) = nodes.last() {
                        self.selected = n.0 as usize;
                    }
                }
                GraphEvent::Activate(n) => self.selected = n.0 as usize,
                _ => {}
            }
        }
    }

    fn pick(&mut self, pick: Pick, edit: &mut Option<Edit>) {
        match pick {
            Pick::Add(what, on) => self.form = Some(Form::new(what, on)),
            Pick::Option(choice) => self.form = Some(Form::option(choice, None)),
            Pick::Remove(i) => self.remove_node(i, edit),
            Pick::RemoveOption(choice, slot) => self.remove_option(choice, slot, edit),
            Pick::ToEnd(i, b) => {
                if let Some(end) = self.dialogue.nodes.iter().position(|n| n.kind == KIND_END)
                    && self.dialogue.nodes[i].children.get(b) != Some(&Some(end))
                {
                    self.link(i, b, end, edit);
                }
            }
            Pick::Arrange => {
                self.canvas.stale = true;
                self.canvas.arrange = true;
            }
            Pick::FrameAll => self.canvas.view.frame_all(),
        }
    }

    /// Opens the form of a new node on the first branch of the selected one.
    pub(super) fn add_after_selected(&mut self, what: What) {
        let i = self.selected;
        let place = match self.dialogue.nodes.get(i) {
            Some(n) if n.kind == KIND_END => None,
            Some(_) => branches(&self.dialogue, i)
                .first()
                .copied()
                .flatten()
                .map(|b| on(i, b)),
            None => None,
        };
        self.form = Some(Form::new(what, place));
    }

    fn link(&mut self, node: usize, branch: usize, to: usize, edit: &mut Option<Edit>) {
        let label = trf("dialogue.op_link", &[("node", &node), ("branch", &branch)]);
        let link = TreeEdit::Link {
            from: on(node, branch),
            to: to.into(),
        };
        self.change(vec![link], label, edit);
    }

    pub(super) fn remove_node(&mut self, i: usize, edit: &mut Option<Edit>) {
        let label = trf("dialogue.op_remove", &[("node", &i)]);
        let remove = TreeEdit::Remove {
            node: i.into(),
            to: None,
        };
        self.change(vec![remove], label, edit);
    }

    pub(super) fn remove_option(&mut self, i: usize, slot: usize, edit: &mut Option<Edit>) {
        let Some(place) = PLAYER_OPTIONS.iter().position(|&o| o == slot) else {
            return;
        };
        let label = trf("dialogue.op_remove_option", &[("node", &i)]);
        let remove = TreeEdit::RemoveOption {
            choice: i.into(),
            place,
        };
        self.change(vec![remove], label, edit);
    }

    /// A condition, an assignment or a flag in words.
    pub(super) fn logic_text(&self, i: usize) -> String {
        let n = &self.dialogue.nodes[i];
        let Some(t) = Test::of(n) else {
            return match n.word(0) {
                Some(flag) => match flag.checked_sub(variables::FLAG_BASE) {
                    Some(f) if f < variables::FLAGS => trf("dialogue.sets_flag", &[("flag", &f)]),
                    _ => doctor_toolkit::resource::dlg::summary(&self.dialogue, i),
                },
                None => doctor_toolkit::resource::dlg::summary(&self.dialogue, i),
            };
        };
        let value = match t.value_type {
            0 => tr(if t.raw_value & 0xFF != 0 {
                "dialogue.yes"
            } else {
                "dialogue.no"
            })
            .to_owned(),
            1 => (t.raw_value as i32).to_string(),
            _ => f32::from_bits(t.raw_value).to_string(),
        };
        let name = super::variable_name(t.variable);
        match n.kind {
            0x24 => format!("{name} := {value}"),
            3 => format!("{name} ≠ {value}?"),
            4 => format!("{name} < {value}?"),
            5 => format!("{name} > {value}?"),
            _ => format!("{name} = {value}?"),
        }
    }
}

fn on(node: usize, branch: usize) -> Place {
    Place {
        node: node.into(),
        branch,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn long_words_are_cut() {
        assert_eq!(wrapped("one two"), ["one two"]);
        let many = wrapped(&"word ".repeat(100));
        assert_eq!(many.len(), LINES);
        assert!(many[LINES - 1].ends_with('…'));
    }
}
