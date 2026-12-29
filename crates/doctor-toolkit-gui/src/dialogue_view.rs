//! Dialogue editor (`dlg`): the conversation as a graph, as a text and as the
//! list of its nodes, with speakers, texts, speech and subtitles, and played
//! with answers; edits go to the workspace (undo with Ctrl+Z).
//!
//! What is done to the tree is an edit of [`doctor_toolkit::dialogue::edit`],
//! the same the command line and the MCP server make. The game-wide lookups (chatter sets, speech banks, archive listings,
//! SimGroup users, string tables) are read once per game into a
//! [`Catalog`] shared by every dialogue view; what the workspace changes is
//! read again.

pub(crate) mod form;
mod graph;
mod play;
mod talk;

use std::any::Any;
use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use doctor_toolkit::dialogue::check::{Issue, Level};
use doctor_toolkit::dialogue::edit::{self, Editor, TreeEdit, Voices};
use doctor_toolkit::dialogue::{
    self, Catalog, DialogueRef, Hit, Recording, Speaking, SpeechLine, check, read, variables,
};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::chv::event_hash;
use doctor_toolkit::resource::dlg::{
    self, Dialogue, KIND_ASSIGN, KIND_CHOICE, KIND_END, KIND_LINE, KIND_SET_FLAG, KIND_SET_FLAG_B,
    LINE_ANIM_LISTENER, LINE_ANIM_SPEAKER, LINE_EVENT, LINE_SPEAKER, NONE, OPTION_TIMEOUT,
    PLAYER_OPTIONS, TYPE_DLG, Test,
};
use doctor_toolkit::resource::lh2::StringTable;
use doctor_toolkit::resource::speech;
use doctor_toolkit::workspace::{FileKey, Workspace};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::{Color32, RichText};

use crate::views::{
    Carried, ResourceViewer, ViewAction, ViewContext, ViewEntry, ViewSource, VoiceRequest, merge,
    merge_list,
};

pub const VIEW: ViewEntry = ViewEntry {
    id: "dialogue",
    load,
};

/// Candidates whose full subtitle table is read for a line.
const READ_CANDIDATES: usize = 3;
/// Candidates listed for a line.
const SHOW_CANDIDATES: usize = 8;

/// The catalog of the open game, built on first use.
static CATALOG: Mutex<Option<(PathBuf, Arc<Catalog>)>> = Mutex::new(None);

/// The lookups of the game with the workspace as it is.
pub(crate) fn catalog(game: &GameInstance, ws: Option<&Workspace>) -> Result<Arc<Catalog>, String> {
    let mut slot = CATALOG
        .lock()
        .map_err(|_| "catalog lock poisoned".to_owned())?;
    let c = match slot.as_ref() {
        Some((root, c)) if root == game.root() => {
            if c.is_current(game, ws) {
                return Ok(c.clone());
            }
            c.updated(game, ws)
        }
        _ => Catalog::build_with(game, ws, &|_, _| {}),
    };
    let c = Arc::new(c.map_err(|e| e.to_string())?);
    *slot = Some((game.root().to_owned(), c.clone()));
    Ok(c)
}

/// How the conversation is shown.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mode {
    Graph,
    Text,
    List,
    Play,
}

impl Mode {
    const ALL: [Mode; 4] = [Mode::Graph, Mode::Text, Mode::List, Mode::Play];

    fn slug(self) -> &'static str {
        match self {
            Self::Graph => "graph",
            Self::Text => "text",
            Self::List => "list",
            Self::Play => "play",
        }
    }

    fn title(self) -> &'static str {
        tr(match self {
            Self::Graph => "dialogue.mode.graph",
            Self::Text => "dialogue.mode.text",
            Self::List => "dialogue.mode.list",
            Self::Play => "dialogue.mode.play",
        })
    }
}

/// Where option `slot` of a choice stands on the screen.
fn place_name(slot: usize) -> &'static str {
    match PLAYER_OPTIONS.iter().position(|&o| o == slot) {
        Some(0) => tr("dialogue.place.left"),
        Some(1) => tr("dialogue.place.right"),
        Some(2) => tr("dialogue.place.bottom"),
        Some(_) => tr("dialogue.place.top"),
        None => tr("dialogue.place.timeout"),
    }
}

/// The number of a variable of the conversation and what is known about it.
fn variable_name(variable: u32) -> String {
    let key = match variable {
        0x0E => "dialogue.var.met",
        0x0C..=0x12 => {
            let flag = variable - variables::FIRST_FLAG;
            return format!(
                "{variable:#04x} {}",
                trf("dialogue.var.flag", &[("flag", &flag)])
            );
        }
        0x23 => "dialogue.var.result1",
        0x27 => "dialogue.var.result2",
        0x24 => "dialogue.var.result3",
        0x49 => "dialogue.var.opening",
        0x30 => "dialogue.var.timer",
        0x31 => "dialogue.var.timer_stop",
        variables::CITY => "dialogue.var.city",
        _ => return format!("{variable:#04x}"),
    };
    format!("{variable:#04x} {}", tr(key))
}

/// Chooses one of `list`; what is known about each is said.
fn variable_combo(ui: &mut egui::Ui, variable: &mut u32, list: &[u32]) -> bool {
    let before = *variable;
    egui::ComboBox::from_id_salt("variable")
        .width(260.0)
        .selected_text(variable_name(*variable))
        .show_ui(ui, |ui| {
            for &v in list {
                ui.selectable_value(variable, v, variable_name(v));
            }
        });
    *variable != before
}

/// One row of the tree outline.
struct Row {
    depth: usize,
    node: usize,
    /// How the parent reaches it (`true`, option text, ...).
    branch: String,
    /// Already shown above: a link, not expanded again.
    link: bool,
}

/// What the view asks for after a click.
enum Edit {
    /// Record the dialogue as edited.
    Save(String),
    Apply(String, crate::views::WorkspaceEdit),
    Open(usize, usize),
    Ask(ViewAction),
}

/// A field whose text can differ from what is recorded.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
enum Slot {
    /// The speech event of a line.
    Event(usize),
    /// The label of an option of a choice.
    Label(usize, usize),
    /// The text of a label in a language.
    Text { lang: String, label: String },
    /// The subtitle of a speech file in a language.
    Subtitle { lang: String, entry: String },
}

impl Slot {
    /// Whether two texts of the field mean the same.
    fn same(&self, a: &str, b: &str) -> bool {
        match self {
            Self::Event(_) => parse_event(a) == parse_event(b),
            _ => a == b,
        }
    }
}

/// What was typed into a field, and what it showed before.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Typed {
    base: String,
    text: String,
}

/// Edits that are not recorded: the tree and the fields.
struct Draft {
    base: Dialogue,
    mine: Dialogue,
    typed: HashMap<Slot, Typed>,
}

pub struct DialogueView {
    catalog: Arc<Catalog>,
    dref: DialogueRef,
    /// The data of the resource as recorded, and the dialogue in it.
    data: Vec<u8>,
    saved: Dialogue,
    dialogue: Dialogue,
    ws_dir: Option<PathBuf>,
    game_root: PathBuf,
    /// `(code, one-language table)` as the workspace has them.
    languages: Vec<(String, StringTable)>,
    lang: usize,
    /// Streams of the SimGroups that start the dialogue.
    near: Vec<usize>,
    /// Subtitle tables of the best candidates, as the workspace has them.
    subtitles: HashMap<String, StringTable>,
    /// Archive entries the workspace changes.
    changed_files: HashSet<String>,
    rows: Vec<Row>,
    selected: usize,
    /// The fields with a text that is not recorded, of every node and
    /// language.
    typed: HashMap<Slot, Typed>,
    /// A number is being dragged or typed: the operation that records it
    /// when that is over.
    pending: Option<String>,
    editing: bool,
    /// Why the last edit could not be handed over.
    error: Option<String>,
    search: String,
    hits: Vec<Hit>,
    /// How it is shown; the graph in a tab, the text elsewhere when the user
    /// did not choose.
    mode: Option<Mode>,
    canvas: graph::Canvas,
    play: play::Play,
    /// The open form of a new node.
    form: Option<form::Form>,
    /// The chatter sets of the player and of the characters.
    voices: [Vec<Speaking>; 2],
    /// What [`Catalog::check`] says about the dialogue as edited.
    issues: Vec<Issue>,
    /// The nodes the conversation can get to.
    reached: Vec<bool>,
    /// The node to select when the recorded edit is shown.
    select_next: Option<usize>,
    /// The node the text scrolls to.
    scroll_to: Option<usize>,
}

fn load(source: &mut ViewSource<'_>) -> Option<Box<dyn ResourceViewer>> {
    if source.type_id != TYPE_DLG {
        return None;
    }
    let data = source.data(source.index).ok()?;
    let dialogue = Dialogue::parse(&data).ok()?;
    let catalog = match catalog(source.game, source.workspace) {
        Ok(c) => c,
        Err(error) => {
            eprintln!("dialogue catalog: {error}");
            return None;
        }
    };
    let dref = catalog
        .dialogues
        .iter()
        .find(|d| d.stream == source.stream_index && d.resource == source.index)
        .cloned()
        .unwrap_or(DialogueRef {
            stream: source.stream_index,
            resource: source.index,
            name: source.game.streams()[source.stream_index].stream_name(),
        });
    let ws = source.workspace;
    let languages = dialogue::language_strings(source.game, ws, &catalog.languages);
    let near = catalog.user_streams(&dref);
    let changed_files: HashSet<String> = ws
        .map(|w| {
            w.file_changes()
                .filter_map(|c| match &c.key {
                    FileKey::Archive(name) => Some(name.clone()),
                    FileKey::Loose(_) => None,
                })
                .collect()
        })
        .unwrap_or_default();
    let mut subtitles = HashMap::new();
    let usages = catalog.usages_of(&dref);
    for node in &dialogue.nodes {
        if node.kind != KIND_LINE {
            continue;
        }
        let event = node.word(LINE_EVENT).unwrap_or(0);
        let speaker = node.word(LINE_SPEAKER).unwrap_or(0);
        // What the speaker's own chatter set says comes first.
        for (k, line) in catalog
            .said(usages, speaker, event)
            .into_iter()
            .chain(catalog.candidates(event, speaker, &near))
            .enumerate()
        {
            let Some(entry) = line.entries.first() else {
                continue;
            };
            if (k < READ_CANDIDATES || changed_files.contains(entry))
                && !subtitles.contains_key(entry)
                && let Ok(Some(table)) = catalog.subtitles_of(source.game, ws, entry)
            {
                subtitles.insert(entry.clone(), table);
            }
        }
    }
    let voices = [1, 2].map(|speaker| catalog.speaking(source.game, usages, speaker));
    let mut view = DialogueView {
        catalog,
        dref,
        data,
        saved: dialogue.clone(),
        dialogue,
        ws_dir: ws.map(|w| w.dir().to_owned()),
        game_root: source.game.root().to_owned(),
        languages,
        lang: 0,
        near,
        subtitles,
        changed_files,
        rows: Vec::new(),
        selected: 0,
        typed: HashMap::new(),
        pending: None,
        editing: false,
        error: None,
        search: String::new(),
        hits: Vec::new(),
        mode: None,
        canvas: graph::Canvas::default(),
        play: play::Play::default(),
        form: None,
        voices,
        issues: Vec::new(),
        reached: Vec::new(),
        select_next: None,
        scroll_to: None,
    };
    view.refresh();
    view.preset();
    Some(Box::new(view))
}

/// Whose voice it is: the title of the core has no name of the player.
fn voice_name(speaker: u32, title: &str) -> String {
    match speaker {
        1 => format!("{} ({title})", tr("dialogue.player")),
        _ => title.to_owned(),
    }
}

fn recording_key(recording: Recording) -> &'static str {
    match recording {
        Recording::Recorded => "dialogue.voice_recorded",
        Recording::Silence => "dialogue.voice_silence",
        Recording::NoFile => "dialogue.voice_no_file",
        Recording::NoLine => "dialogue.voice_no_line",
    }
}

fn pick_recording() -> Option<PathBuf> {
    rfd::FileDialog::new()
        .add_filter(tr("sound.filter"), &["wav", "wave", "mp3", "ogg", "flac"])
        .pick_file()
}

/// State kept across reloads.
struct Kept {
    selected: usize,
    lang: usize,
    search: String,
    hits: Vec<Hit>,
    mode: Option<Mode>,
    canvas: graph::Canvas,
    start: std::collections::BTreeMap<u32, u32>,
}

impl DialogueView {
    /// What is made from the tree is made again: it changed.
    fn refresh(&mut self) {
        self.rows = self.outline();
        self.reached = check::reached(&self.dialogue);
        self.issues = self
            .catalog
            .check(&self.dref, &self.dialogue, &self.languages);
        self.canvas.stale = true;
        // Its nodes may have other numbers now.
        self.play.run = None;
    }

    /// Makes changes of the tree: at once when they are of the tree alone,
    /// else (new texts, new words) as an edit of the workspace.
    fn try_change(
        &mut self,
        edits: Vec<TreeEdit>,
        label: String,
        voices: Voices,
    ) -> Result<Edit, String> {
        let labels_typed = |view: &Self, choice: usize| {
            view.typed
                .keys()
                .any(|s| matches!(s, Slot::Label(n, _) if *n == choice))
        };
        for edit in &edits {
            if let TreeEdit::RemoveOption {
                choice: edit::NodeName::Number(n),
                ..
            } = edit
                && labels_typed(self, *n)
            {
                return Err(tr("dialogue.save_first").to_owned());
            }
        }
        let count = self.dialogue.nodes.len();
        let mut n = 0;
        let mut fresh = |_: &str| {
            n += 1;
            format!("doctor_new_{n}")
        };
        let mut editor = Editor::new(self.dialogue.clone(), &mut fresh);
        for edit in &edits {
            editor.edit(edit).map_err(|e| e.to_string())?;
        }
        let now: Vec<Option<usize>> = (0..count).map(|i| editor.at(&i.into()).ok()).collect();
        let selected = editor
            .named()
            .get("new")
            .copied()
            .or(now.get(self.selected).copied().flatten())
            .unwrap_or(0);
        if editor.strings.is_empty() && editor.lines.is_empty() && editor.records.is_empty() {
            self.dialogue = editor.tree;
            self.move_fields(|n, o| Some(((*now.get(n)?)?, o)));
            self.selected = selected;
            return Ok(Edit::Save(label));
        }
        // The rest is recorded with the tree as the workspace has it.
        let typed = self
            .typed
            .keys()
            .any(|s| matches!(s, Slot::Event(_) | Slot::Label(..)));
        if self.dialogue != self.saved || typed {
            return Err(tr("dialogue.save_first").to_owned());
        }
        self.select_next = Some(selected);
        let (catalog, dref) = (self.catalog.clone(), self.dref.clone());
        Ok(Edit::Apply(
            label,
            Box::new(move |game, ws| {
                edit::apply(game, ws, &catalog, &dref, &edits, &voices).map(|_| ())
            }),
        ))
    }

    /// [`Self::try_change`], with the error shown in the header.
    fn change(&mut self, edits: Vec<TreeEdit>, label: String, edit: &mut Option<Edit>) {
        match self.try_change(edits, label, Voices::new()) {
            Ok(done) => *edit = Some(done),
            Err(error) => self.error = Some(error),
        }
    }

    /// Who speaks: the name of the character when it is one.
    fn who(&self, speaker: u32) -> String {
        if speaker == 1 {
            return tr("dialogue.player").to_owned();
        }
        self.catalog
            .character_name(self.catalog.usages_of(&self.dref))
            .unwrap_or_else(|| tr("dialogue.npc").to_owned())
    }

    /// The words of an event said by a speaker, in the chosen language.
    fn words_of(&self, speaker: u32, event: u32) -> Option<String> {
        let line = self
            .catalog
            .said(self.catalog.usages_of(&self.dref), speaker, event)?;
        self.subtitle(line.entries.first()?)
    }

    fn words(&self, node: usize) -> Option<String> {
        let n = &self.dialogue.nodes[node];
        self.words_of(n.word(LINE_SPEAKER)?, n.word(LINE_EVENT)?)
    }

    fn event_of(&self, node: usize) -> String {
        let event = self.dialogue.nodes[node].word(LINE_EVENT).unwrap_or(0);
        self.catalog.event_name(event)
    }

    /// [`Self::caption`], cut to fit a list.
    fn short_caption(&self, node: usize) -> String {
        let c = self.caption(node);
        if c.chars().count() > 50 {
            c.chars().take(50).collect::<String>() + "…"
        } else {
            c
        }
    }

    /// `DOCTOR_TOOLKIT_GUI_DIALOGUE=mode=<graph|text|list|play>,select=<node>,
    /// lang=<code>,search=<text>,answers=<left+right+…>,new=<line|choice>`
    /// presets the view for screenshots.
    fn preset(&mut self) {
        let Ok(spec) = std::env::var("DOCTOR_TOOLKIT_GUI_DIALOGUE") else {
            return;
        };
        for part in spec.split(',') {
            match part.split_once('=') {
                Some(("select", n)) => {
                    if let Ok(n) = n.parse::<usize>() {
                        self.selected = n.min(self.dialogue.nodes.len().saturating_sub(1));
                    }
                }
                Some(("lang", code)) => {
                    if let Some(k) = self.languages.iter().position(|(c, _)| c == code) {
                        self.lang = k;
                        self.refresh();
                    }
                }
                Some(("mode", m)) => {
                    self.mode = Mode::ALL.into_iter().find(|x| x.slug() == m);
                }
                Some(("answers", list)) => self.play_answers(list),
                Some(("new", what)) => {
                    self.add_after_selected(if what == "choice" {
                        form::What::Choice
                    } else {
                        form::What::Line
                    });
                }
                Some(("search", q)) => {
                    self.search = q.to_owned();
                    self.run_search();
                }
                _ => {}
            }
        }
    }

    fn strings(&self) -> Option<&StringTable> {
        self.languages.get(self.lang).map(|(_, t)| t)
    }

    fn lang_code(&self) -> &str {
        self.languages
            .get(self.lang)
            .map_or("en", |(c, _)| c.as_str())
    }

    fn text_of(&self, name: &str) -> Option<String> {
        dialogue::lookup(self.strings()?, name)
    }

    fn candidates(&self, node: usize) -> Vec<&SpeechLine> {
        let n = &self.dialogue.nodes[node];
        self.catalog.candidates(
            n.word(LINE_EVENT).unwrap_or(0),
            n.word(LINE_SPEAKER).unwrap_or(0),
            &self.near,
        )
    }

    /// Subtitle of a speech file in the chosen language: the workspace
    /// version when read, else the game's English one.
    fn subtitle(&self, entry: &str) -> Option<String> {
        if let Some(table) = self.subtitles.get(entry) {
            let col = speech::language_column(table, self.lang_code())
                .or_else(|| speech::language_column(table, "en"))?;
            return table.strings.get(col)?.first().cloned();
        }
        self.catalog.subtitles.get(entry).cloned()
    }

    /// Short text of a node for the outline.
    fn caption(&self, i: usize) -> String {
        let d = &self.dialogue;
        let node = &d.nodes[i];
        match node.kind {
            KIND_LINE => {
                let event = self.catalog.event_name(node.word(LINE_EVENT).unwrap_or(0));
                let speaker = node.word(LINE_SPEAKER).unwrap_or(0);
                let who = self.who(speaker);
                let text = self.words(i).map(|t| format!(" “{t}”")).unwrap_or_default();
                format!("{who}: {event}{text}")
            }
            KIND_CHOICE => {
                let timeout = f32::from_bits(node.word(0).unwrap_or(0));
                if timeout > 0.0 {
                    trf("dialogue.choice_timeout", &[("s", &timeout)])
                } else {
                    tr("dialogue.choice").to_owned()
                }
            }
            KIND_END => tr("dialogue.end").to_owned(),
            _ => self.logic_text(i),
        }
    }

    fn branch_label(&self, parent: usize, slot: usize) -> String {
        let node = &self.dialogue.nodes[parent];
        match node.kind {
            KIND_CHOICE => {
                let label = self.dialogue.option_label(parent, slot);
                match label {
                    Some(l) => self.text_of(l).unwrap_or_else(|| l.to_owned()),
                    None => place_name(slot).to_owned(),
                }
            }
            _ if node.children.len() == 2 && Test::of(node).is_some() => tr(if slot == 1 {
                "dialogue.met"
            } else {
                "dialogue.otherwise"
            })
            .to_owned(),
            _ if node.children.len() > 1 => format!("{slot}"),
            _ => String::new(),
        }
    }

    /// The tree from node 0, depth first; nodes seen before become links,
    /// nodes nothing reaches are listed at the end.
    fn outline(&self) -> Vec<Row> {
        let n = self.dialogue.nodes.len();
        let mut rows = Vec::new();
        let mut seen = vec![false; n];
        let mut stack = vec![(0usize, 0usize, String::new())];
        let mut roots: Vec<usize> = Vec::new();
        loop {
            while let Some((node, depth, branch)) = stack.pop() {
                if node >= n {
                    continue;
                }
                if seen[node] {
                    rows.push(Row {
                        depth,
                        node,
                        branch,
                        link: true,
                    });
                    continue;
                }
                seen[node] = true;
                rows.push(Row {
                    depth,
                    node,
                    branch,
                    link: false,
                });
                let kids = &self.dialogue.nodes[node].children;
                // A single branch continues at the same depth: lines read
                // like a script.
                let next_depth = if kids.len() > 1 { depth + 1 } else { depth };
                for (k, child) in kids.iter().enumerate().rev() {
                    if let Some(c) = child {
                        stack.push((*c, next_depth, self.branch_label(node, k)));
                    }
                }
            }
            match (0..n).find(|&i| !seen[i] && !roots.contains(&i)) {
                Some(i) => {
                    roots.push(i);
                    stack.push((i, 0, tr("dialogue.unreachable").to_owned()));
                }
                None => break,
            }
        }
        rows
    }

    /// What `slot` shows when nothing is typed into it; `None` when there is
    /// no such field.
    fn current(&self, slot: &Slot) -> Option<String> {
        match slot {
            Slot::Event(node) => self
                .dialogue
                .nodes
                .get(*node)
                .filter(|n| n.kind == KIND_LINE)
                .map(|n| self.catalog.event_name(n.word(LINE_EVENT).unwrap_or(0))),
            Slot::Label(node, option) => self
                .dialogue
                .nodes
                .get(*node)
                .filter(|n| n.kind == KIND_CHOICE)
                .map(|_| self.dialogue.option_label(*node, *option))
                .map(|l| l.unwrap_or("").to_owned()),
            Slot::Text { lang, label } => {
                let (_, table) = self.languages.iter().find(|(c, _)| c == lang)?;
                Some(dialogue::lookup(table, label).unwrap_or_default())
            }
            Slot::Subtitle { lang, entry } => {
                let table = self.subtitles.get(entry)?;
                let column = speech::language_column(table, lang)?;
                Some(table.strings.get(column)?.first()?.clone())
            }
        }
    }

    /// The text of a field: as typed, else what is recorded.
    fn shown(&self, slot: &Slot) -> String {
        match self.typed.get(slot) {
            Some(typed) => typed.text.clone(),
            None => self.current(slot).unwrap_or_default(),
        }
    }

    /// The field shows `text` now.
    fn put(&mut self, slot: Slot, text: String) {
        let current = self.current(&slot).unwrap_or_default();
        if slot.same(&text, &current) {
            self.typed.remove(&slot);
        } else {
            self.typed
                .entry(slot)
                .and_modify(|t| t.text.clone_from(&text))
                .or_insert(Typed {
                    base: current,
                    text,
                });
        }
    }

    /// The fields of nodes follow their nodes: `to` gives the new place of
    /// a node and an option, `None` when it is gone.
    fn move_fields(&mut self, to: impl Fn(usize, usize) -> Option<(usize, usize)>) {
        self.typed = std::mem::take(&mut self.typed)
            .into_iter()
            .filter_map(|(slot, typed)| {
                let slot = match slot {
                    Slot::Event(n) => Slot::Event(to(n, 0)?.0),
                    Slot::Label(n, o) => {
                        let (n, o) = to(n, o)?;
                        Slot::Label(n, o)
                    }
                    other => other,
                };
                Some((slot, typed))
            })
            .collect();
    }

    /// Changes the event of line `node` to what is typed.
    fn set_event(&mut self, node: usize) {
        let hash = parse_event(&self.shown(&Slot::Event(node)));
        if let Some(p) = self.dialogue.nodes[node].payload.as_mut() {
            p[LINE_EVENT] = hash;
        }
        self.typed.remove(&Slot::Event(node));
    }

    /// Changes the label of an option to what is typed.
    fn set_label(&mut self, node: usize, option: usize) -> Result<(), String> {
        let slot = Slot::Label(node, option);
        let label = self.shown(&slot);
        self.dialogue
            .set_option_label(node, option, label.trim())
            .map_err(|e| e.to_string())?;
        self.typed.remove(&slot);
        Ok(())
    }

    /// Records the text of a label in a language (adds the string when no
    /// table has it) or a subtitle.
    fn text_edit(&self, slot: &Slot) -> Option<(String, crate::views::WorkspaceEdit)> {
        let text = self.shown(slot);
        let catalog = self.catalog.clone();
        match slot {
            Slot::Text { lang, label } => {
                let (_, table) = self.languages.iter().find(|(c, _)| c == lang)?;
                let (lang, label) = (lang.clone(), label.clone());
                if dialogue::lookup(table, &label).is_none() {
                    return Some((
                        trf("dialogue.op_add_string", &[("name", &label)]),
                        Box::new(move |game, ws| add_string(&catalog, game, ws, &label, &text)),
                    ));
                }
                Some((
                    trf("dialogue.op_text", &[("name", &label), ("language", &lang)]),
                    Box::new(move |game, ws| {
                        dialogue::set_string(game, ws, &catalog.languages, &lang, &label, &text)
                            .map(|_| ())
                    }),
                ))
            }
            Slot::Subtitle { lang, entry } => {
                let short = entry.rsplit('\\').next().unwrap_or(entry);
                let label = trf(
                    "dialogue.op_subtitle",
                    &[("name", &short), ("language", lang)],
                );
                let (lang, entry) = (lang.clone(), entry.clone());
                Some((
                    label,
                    Box::new(move |game, ws| {
                        dialogue::set_subtitle(&catalog, game, ws, &entry, &lang, &text).map(|_| ())
                    }),
                ))
            }
            Slot::Event(_) | Slot::Label(..) => None,
        }
    }

    fn save(&mut self, label: String) -> Option<ViewAction> {
        match self.dialogue.to_bytes() {
            Ok(data) => {
                self.error = None;
                Some(ViewAction::SaveData { data, label })
            }
            Err(error) => {
                self.error = Some(error.to_string());
                None
            }
        }
    }

    /// Puts the edits of `draft` on this version of the dialogue.
    fn merge(&mut self, draft: Draft) -> Carried {
        let Draft { base, mine, typed } = draft;
        let mut carried = Carried::default();
        let recorded = mine.to_bytes().is_ok_and(|bytes| bytes == self.data);
        if mine != base && !recorded {
            let now = &self.saved;
            let lists = (
                merge_list(&base.nodes, &mine.nodes, &now.nodes),
                merge_list(&base.groups, &mine.groups, &now.groups),
                merge_list(&base.animations, &mine.animations, &now.animations),
                merge_list(&base.labels, &mine.labels, &now.labels),
            );
            let merged = match lists {
                (Some(nodes), Some(groups), Some(animations), Some(labels))
                    if !(nodes.1 || groups.1 || animations.1 || labels.1) =>
                {
                    Some(Dialogue {
                        nodes: nodes.0,
                        groups: groups.0,
                        animations: animations.0,
                        labels: labels.0,
                    })
                }
                _ => None,
            };
            if merged.is_none() {
                carried.conflicts.push(tr("dialogue.tree").to_owned());
            }
            self.dialogue = merged.unwrap_or(mine);
            self.selected = self
                .selected
                .min(self.dialogue.nodes.len().saturating_sub(1));
        }
        for (slot, Typed { base, text }) in typed {
            match self.current(&slot) {
                Some(now) if slot.same(&now, &text) => {}
                Some(now) => {
                    if merge(&base, &text, &now).1 {
                        carried
                            .conflicts
                            .push(format!("{}: {now}", self.slot_name(&slot)));
                    }
                    self.typed.insert(slot, Typed { base: now, text });
                }
                None => carried
                    .lost
                    .push(format!("{}: {text}", self.slot_name(&slot))),
            }
        }
        carried.conflicts.sort();
        carried.lost.sort();
        self.refresh();
        carried
    }

    fn slot_name(&self, slot: &Slot) -> String {
        match slot {
            Slot::Event(n) => format!("#{n}"),
            Slot::Label(n, o) => format!("#{n} {}", o + 1),
            Slot::Text { lang, label } => format!("{label} ({lang})"),
            Slot::Subtitle { lang, entry } => {
                format!("{} ({lang})", entry.rsplit('\\').next().unwrap_or(entry))
            }
        }
    }

    /// The tree was edited and is not recorded (yet).
    fn show_unrecorded(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        if self.dialogue == self.saved || self.editing {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            ui.label(RichText::new(tr("edits.unsaved")).color(crate::app::theme::edited(ui)));
            if ui.button(tr("dialogue.save")).clicked() {
                *edit = Some(Edit::Save(trf(
                    "dialogue.op_tree",
                    &[("name", &self.dref.name)],
                )));
            }
            if ui.button(tr("text.discard")).clicked() {
                self.dialogue = self.saved.clone();
                self.pending = None;
                self.error = None;
                self.selected = self
                    .selected
                    .min(self.dialogue.nodes.len().saturating_sub(1));
                self.refresh();
            }
        });
    }

    /// A number of the tree: records its change when the drag or the typing
    /// is over, not at every step of it.
    fn number(&mut self, response: &egui::Response, label: impl FnOnce() -> String) -> bool {
        self.editing |= response.dragged() || response.has_focus();
        if response.changed() {
            self.pending = Some(label());
        }
        response.changed()
    }

    fn show_header(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        ui.horizontal_wrapped(|ui| {
            ui.heading(&self.dref.name);
            ui.label(trf(
                "dialogue.counts",
                &[
                    (
                        "nodes",
                        &trn("count.nodes", self.dialogue.nodes.len() as u64, &[]),
                    ),
                    (
                        "lines",
                        &trn("dialogue.lines", self.dialogue.count(KIND_LINE) as u64, &[]),
                    ),
                    (
                        "choices",
                        &trn(
                            "count.choices",
                            self.dialogue.count(KIND_CHOICE) as u64,
                            &[],
                        ),
                    ),
                ],
            ));
            if self.languages.len() > 1 {
                let codes: Vec<String> = self.languages.iter().map(|(c, _)| c.clone()).collect();
                let before = self.lang;
                egui::ComboBox::from_id_salt("lang")
                    .selected_text(codes[self.lang.min(codes.len() - 1)].clone())
                    .show_ui(ui, |ui| {
                        for (k, c) in codes.iter().enumerate() {
                            ui.selectable_value(&mut self.lang, k, c);
                        }
                    })
                    .response
                    .on_hover_text(tr("dialogue.language_hint"));
                if self.lang != before {
                    self.refresh();
                }
            }
        });
        self.show_unrecorded(ui, edit);
        self.show_issues(ui);
        let usages = self.catalog.usages_of(&self.dref);
        egui::CollapsingHeader::new(trn("dialogue.used_by_count", usages.len() as u64, &[]))
            .id_salt("used")
            .show(ui, |ui| {
                if usages.is_empty() {
                    ui.weak(tr("dialogue.used_by_none"));
                }
                if ui
                    .button(tr("dialogue.give"))
                    .on_hover_text(tr("dialogue.give_hint"))
                    .clicked()
                {
                    *edit = Some(Edit::Ask(ViewAction::StartWizard("dialogue")));
                }
                for u in usages.iter().take(200) {
                    ui.horizontal(|ui| {
                        if ui.small_button(tr("dialogue.open")).clicked() {
                            *edit = Some(Edit::Open(u.stream, u.resource));
                        }
                        ui.add(
                            egui::Label::new(format!("{} {} ({})", u.class, u.object, u.attribute))
                                .truncate(),
                        );
                    });
                }
            });
        ui.horizontal(|ui| {
            let r = ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.search)
                    .hint_text(tr("dialogue.search_hint"))
                    .desired_width(260.0),
            );
            let go = r.lost_focus() && ui.input(|i| i.key_pressed(egui::Key::Enter));
            if ui.button(tr("dialogue.search")).clicked() || go {
                self.run_search();
            }
            if !self.hits.is_empty() && ui.small_button(tr("dialogue.clear")).clicked() {
                self.hits.clear();
            }
        });
        if !self.hits.is_empty() {
            egui::ScrollArea::vertical()
                .id_salt("hits")
                .max_height(140.0)
                .show(ui, |ui| {
                    for hit in &self.hits {
                        let d = &self.catalog.dialogues[hit.dialogue];
                        ui.horizontal(|ui| {
                            let here = d.stream == self.dref.stream;
                            if here {
                                if let Some(n) = hit.node
                                    && ui.small_button(format!("#{n}")).clicked()
                                {
                                    self.selected = n;
                                }
                            } else if ui.small_button(tr("dialogue.open")).clicked() {
                                *edit = Some(Edit::Open(d.stream, d.resource));
                            }
                            let name = d.name.rsplit('/').next().unwrap_or(&d.name);
                            ui.add(
                                egui::Label::new(format!(
                                    "{name}{}: {}",
                                    hit.node.map(|n| format!(" #{n}")).unwrap_or_default(),
                                    hit.what
                                ))
                                .truncate(),
                            );
                        });
                    }
                });
        }
    }

    /// What is wrong with the dialogue; a click shows the node.
    fn show_issues(&mut self, ui: &mut egui::Ui) {
        let count = |level| self.issues.iter().filter(|i| i.level == level).count() as u64;
        let (errors, warnings) = (count(Level::Error), count(Level::Warning));
        if self.issues.is_empty() {
            ui.weak(tr("dialogue.no_issues"));
            return;
        }
        let title = format!(
            "{}, {}, {}",
            trn("dialogue.errors", errors, &[]),
            trn("dialogue.warnings", warnings, &[]),
            trn("dialogue.notes", count(Level::Note), &[])
        );
        let color = match (errors, warnings) {
            (0, 0) => ui.visuals().weak_text_color(),
            (0, _) => ui.visuals().warn_fg_color,
            _ => ui.visuals().error_fg_color,
        };
        let mut go = None;
        egui::CollapsingHeader::new(RichText::new(title).color(color))
            .id_salt("issues")
            .show(ui, |ui| {
                egui::ScrollArea::vertical()
                    .id_salt("issue list")
                    .max_height(140.0)
                    .show(ui, |ui| {
                        for issue in &self.issues {
                            let text = RichText::new(&issue.text);
                            let text = match issue.level {
                                Level::Note => text.weak(),
                                _ => text,
                            };
                            if ui
                                .add(egui::Label::new(text).sense(egui::Sense::click()))
                                .clicked()
                            {
                                go = issue.node;
                            }
                        }
                    });
            });
        if let Some(node) = go {
            self.selected = node;
            self.scroll_to = Some(node);
        }
    }

    /// The game to read from, with the streams the workspace creates.
    fn open_game(&self) -> Option<(GameInstance, Option<Workspace>)> {
        let game = GameInstance::open(&self.game_root).ok()?;
        let ws = workspace_at(self.ws_dir.as_deref());
        let game = match &ws {
            Some(ws) => ws.stage(&game).unwrap_or(game),
            None => game,
        };
        Some((game, ws))
    }

    fn run_search(&mut self) {
        let Some((game, ws)) = self.open_game() else {
            return;
        };
        self.hits = dialogue::search(
            &self.catalog,
            &game,
            ws.as_ref(),
            self.strings(),
            self.search.trim(),
        );
    }

    fn show_tree(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical()
            .id_salt("tree")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for r in 0..self.rows.len() {
                    let row = &self.rows[r];
                    let (node, depth, link) = (row.node, row.depth, row.link);
                    let mut text = String::new();
                    if !row.branch.is_empty() {
                        text.push_str(&format!("[{}] ", row.branch));
                    }
                    let kind = self.dialogue.nodes[node].kind;
                    if link {
                        text.push_str(&format!("-> #{node}"));
                    } else {
                        text.push_str(&format!("#{node} {}", self.caption(node)));
                    }
                    let color = match kind {
                        KIND_LINE => Color32::from_rgb(120, 180, 255),
                        KIND_CHOICE => Color32::from_rgb(255, 190, 90),
                        KIND_END => Color32::GRAY,
                        _ => Color32::from_rgb(150, 210, 150),
                    };
                    ui.horizontal(|ui| {
                        ui.add_space(14.0 * depth as f32);
                        let label =
                            RichText::new(text).color(if link { Color32::GRAY } else { color });
                        let button =
                            egui::Button::selectable(self.selected == node && !link, label)
                                .wrap_mode(egui::TextWrapMode::Truncate);
                        if ui.add(button).clicked() {
                            self.selected = node;
                        }
                    });
                }
            });
    }

    fn show_details(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        self.editing = false;
        let i = self.selected;
        let kind = self.dialogue.nodes[i].kind;
        ui.heading(format!("#{i} {}", dlg::kind_name(kind)));
        let parents = self.dialogue.parents(i);
        if !parents.is_empty() {
            ui.horizontal_wrapped(|ui| {
                ui.weak(tr("dialogue.reached_from"));
                for (p, _) in parents {
                    if ui.small_button(format!("#{p}")).clicked() {
                        self.selected = p;
                    }
                }
            });
        }
        ui.separator();
        match kind {
            KIND_LINE => self.line_details(ui, edit),
            KIND_CHOICE => self.choice_details(ui, edit),
            KIND_SET_FLAG | KIND_SET_FLAG_B => {
                let mut v = self.dialogue.nodes[i].word(0).unwrap_or(0);
                ui.horizontal(|ui| {
                    ui.label(tr("dialogue.flag_value"));
                    let response = ui.add(egui::DragValue::new(&mut v));
                    if self.number(&response, || trf("dialogue.op_flag", &[("node", &i)]))
                        && let Some(p) = self.dialogue.nodes[i].payload.as_mut()
                    {
                        p[0] = v;
                    }
                });
            }
            KIND_END => {
                ui.label(tr("dialogue.end_hint"));
            }
            _ => self.test_details(ui, edit),
        }
        ui.separator();
        self.branch_editor(ui, edit);
        ui.separator();
        ui.horizontal_wrapped(|ui| {
            if kind != KIND_END {
                ui.weak(tr("dialogue.add_after"));
                for what in form::What::ALL {
                    if ui
                        .button(tr(what.key()))
                        .on_hover_text(tr("dialogue.add_after_hint"))
                        .clicked()
                    {
                        self.add_after_selected(what);
                    }
                }
            }
            if ui
                .add_enabled(
                    kind != KIND_END,
                    egui::Button::new(tr("dialogue.remove_node")),
                )
                .on_hover_text(tr("dialogue.remove_node_hint"))
                .clicked()
            {
                self.remove_node(i, edit);
            }
        });
        if edit.is_none()
            && !self.editing
            && let Some(label) = self.pending.take()
        {
            *edit = Some(Edit::Save(label));
        }
    }

    fn line_details(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        let i = self.selected;
        let node = self.dialogue.nodes[i].clone();
        let mut speaker = node.word(LINE_SPEAKER).unwrap_or(2);
        ui.horizontal(|ui| {
            ui.label(tr("dialogue.speaker"));
            let before = speaker;
            ui.radio_value(&mut speaker, 1, tr("dialogue.player"));
            ui.radio_value(&mut speaker, 2, tr("dialogue.npc"));
            if speaker != before {
                if let Some(p) = self.dialogue.nodes[i].payload.as_mut() {
                    p[LINE_SPEAKER] = speaker;
                }
                *edit = Some(Edit::Save(trf("dialogue.op_speaker", &[("node", &i)])));
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("dialogue.event"));
            let slot = Slot::Event(i);
            let mut name = self.shown(&slot);
            if ui
                .add(doctor_toolkit_mods::theme::line_edit(&mut name).desired_width(220.0))
                .changed()
            {
                self.put(slot, name.clone());
            }
            let hash = parse_event(&name);
            let known = !self.catalog.lines(hash).is_empty();
            if ui
                .add_enabled(
                    hash != node.word(LINE_EVENT).unwrap_or(0),
                    egui::Button::new(tr("dialogue.set")),
                )
                .on_hover_text(tr("dialogue.event_hint"))
                .clicked()
            {
                self.set_event(i);
                *edit = Some(Edit::Save(trf("dialogue.op_speech", &[("node", &i)])));
            }
            if !known {
                ui.colored_label(ui.visuals().warn_fg_color, tr("dialogue.event_unknown"));
            }
        });
        for (label, w) in [
            ("dialogue.anim_speaker", LINE_ANIM_SPEAKER),
            ("dialogue.anim_listener", LINE_ANIM_LISTENER),
        ] {
            if let Some(g) = node.word(w).filter(|&g| g != NONE) {
                ui.horizontal_wrapped(|ui| {
                    ui.weak(tr(label));
                    ui.label(self.dialogue.group_clips(g).join(", "));
                });
            }
        }
        ui.separator();
        ui.label(RichText::new(tr("dialogue.speech")).strong())
            .on_hover_text(tr("dialogue.speech_hint"));
        let code = self.lang_code().to_owned();
        let candidates: Vec<SpeechLine> = self
            .candidates(i)
            .into_iter()
            .take(SHOW_CANDIDATES)
            .cloned()
            .collect();
        if candidates.is_empty() {
            ui.weak(tr("dialogue.no_speech"));
        }
        for line in &candidates {
            let Some(entry) = line.entries.first().cloned() else {
                continue;
            };
            let short = entry.rsplit('\\').next().unwrap_or(&entry).to_owned();
            ui.horizontal_wrapped(|ui| {
                let changed = self.changed_files.contains(&entry);
                let mut name = RichText::new(&short).monospace();
                if changed {
                    name = name.color(crate::app::theme::edited(ui));
                }
                ui.label(name).on_hover_text(&entry);
                if ui
                    .small_button(tr("dialogue.export_wav"))
                    .on_hover_text(tr("dialogue.export_wav_hint"))
                    .clicked()
                {
                    export_wav(
                        &self.catalog,
                        &self.game_root,
                        self.ws_dir.as_deref(),
                        &entry,
                    );
                }
                if ui
                    .small_button(tr("dialogue.replace_audio"))
                    .on_hover_text(tr("dialogue.replace_audio_hint"))
                    .clicked()
                    && let Some(path) = pick_recording()
                {
                    let catalog = self.catalog.clone();
                    let entry2 = entry.clone();
                    *edit = Some(Edit::Apply(
                        trf("sound.import_file", &[("name", &short)]),
                        Box::new(move |game, ws| replace_audio(&catalog, game, ws, &entry2, &path)),
                    ));
                }
            });
            if let Some(table) = self.subtitles.get(&entry) {
                let col = speech::language_column(table, &code)
                    .or_else(|| speech::language_column(table, "en"))
                    .unwrap_or(0);
                let col_code = table.languages.get(col).cloned().unwrap_or_default();
                let slot = Slot::Subtitle {
                    lang: col_code.clone(),
                    entry: entry.clone(),
                };
                let mut text = self.shown(&slot);
                ui.horizontal(|ui| {
                    ui.weak(&col_code);
                    if ui
                        .add(
                            egui::TextEdit::multiline(&mut text)
                                .desired_rows(1)
                                .desired_width(ui.available_width() - 60.0),
                        )
                        .changed()
                    {
                        self.put(slot.clone(), text);
                    }
                    let typed = self.typed.contains_key(&slot);
                    if ui
                        .add_enabled(typed, egui::Button::new(tr("dialogue.save")))
                        .clicked()
                    {
                        *edit = self
                            .text_edit(&slot)
                            .map(|(label, run)| Edit::Apply(label, run));
                    }
                });
            } else if let Some(text) = self.catalog.subtitles.get(&entry) {
                ui.label(format!("“{text}”"));
            } else {
                ui.weak(tr("dialogue.no_subtitle"));
            }
        }
        self.voices_ui(ui, edit);
        self.record_button(ui, edit);
        if ui
            .button(tr("line_times.open"))
            .on_hover_text(tr("line_times.open_hint"))
            .clicked()
        {
            *edit = Some(Edit::Ask(ViewAction::LineTimes(self.dref.name.clone())));
        }
        let total = self.candidates(i).len();
        if total > SHOW_CANDIDATES {
            ui.weak(trn(
                "dialogue.more_speech_count",
                (total - SHOW_CANDIDATES) as u64,
                &[],
            ));
        }
    }

    /// Everyone who says the line, what each voice has for it, and the
    /// recording of one voice or of all that have none.
    fn voices_ui(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        let i = self.selected;
        let node = &self.dialogue.nodes[i];
        let speaker = node.word(LINE_SPEAKER).unwrap_or(2);
        let event = node.word(LINE_EVENT).unwrap_or(0);
        let states = self
            .catalog
            .recordings(self.catalog.usages_of(&self.dref), speaker, event);
        if states.is_empty() {
            return;
        }
        ui.separator();
        ui.label(RichText::new(trn("dialogue.voices_count", states.len() as u64, &[])).strong())
            .on_hover_text(tr("dialogue.voices_hint"));
        // A recording needs the name of the event.
        let known = self.catalog.event_names.contains_key(&event);
        let mut change = None;
        let left = states
            .iter()
            .filter(|s| s.recording != Recording::Recorded)
            .count();
        if left > 1
            && ui
                .add_enabled(known, egui::Button::new(tr("dialogue.record_all")))
                .on_hover_text(tr("dialogue.record_all_hint"))
                .clicked()
        {
            change = pick_recording().map(|path| (Some(path), BTreeMap::new()));
        }
        egui::ScrollArea::vertical()
            .id_salt("voices of the line")
            .max_height(180.0)
            .show(ui, |ui| {
                egui::Grid::new("voices of the line")
                    .striped(true)
                    .show(ui, |ui| {
                        for s in &states {
                            ui.label(voice_name(speaker, &s.title()))
                                .on_hover_text(s.who.join(", "));
                            let text = tr(recording_key(s.recording));
                            match s.recording {
                                Recording::Recorded => ui.label(text),
                                _ => ui.colored_label(ui.visuals().warn_fg_color, text),
                            };
                            if ui
                                .add_enabled(known, egui::Button::new(tr("dialogue.record_one")))
                                .on_hover_text(tr("dialogue.record_one_hint"))
                                .clicked()
                            {
                                let id = format!("{:08x}", s.voice);
                                change = pick_recording()
                                    .map(|path| (None, BTreeMap::from([(id, path)])));
                            }
                            ui.end_row();
                        }
                    });
            });
        if let Some((audio, recordings)) = change {
            self.record(i, audio, recordings, edit);
        }
    }

    /// Gives the voices of the line `i` their recordings.
    fn record(
        &mut self,
        i: usize,
        audio: Option<PathBuf>,
        recordings: BTreeMap<String, PathBuf>,
        edit: &mut Option<Edit>,
    ) {
        let change = TreeEdit::Record {
            node: i.into(),
            audio,
            recordings,
            say: None,
        };
        let label = trf("dialogue.op_record", &[("node", &i)]);
        self.change(vec![change], label, edit);
    }

    /// Asks for the recording of the line: the wizard of voice lines with the
    /// speaker, the event and the words filled in.
    fn record_button(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        let i = self.selected;
        if !ui
            .button(tr("dialogue.record_voice"))
            .on_hover_text(tr("dialogue.record_voice_hint"))
            .clicked()
        {
            return;
        }
        let node = &self.dialogue.nodes[i];
        let speaker = node.word(LINE_SPEAKER).unwrap_or(2);
        let event = node.word(LINE_EVENT).unwrap_or(0);
        let line = self
            .catalog
            .said(self.catalog.usages_of(&self.dref), speaker, event);
        let table = line
            .and_then(|l| l.entries.first())
            .and_then(|e| self.subtitles.get(e));
        let subtitles = table
            .map(|t| {
                t.languages
                    .iter()
                    .zip(&t.strings)
                    .filter_map(|(code, texts)| Some((code.clone(), texts.first()?.clone())))
                    .collect()
            })
            .unwrap_or_default();
        *edit = Some(Edit::Ask(ViewAction::RecordVoice(VoiceRequest {
            speaker: match self.voices[usize::from(speaker != 1)].as_slice() {
                [one] => Some(one.voice.clone()),
                _ => None,
            },
            event: self.catalog.event_name(event),
            subtitles,
        })));
    }

    fn choice_details(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        let i = self.selected;
        let mut timeout = f32::from_bits(self.dialogue.nodes[i].word(0).unwrap_or(0));
        ui.horizontal(|ui| {
            ui.label(tr("dialogue.timeout"));
            let response = ui
                .add(
                    egui::DragValue::new(&mut timeout)
                        .speed(0.5)
                        .range(-1.0..=3600.0),
                )
                .on_hover_text(tr("dialogue.timeout_hint"));
            if self.number(&response, || trf("dialogue.op_timeout", &[("node", &i)]))
                && let Some(p) = self.dialogue.nodes[i].payload.as_mut()
            {
                p[0] = timeout.to_bits();
            }
        });
        let code = self.lang_code().to_owned();
        let has_lang = !self.languages.is_empty();
        egui::Grid::new("options").striped(true).show(ui, |ui| {
            ui.strong(tr("dialogue.option"));
            ui.strong(tr("dialogue.label"));
            ui.strong(trf("dialogue.text_in", &[("lang", &code)]));
            ui.strong(tr("dialogue.target"));
            ui.end_row();
            for (p, o) in PLAYER_OPTIONS.into_iter().enumerate() {
                ui.horizontal(|ui| {
                    ui.label(place_name(o));
                    let other = [
                        (p.checked_sub(1), "dialogue.up"),
                        (Some(p + 1), "dialogue.down"),
                    ];
                    for (to, key) in other {
                        if let Some(&to) = to.and_then(|t| PLAYER_OPTIONS.get(t))
                            && ui
                                .small_button(tr(key))
                                .on_hover_text(tr("dialogue.move_option_hint"))
                                .clicked()
                            && self.dialogue.swap_options(i, o, to).is_ok()
                        {
                            self.swap_fields(i, o, to);
                            *edit =
                                Some(Edit::Save(trf("dialogue.op_move_option", &[("node", &i)])));
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let slot = Slot::Label(i, o);
                    let mut label = self.shown(&slot);
                    if ui
                        .add(doctor_toolkit_mods::theme::line_edit(&mut label).desired_width(170.0))
                        .changed()
                    {
                        self.put(slot.clone(), label);
                    }
                    if ui
                        .add_enabled(
                            self.typed.contains_key(&slot),
                            egui::Button::new(tr("dialogue.set")),
                        )
                        .on_hover_text(tr("dialogue.label_hint"))
                        .clicked()
                    {
                        match self.set_label(i, o) {
                            Ok(()) => {
                                *edit = Some(Edit::Save(trf(
                                    "dialogue.op_option_label",
                                    &[("option", &(o + 1)), ("node", &i)],
                                )));
                            }
                            Err(error) => self.error = Some(error),
                        }
                    }
                });
                ui.horizontal(|ui| {
                    let label = self.shown(&Slot::Label(i, o)).trim().to_owned();
                    let exists = !label.is_empty() && self.text_of(&label).is_some();
                    let editable = !label.is_empty() && has_lang;
                    let slot = Slot::Text {
                        lang: code.clone(),
                        label,
                    };
                    let mut text = self.shown(&slot);
                    if ui
                        .add_enabled(
                            editable,
                            doctor_toolkit_mods::theme::line_edit(&mut text).desired_width(240.0),
                        )
                        .changed()
                    {
                        self.put(slot.clone(), text);
                    }
                    if !editable {
                        return;
                    }
                    let typed = self.typed.contains_key(&slot);
                    let button = if exists {
                        ui.add_enabled(typed, egui::Button::new(tr("dialogue.save")))
                    } else {
                        ui.add_enabled(typed, egui::Button::new(tr("dialogue.add_string")))
                            .on_hover_text(tr("dialogue.add_string_hint"))
                    };
                    if button.clicked() {
                        *edit = self
                            .text_edit(&slot)
                            .map(|(label, run)| Edit::Apply(label, run));
                    }
                });
                let target = self.dialogue.nodes[i].children.get(o).copied().flatten();
                ui.horizontal(|ui| {
                    ui.label(target.map_or("–".into(), |t| format!("#{t}")));
                    if (target.is_some() || self.dialogue.option_label(i, o).is_some())
                        && ui.small_button(tr("dialogue.remove_option")).clicked()
                    {
                        self.remove_option(i, o, edit);
                    }
                });
                ui.end_row();
            }
        });
        let free = |o: &usize| {
            self.dialogue.option_label(i, *o).is_none()
                && self.dialogue.nodes[i]
                    .children
                    .get(*o)
                    .copied()
                    .flatten()
                    .is_none()
        };
        if PLAYER_OPTIONS.iter().any(free) && ui.button(tr("dialogue.add_option")).clicked() {
            self.form = Some(form::Form::option(i, None));
        }
    }

    fn test_details(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        let i = self.selected;
        let kind = self.dialogue.nodes[i].kind;
        let Some(t) = Test::of(&self.dialogue.nodes[i]) else {
            ui.label(dlg::summary(&self.dialogue, i));
            return;
        };
        ui.label(if kind == KIND_ASSIGN {
            tr("dialogue.assign_hint")
        } else {
            tr("dialogue.test_hint")
        });
        let (mut ty, mut var, mut raw) = (t.value_type, t.variable, t.raw_value);
        // A choice is recorded at once, a number when its drag is over.
        let mut changed = false;
        let mut number = false;
        let label = || trf("dialogue.op_values", &[("node", &i)]);
        egui::Grid::new("test").show(ui, |ui| {
            ui.label(tr("dialogue.variable"));
            ui.horizontal(|ui| {
                let list = if kind == KIND_ASSIGN {
                    variables::writable_list()
                } else {
                    variables::readable_list()
                };
                changed |= variable_combo(ui, &mut var, list);
                let response = ui.add(egui::DragValue::new(&mut var).hexadecimal(2, false, false));
                number |= self.number(&response, label);
            });
            ui.end_row();
            ui.label(tr("dialogue.value_type"));
            egui::ComboBox::from_id_salt("ty")
                .selected_text(
                    ["bool", "int", "float"]
                        .get(ty as usize)
                        .copied()
                        .unwrap_or("?"),
                )
                .show_ui(ui, |ui| {
                    for (k, name) in ["bool", "int", "float"].iter().enumerate() {
                        changed |= ui.selectable_value(&mut ty, k as u32, *name).changed();
                    }
                });
            ui.end_row();
            ui.label(tr("dialogue.value"));
            match ty {
                0 => {
                    let mut b = raw & 0xFF != 0;
                    if ui.checkbox(&mut b, "").changed() {
                        raw = b as u32;
                        changed = true;
                    }
                }
                2 => {
                    let mut f = f32::from_bits(raw);
                    let response = ui.add(egui::DragValue::new(&mut f).speed(0.1));
                    if self.number(&response, label) {
                        raw = f.to_bits();
                        number = true;
                    }
                }
                _ => {
                    let mut v = raw as i32;
                    let response = ui.add(egui::DragValue::new(&mut v));
                    if self.number(&response, label) {
                        raw = v as u32;
                        number = true;
                    }
                }
            }
            ui.end_row();
        });
        if (changed || number)
            && let Some(p) = self.dialogue.nodes[i].payload.as_mut()
        {
            p[0] = ty;
            p[2] = var;
            p[3] = raw;
        }
        if changed {
            *edit = Some(Edit::Save(label()));
        }
    }

    /// The typed labels of two options change places with them.
    fn swap_fields(&mut self, node: usize, a: usize, b: usize) {
        self.move_fields(|n, o| {
            Some(match o {
                _ if n != node => (n, o),
                o if o == a => (n, b),
                o if o == b => (n, a),
                o => (n, o),
            })
        });
    }

    fn branch_editor(&mut self, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        let i = self.selected;
        let n = self.dialogue.nodes.len();
        let kids = self.dialogue.nodes[i].children.clone();
        if kids.is_empty() {
            return;
        }
        ui.label(RichText::new(tr("dialogue.branches")).strong())
            .on_hover_text(tr("dialogue.branches_hint"));
        let names: Vec<String> = (0..n)
            .map(|t| format!("#{t} {}", self.short_caption(t)))
            .collect();
        for (k, child) in kids.iter().enumerate() {
            ui.horizontal(|ui| {
                let label = self.branch_label(i, k);
                ui.label(if label.is_empty() {
                    tr("dialogue.next").to_owned()
                } else {
                    label
                });
                let mut target = *child;
                egui::ComboBox::from_id_salt(("branch", k))
                    .width(320.0)
                    .selected_text(target.map_or("–".to_owned(), |t| names[t].clone()))
                    .show_ui(ui, |ui| {
                        ui.selectable_value(&mut target, None, "–");
                        for (t, name) in names.iter().enumerate() {
                            ui.selectable_value(&mut target, Some(t), name);
                        }
                    });
                if target != *child && self.dialogue.set_child(i, k, target).is_ok() {
                    *edit = Some(Edit::Save(trf(
                        "dialogue.op_link",
                        &[("node", &i), ("branch", &k)],
                    )));
                }
                if let Some(t) = child
                    && ui.small_button(tr("dialogue.go")).clicked()
                {
                    self.selected = *t;
                }
            });
        }
    }
}

fn parse_event(text: &str) -> u32 {
    let t = text.trim();
    if let Some(hex) = t.strip_prefix("0x")
        && let Ok(v) = u32::from_str_radix(hex, 16)
    {
        return v;
    }
    if t.len() == 8
        && t.chars().all(|c| c.is_ascii_hexdigit())
        && let Ok(v) = u32::from_str_radix(t, 16)
    {
        return v;
    }
    event_hash(t)
}

/// The workspace of the editor, to read from: `open` would put its files in
/// order, which only its owner may do.
fn workspace_at(dir: Option<&Path>) -> Option<Workspace> {
    dir.filter(|d| Workspace::exists(d))
        .and_then(|d| Workspace::open_read_only(d).ok())
}

/// Writes a speech file as WAV where the user picks.
fn export_wav(catalog: &Catalog, root: &Path, ws_dir: Option<&Path>, entry: &str) {
    use doctor_toolkit::resource::audio::Sample;
    let Ok(game) = GameInstance::open(root) else {
        return;
    };
    let ws = workspace_at(ws_dir);
    let Ok(data) = catalog.read_entry(&game, ws.as_ref(), entry) else {
        return;
    };
    let Ok(wav) = Sample::parse_snu(&data).and_then(|s| s.to_wav()) else {
        return;
    };
    let stem = entry
        .rsplit('\\')
        .next()
        .unwrap_or(entry)
        .split('.')
        .next()
        .unwrap_or("speech");
    if let Some(path) = rfd::FileDialog::new()
        .set_file_name(format!("{stem}.wav"))
        .save_file()
    {
        let _ = std::fs::write(path, wav);
    }
}

/// Encodes a sound file like a speech file and records it (overlay archive);
/// the subtitles stay.
fn replace_audio(
    catalog: &Catalog,
    game: &GameInstance,
    ws: &mut Workspace,
    entry: &str,
    path: &Path,
) -> doctor_toolkit::Result<()> {
    use doctor_toolkit::sound_import::{SoundOptions, Source, like_snu};
    let options = SoundOptions::default();
    let source = Source::read(path, &options)?;
    let original = catalog.read_entry(game, Some(ws), entry)?;
    let (data, _) = like_snu(&original, &source, &options)?;
    let key = FileKey::archive_entry(entry);
    ws.set_file(
        game,
        &key,
        data,
        &trf("sound.import_file", &[("name", &key.name())]),
    )?;
    Ok(())
}

/// Adds a string to the tables of every language (`text-add`).
fn add_string(
    catalog: &Catalog,
    game: &GameInstance,
    ws: &mut Workspace,
    name: &str,
    text: &str,
) -> doctor_toolkit::Result<()> {
    let new = doctor_toolkit::text::NewString {
        name: name.to_owned(),
        text: text.to_owned(),
        ..Default::default()
    };
    let plan =
        doctor_toolkit::text::plan_add(game, ws, &catalog.text_index, &catalog.languages, &new)?;
    plan.commit(ws, game)?;
    Ok(())
}

impl DialogueView {
    fn show_mode(&mut self, mode: Mode, ui: &mut egui::Ui, edit: &mut Option<Edit>) {
        match mode {
            Mode::Graph => self.show_graph(ui, edit),
            Mode::Text => self.show_text(ui),
            Mode::List => self.show_tree(ui),
            Mode::Play => self.show_play(ui),
        }
    }

    /// Answers of the preset: `left+right`.
    fn play_answers(&mut self, list: &str) {
        use doctor_toolkit::dialogue::run::State;
        self.play_from_start();
        let Some(mut run) = self.play.run.take() else {
            return;
        };
        let mut answers = list.split('+');
        while run.log.len() < 500 {
            match run.state {
                State::Line { .. } => run.next(&self.dialogue),
                State::Choice { .. } => {
                    let slot = answers.next().map(|a| {
                        read::PLACES
                            .iter()
                            .position(|p| *p == a)
                            .map_or(OPTION_TIMEOUT, |p| PLAYER_OPTIONS[p])
                    });
                    if slot.is_none_or(|s| run.choose(&self.dialogue, s).is_err()) {
                        break;
                    }
                }
                _ => break,
            }
        }
        self.play.run = Some(run);
    }

    /// What an edit of the tree or the inspector asks of the app.
    fn finish(&mut self, edit: Edit) -> Option<ViewAction> {
        match edit {
            Edit::Save(label) => {
                self.pending = None;
                self.refresh();
                self.save(label)
            }
            Edit::Apply(label, run) => Some(ViewAction::Apply { label, run }),
            Edit::Open(stream, resource) => Some(ViewAction::Open { stream, resource }),
            Edit::Ask(action) => Some(action),
        }
    }
}

impl ResourceViewer for DialogueView {
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut ViewContext<'_>) -> Option<ViewAction> {
        let mut edit = None;
        self.show_header(ui, &mut edit);
        let mut mode = self
            .mode
            .unwrap_or(if cx.in_tab() { Mode::Graph } else { Mode::Text });
        ui.horizontal_wrapped(|ui| {
            for m in Mode::ALL {
                if ui.selectable_label(mode == m, m.title()).clicked() {
                    mode = m;
                    self.mode = Some(m);
                }
            }
        });
        ui.separator();
        self.show_form(ui.ctx(), &mut edit);
        if cx.in_tab() && cx.details {
            // The selected node is edited in the Details panel (stage 56).
            ui.push_id("tree", |ui| self.show_mode(mode, ui, &mut edit));
        } else if mode == Mode::Play {
            self.show_play(ui);
        } else {
            ui.columns(2, |cols| {
                let [left, right] = cols else { return };
                left.push_id("tree", |ui| self.show_mode(mode, ui, &mut edit));
                right.push_id("details", |ui| {
                    egui::ScrollArea::vertical()
                        .id_salt("details")
                        .auto_shrink([false, false])
                        .show(ui, |ui| self.show_details(ui, &mut edit));
                });
            });
        }
        self.finish(edit?)
    }

    fn tab_body(&self) -> crate::views::TabBody {
        crate::views::TabBody::Fill
    }

    fn has_inspector(&self) -> bool {
        self.selected < self.dialogue.nodes.len()
    }

    /// The selected node: its kind, branches, line, speech and subtitle.
    fn inspector(&mut self, ui: &mut egui::Ui, _cx: &mut ViewContext<'_>) -> Option<ViewAction> {
        let mut edit = None;
        ui.push_id("dialogue details", |ui| self.show_details(ui, &mut edit));
        self.finish(edit?)
    }

    fn keys(&self) -> &'static [(&'static str, &'static str)] {
        &[("Enter", "keys.dialogue_search")]
    }

    fn hides_hex(&self) -> bool {
        true
    }

    fn has_unsaved_edits(&self) -> bool {
        self.dialogue != self.saved || !self.typed.is_empty()
    }

    fn draft(&self) -> Option<Box<dyn Any>> {
        self.has_unsaved_edits().then(|| {
            Box::new(Draft {
                base: self.saved.clone(),
                mine: self.dialogue.clone(),
                typed: self.typed.clone(),
            }) as Box<dyn Any>
        })
    }

    fn restore_draft(&mut self, draft: Box<dyn Any>) -> Carried {
        match draft.downcast::<Draft>() {
            Ok(draft) => self.merge(*draft),
            Err(_) => Carried::default(),
        }
    }

    fn save_draft(&mut self) -> Result<Vec<ViewAction>, String> {
        let mut slots: Vec<Slot> = self.typed.keys().cloned().collect();
        slots.sort_by_key(|s| self.slot_name(s));
        for slot in &slots {
            match *slot {
                Slot::Event(node) => self.set_event(node),
                Slot::Label(node, option) => self.set_label(node, option)?,
                _ => {}
            }
        }
        let mut actions = Vec::new();
        if self.dialogue != self.saved {
            self.pending = None;
            actions.push(ViewAction::SaveData {
                data: self.dialogue.to_bytes().map_err(|e| e.to_string())?,
                label: trf("dialogue.op_tree", &[("name", &self.dref.name)]),
            });
        }
        actions.extend(
            slots
                .iter()
                .filter_map(|s| self.text_edit(s))
                .map(|(label, run)| ViewAction::Apply { label, run }),
        );
        Ok(actions)
    }

    fn state(&self) -> Option<Box<dyn Any>> {
        Some(Box::new(Kept {
            selected: self.select_next.unwrap_or(self.selected),
            lang: self.lang,
            search: self.search.clone(),
            hits: self.hits.clone(),
            mode: self.mode,
            canvas: self.canvas.kept(),
            start: self.play.start.clone(),
        }))
    }

    fn restore(&mut self, state: Box<dyn Any>) {
        if let Ok(kept) = state.downcast::<Kept>() {
            self.selected = kept
                .selected
                .min(self.dialogue.nodes.len().saturating_sub(1));
            self.lang = kept.lang.min(self.languages.len().saturating_sub(1));
            self.search = kept.search;
            self.hits = kept.hits;
            self.mode = kept.mode;
            self.canvas = kept.canvas;
            self.play.start = kept.start;
            self.refresh();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::resource::dlg::Node;
    use doctor_toolkit::testing as mini;

    fn dialogue(events: [u32; 2]) -> Dialogue {
        let line = |event| {
            let mut words = vec![0; 16];
            words[LINE_EVENT] = event;
            Node {
                kind: KIND_LINE,
                children: vec![None],
                payload: Some(words),
            }
        };
        Dialogue {
            nodes: events.map(line).to_vec(),
            groups: Vec::new(),
            animations: Vec::new(),
            labels: Vec::new(),
        }
    }

    fn view(game: &GameInstance, catalog: &Arc<Catalog>, dialogue: &Dialogue) -> DialogueView {
        let data = dialogue.to_bytes().unwrap();
        let saved = Dialogue::parse(&data).unwrap();
        let mut view = DialogueView {
            catalog: catalog.clone(),
            dref: DialogueRef {
                stream: 0,
                resource: 0,
                name: "talk".into(),
            },
            data,
            saved: saved.clone(),
            dialogue: saved,
            ws_dir: None,
            game_root: game.root().to_owned(),
            languages: vec![("en".into(), mini::sample_table(["Hello", "Bye"]))],
            lang: 0,
            near: Vec::new(),
            subtitles: HashMap::new(),
            changed_files: HashSet::new(),
            rows: Vec::new(),
            selected: 0,
            typed: HashMap::new(),
            pending: None,
            editing: false,
            error: None,
            search: String::new(),
            hits: Vec::new(),
            mode: None,
            canvas: graph::Canvas::default(),
            play: play::Play::default(),
            form: None,
            voices: Default::default(),
            issues: Vec::new(),
            reached: Vec::new(),
            select_next: None,
            scroll_to: None,
        };
        view.refresh();
        view
    }

    /// A09-02: the tree and the text typed into a field go to the version
    /// recorded by an edit made elsewhere.
    #[test]
    fn a_draft_moves_to_the_new_version() {
        let dir = std::env::temp_dir().join(format!("dt-dialogue-draft-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        mini::write_game(&dir).unwrap();
        let game = GameInstance::open(&dir).unwrap();
        let catalog = Arc::new(Catalog::build(&game, &|_, _| {}).unwrap());

        let mut edited = view(&game, &catalog, &dialogue([1, 2]));
        assert!(edited.draft().is_none());
        edited.dialogue.nodes[0].payload.as_mut().unwrap()[LINE_EVENT] = 9;
        edited.typed.insert(
            Slot::Event(1),
            Typed {
                base: edited.current(&Slot::Event(1)).unwrap(),
                text: "0x00000007".into(),
            },
        );
        assert!(edited.has_unsaved_edits());

        // The same version, then one with another change in it.
        let mut same = view(&game, &catalog, &dialogue([1, 2]));
        assert!(same.restore_draft(edited.draft().unwrap()).is_whole());
        assert!(same.dialogue == edited.dialogue && same.typed == edited.typed);
        let saved = same.save_draft().unwrap();
        let [ViewAction::SaveData { data, .. }] = saved.as_slice() else {
            panic!("the tree is recorded once");
        };
        assert!(*data == dialogue([9, 7]).to_bytes().unwrap());

        // The event typed over was changed elsewhere as well.
        let mut other = view(&game, &catalog, &dialogue([1, 5]));
        let carried = other.restore_draft(edited.draft().unwrap());
        assert_eq!(carried.conflicts.len(), 1, "{carried:?}");
        assert!(other.dialogue == dialogue([9, 5]));
        assert_eq!(other.typed[&Slot::Event(1)].text, "0x00000007");
        let mut both = view(&game, &catalog, &dialogue([5, 2]));
        assert!(!both.restore_draft(edited.draft().unwrap()).is_whole());
        assert!(both.dialogue == edited.dialogue, "the edits are kept");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A10-11: a text typed for one language stays with it when another one
    /// is shown.
    #[test]
    fn a_typed_text_belongs_to_its_language() {
        let dir = std::env::temp_dir().join(format!("dt-dialogue-lang-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        mini::write_game(&dir).unwrap();
        let game = GameInstance::open(&dir).unwrap();
        let catalog = Arc::new(Catalog::build(&game, &|_, _| {}).unwrap());
        let mut view = view(&game, &catalog, &dialogue([1, 2]));
        view.languages
            .push(("de".into(), mini::sample_table(["Hallo", "Ade"])));
        let slot = |lang: &str| Slot::Text {
            lang: lang.into(),
            label: "N1_LINE1".into(),
        };
        view.put(slot("en"), "typed".into());
        view.lang = 1;
        assert_eq!(view.shown(&slot("en")), "typed");
        assert_ne!(view.shown(&slot("de")), "typed");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// New nodes: a change of the tree alone is recorded as the tree, one
    /// with a new text as an edit of the workspace with its string.
    #[test]
    fn nodes_are_made_and_the_conversation_is_played() {
        use doctor_toolkit::dialogue::run::State;
        use mini::dialogue as talk;
        let dir = std::env::temp_dir().join(format!("dt-dialogue-new-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        mini::write_game(&dir).unwrap();
        talk::write_dialogues(&dir).unwrap();
        let game = GameInstance::open(&dir).unwrap();
        let catalog = Arc::new(Catalog::build(&game, &|_, _| {}).unwrap());
        let dref = catalog.find("00c0ffee").unwrap().clone();
        let tree = dialogue::load(&game, None, &dref).unwrap();
        let mut view = view(&game, &catalog, &tree);
        view.dref = dref.clone();
        view.languages = dialogue::language_strings(&game, None, &catalog.languages);
        view.refresh();
        assert_eq!(view.issues, []);
        assert!(!view.who(2).is_empty() && view.words_of(2, 0).is_none());

        // Played with the first answer.
        view.play_answers("left");
        assert_eq!(view.play.run.as_ref().unwrap().state, State::Ended);

        let choice = tree
            .nodes
            .iter()
            .position(|n| n.kind == KIND_CHOICE)
            .unwrap();
        // A flag in front of the choice: the choice keeps the selection.
        view.selected = choice;
        let flag = form::Form::new(
            form::What::Flag,
            Some(edit::Place {
                node: "start".into(),
                branch: 0,
            }),
        );
        let done = view.try_change(vec![flag.edit().unwrap()], "flag".into(), Voices::new());
        assert!(matches!(done, Ok(Edit::Save(_))));
        assert_eq!(view.dialogue.nodes[0].kind, KIND_SET_FLAG);
        assert_eq!(view.selected, 0, "the new node is selected");
        // Not recorded yet: a text waits for that.
        let mut option = form::Form::option(choice + 1, None);
        assert!(option.edit().is_err(), "no text");
        option.text.main = "Maybe".into();
        let change = vec![option.edit().unwrap()];
        assert!(
            view.try_change(change.clone(), "option".into(), Voices::new())
                .is_err()
        );
        view.saved = view.dialogue.clone();
        let mut ws = Workspace::for_game(&game, None).unwrap();
        dialogue::save(&game, &mut ws, &dref, &view.dialogue, "tree").unwrap();
        let Ok(Edit::Apply(_, run)) = view.try_change(change, "option".into(), Voices::new())
        else {
            panic!("an edit of the workspace");
        };
        run(&game, &mut ws).unwrap();
        assert_eq!(ws.head(), 2);
        let now = dialogue::load(&game, Some(&ws), &dref).unwrap();
        let options = dialogue::run::options(&now, choice + 1);
        assert_eq!(options, [0, 1, 2], "the third place");
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// A new line of a dialogue two characters share: the form lists both
    /// voices and each gets its own recording; the rest is recorded later.
    #[test]
    fn a_shared_line_gets_a_recording_for_every_voice() {
        use mini::dialogue as talk;
        let dir = std::env::temp_dir().join(format!("dt-dialogue-voices-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        mini::write_game(&dir).unwrap();
        talk::write_shared_dialogue(&dir).unwrap();
        let wav = dir.join("line.wav");
        let samples = mini::tone(0.5, 32_000).samples;
        let data = doctor_toolkit::resource::audio::wav(&samples, 1, 32_000);
        std::fs::write(&wav, data).unwrap();
        let game = GameInstance::open(&dir).unwrap();
        let mut ws = Workspace::for_game(&game, None).unwrap();
        let open = |ws: &Workspace| {
            let catalog = Arc::new(Catalog::build_with(&game, Some(ws), &|_, _| {}).unwrap());
            let dref = catalog.find("00c0ffee").unwrap().clone();
            let tree = dialogue::load(&game, Some(ws), &dref).unwrap();
            let mut view = view(&game, &catalog, &tree);
            let usages = catalog.usages_of(&dref);
            view.voices = [1, 2].map(|s| catalog.speaking(&game, usages, s));
            view.dref = dref;
            view.refresh();
            view
        };
        let mut now = open(&ws);
        assert_eq!(now.voices[1].len(), 2);
        assert_eq!(now.voices[1][1].who, [talk::RECRUIT]);

        let mut line = form::Form::new(
            form::What::Line,
            Some(edit::Place {
                node: "start".into(),
                branch: 0,
            }),
        );
        line.text.main = "Hi.".into();
        line.recordings = BTreeMap::from([
            (talk::NPC_VOICE, String::new()),
            (talk::RECRUIT_VOICE, wav.display().to_string()),
        ]);
        let change = vec![line.edit().unwrap()];
        let Ok(Edit::Apply(_, run)) = now.try_change(change, "line".into(), line.voices().unwrap())
        else {
            panic!("an edit of the workspace");
        };
        run(&game, &mut ws).unwrap();
        let states = |view: &DialogueView, node: usize| -> Vec<Recording> {
            let event = view.dialogue.nodes[node].word(LINE_EVENT).unwrap();
            let usages = view.catalog.usages_of(&view.dref);
            let list = view.catalog.recordings(usages, 2, event);
            list.iter().map(|s| s.recording).collect()
        };
        let mut now = open(&ws);
        let node = (0..now.dialogue.nodes.len())
            .find(|&i| {
                now.dialogue.nodes[i].kind == KIND_LINE
                    && states(&now, i) == [Recording::Silence, Recording::Recorded]
            })
            .unwrap();
        let mut edit = None;
        now.record(node, Some(wav), BTreeMap::new(), &mut edit);
        let Some(Edit::Apply(_, run)) = edit else {
            panic!("an edit of the workspace");
        };
        run(&game, &mut ws).unwrap();
        assert_eq!(states(&open(&ws), node), [Recording::Recorded; 2]);
        assert_eq!(ws.operations().len(), 2);
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn events_by_name_or_hash() {
        assert_eq!(parse_event("GUARD_BEFORE_RIOT"), 0x44C5_F8C2);
        assert_eq!(parse_event("0x44c5f8c2"), 0x44C5_F8C2);
        assert_eq!(parse_event("44c5f8c2"), 0x44C5_F8C2);
        assert_eq!(parse_event("N3_LINE1"), event_hash("n3_line1"));
    }
}
