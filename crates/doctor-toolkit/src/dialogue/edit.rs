//! Editing the tree of a conversation: new lines, choices, options,
//! conditions and assignments, links, removal with the branches repaired.
//!
//! A list of [`TreeEdit`]s is one edit. Numbers in it are the nodes of the
//! tree as it was before the whole list, so that a list can be written
//! looking at one picture of the tree; a node the list adds is called by the
//! name it is given (`"as": "joke"`). [`Editor`] changes a tree in memory
//! and says which strings and voice lines the new nodes need; [`apply`]
//! records the tree, the strings and the voice lines as one operation of the
//! workspace.
//!
//! New strings and speech events get names made from the identity of the
//! project ([`crate::identity`]), so that two mods do not give different
//! texts one name; a name is only used when nothing of the game has it.

use std::collections::{BTreeMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use super::{Catalog, DialogueRef, PLAYER_VOICE, Usage, variables};
use crate::game::GameInstance;
use crate::hash::string_id;
use crate::resource::dlg::{
    self, CHOICE_LABELS, CHOICE_SLOTS, CLIP_LISTEN, CLIP_NPC, CLIP_PLAYER, Dialogue, KIND_ASSIGN,
    KIND_CHOICE, KIND_END, KIND_IF_EQUAL, KIND_LINE, KIND_SET_FLAG, LINE_ANIM_LISTENER,
    LINE_ANIM_SPEAKER, LINE_EVENT, LINE_SPEAKER, LINE_STATE, LINE_WORDS, NONE, Node,
    OPTION_TIMEOUT, PLAYER_OPTIONS,
};
use crate::resource::video::import::read_audio_file;
use crate::resource::video::input::Pcm;
use crate::text::NewString;
use crate::voice::{NewVoiceLine, SPEECH_RATE, VoiceLineReport};
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result, identity};

fn bad(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// The name of the place in front of the first node.
const START: &str = "start";

/// A node: its number before the edit, or the name given to a new one.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum NodeName {
    Number(usize),
    Name(String),
}

impl From<usize> for NodeName {
    fn from(n: usize) -> Self {
        Self::Number(n)
    }
}

impl From<&str> for NodeName {
    fn from(n: &str) -> Self {
        Self::Name(n.to_owned())
    }
}

/// A branch of a node. The name `start` as the node is the place in front of
/// the first node of the conversation.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Place {
    pub node: NodeName,
    #[serde(default)]
    pub branch: usize,
}

/// A text: one for every language, or by language code.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum Texts {
    All(String),
    Each(BTreeMap<String, String>),
}

impl Texts {
    /// The text of languages that have none of their own: the English one,
    /// else the first.
    pub fn main(&self) -> &str {
        match self {
            Self::All(t) => t,
            Self::Each(m) => m
                .get("en")
                .or_else(|| m.values().next())
                .map_or("", String::as_str),
        }
    }

    pub fn each(&self) -> BTreeMap<String, String> {
        match self {
            Self::All(_) => BTreeMap::new(),
            Self::Each(m) => m.clone(),
        }
    }

    fn check(&self) -> Result<()> {
        if self.main().trim().is_empty() {
            return Err(bad("a text is empty"));
        }
        Ok(())
    }
}

/// What a line says: a speech event the game has, or new words.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Speech {
    /// A speech event by name (`F2F_ENJOY_FLIGHT`) or hash.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    /// New words: a voice line with this subtitle is made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub say: Option<Texts>,
    /// The recording of the new words; silence as long as it takes to read
    /// them when there is none yet.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<PathBuf>,
}

/// An option of a choice.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct OptionText {
    /// A new text.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub text: Option<Texts>,
    /// The name of a string that is there (`hud_csa_f2f_cancel`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub label: Option<String>,
    /// Where it leads; where the conversation went before when not given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub to: Option<NodeName>,
}

/// One change of a tree. `on` is the branch a new node is put on: it goes on
/// to where the branch led. Without `on` a node is added that nothing leads
/// to yet and that leads to the end.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(tag = "do", rename_all = "snake_case", deny_unknown_fields)]
pub enum TreeEdit {
    /// A line of the player (1) or the NPC (2).
    Line {
        #[serde(default)]
        on: Option<Place>,
        speaker: u32,
        #[serde(default)]
        speech: Speech,
        #[serde(default, rename = "as")]
        name: Option<String>,
    },
    /// A choice of up to four options.
    Choice {
        #[serde(default)]
        on: Option<Place>,
        options: Vec<OptionText>,
        /// Time to answer; no limit when not given.
        #[serde(default)]
        seconds: Option<f32>,
        /// Where the conversation goes when the time is over.
        #[serde(default)]
        timeout: Option<NodeName>,
        #[serde(default, rename = "as")]
        name: Option<String>,
    },
    /// One more option of a choice, at a place of its own (0 left, 1 right,
    /// 2 bottom, 3 top) or the first free one.
    Option {
        choice: NodeName,
        #[serde(default)]
        place: Option<usize>,
        #[serde(flatten)]
        option: OptionText,
    },
    /// A condition: `then` when the variable has the value, else on.
    Condition {
        #[serde(default)]
        on: Option<Place>,
        variable: u32,
        #[serde(default = "yes")]
        value: ValueText,
        #[serde(default)]
        then: Option<NodeName>,
        #[serde(default, rename = "as")]
        name: Option<String>,
    },
    /// Sets a variable.
    Set {
        #[serde(default)]
        on: Option<Place>,
        variable: u32,
        #[serde(default = "yes")]
        value: ValueText,
        #[serde(default, rename = "as")]
        name: Option<String>,
    },
    /// Sets a flag of the NPC (0 to 6).
    Flag {
        #[serde(default)]
        on: Option<Place>,
        flag: u32,
        #[serde(default, rename = "as")]
        name: Option<String>,
    },
    /// Leads a branch to another node.
    Link { from: Place, to: NodeName },
    /// Removes a node; what led to it leads to `to`, or to where its first
    /// branch went.
    Remove {
        node: NodeName,
        #[serde(default)]
        to: Option<NodeName>,
    },
    /// Removes an option of a choice (by its place).
    RemoveOption { choice: NodeName, place: usize },
    /// Moves an option of a choice to another place; the options between
    /// move up.
    MoveOption {
        choice: NodeName,
        place: usize,
        to: usize,
    },
    /// Removes every node the conversation never gets to.
    Prune,
}

/// A value of a variable: `true`, a number, a real number.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
#[serde(untagged)]
pub enum ValueText {
    Bool(bool),
    Int(i64),
    Float(f32),
}

fn yes() -> ValueText {
    ValueText::Bool(true)
}

impl ValueText {
    /// The four payload words of a condition or assignment.
    pub(super) fn words(self, variable: u32) -> Result<Vec<u32>> {
        let (ty, raw) = match self {
            Self::Bool(b) => (0, b as u32),
            Self::Int(v) => (
                1,
                u32::try_from(v)
                    .or_else(|_| i32::try_from(v).map(|v| v as u32))
                    .map_err(|_| bad(format!("{v} does not fit 32 bits")))?,
            ),
            Self::Float(v) => (2, v.to_bits()),
        };
        Ok(vec![ty, 0, variable, raw])
    }
}

/// A voice line a new line node needs.
#[derive(Debug, Clone, PartialEq)]
pub struct WantedLine {
    pub event: String,
    pub speaker: u32,
    pub say: Texts,
    pub audio: Option<PathBuf>,
}

/// A tree being edited (see the module documentation).
pub struct Editor<'a> {
    pub tree: Dialogue,
    /// Number now of every node the tree had at first.
    now: Vec<Option<usize>>,
    named: BTreeMap<String, Option<usize>>,
    /// Makes a new name out of a kind (`option`, `event`).
    fresh: &'a mut dyn FnMut(&str) -> String,
    /// Strings the new options show.
    pub strings: Vec<NewString>,
    /// Voice lines the new line nodes say.
    pub lines: Vec<WantedLine>,
}

impl<'a> Editor<'a> {
    pub fn new(tree: Dialogue, fresh: &'a mut dyn FnMut(&str) -> String) -> Self {
        Self {
            now: (0..tree.nodes.len()).map(Some).collect(),
            tree,
            named: BTreeMap::new(),
            fresh,
            strings: Vec::new(),
            lines: Vec::new(),
        }
    }

    /// The number a node has now.
    pub fn at(&self, node: &NodeName) -> Result<usize> {
        let (found, shown) = match node {
            NodeName::Number(n) => (self.now.get(*n).copied(), n.to_string()),
            NodeName::Name(n) if n == "end" && !self.named.contains_key(n) => {
                (Some(self.end()), n.clone())
            }
            NodeName::Name(n) if n == START => (Some(Some(0)), n.clone()),
            NodeName::Name(n) => (self.named.get(n).copied(), format!("`{n}`")),
        };
        match found {
            Some(Some(i)) => Ok(i),
            Some(None) => Err(bad(format!("node {shown} was removed by this edit"))),
            None => Err(bad(format!("the dialogue has no node {shown}"))),
        }
    }

    fn end(&self) -> Option<usize> {
        self.tree.nodes.iter().rposition(|n| n.kind == KIND_END)
    }

    /// Numbers of the nodes that were given names.
    pub fn named(&self) -> BTreeMap<String, usize> {
        self.named
            .iter()
            .filter_map(|(n, i)| Some((n.clone(), (*i)?)))
            .collect()
    }

    fn renumbered(&mut self, f: impl Fn(usize) -> Option<usize>) {
        for i in self.now.iter_mut().chain(self.named.values_mut()) {
            *i = i.and_then(&f);
        }
    }

    /// Adds `new` on a branch, or with nothing leading to it.
    fn add(&mut self, on: &Option<Place>, new: Node, name: &Option<String>) -> Result<usize> {
        if let Some(n) = name
            && (n == "end" || n == START || self.named.contains_key(n))
        {
            return Err(bad(format!("there is already a node named `{n}`")));
        }
        let at = match on {
            Some(p) if p.node == NodeName::Name(START.into()) => {
                self.tree.insert_first(new)?;
                0
            }
            Some(p) => {
                let node = self.at(&p.node)?;
                self.tree.insert_on_branch(node, p.branch, new)?
            }
            None => {
                let mut new = new;
                let end = self.end();
                for c in &mut new.children {
                    *c = c.or(end);
                }
                self.tree.insert_node(new)?
            }
        };
        self.renumbered(|i| Some(if i >= at { i + 1 } else { i }));
        if let Some(n) = name {
            self.named.insert(n.clone(), Some(at));
        }
        Ok(at)
    }

    /// The speech event of a line; new words are noted in [`Self::lines`].
    pub fn event(&mut self, speaker: u32, speech: &Speech) -> Result<u32> {
        match (&speech.event, &speech.say) {
            (Some(_), Some(_)) => Err(bad(
                "a line says a speech event of the game or new words, not both",
            )),
            (Some(e), None) => event_of(e),
            (None, Some(say)) => {
                say.check()?;
                let event = (self.fresh)("event");
                let hash = string_id(&event);
                self.lines.push(WantedLine {
                    event,
                    speaker,
                    say: say.clone(),
                    audio: speech.audio.clone(),
                });
                Ok(hash)
            }
            (None, None) => Err(bad("a line needs a speech event or words to say")),
        }
    }

    /// The label of an option; a new text is noted in [`Self::strings`].
    pub fn label(&mut self, option: &OptionText) -> Result<String> {
        match (&option.label, &option.text) {
            (Some(_), Some(_)) => Err(bad("an option has a text or a string name, not both")),
            (Some(l), None) => Ok(l.clone()),
            (None, Some(text)) => {
                text.check()?;
                let name = (self.fresh)("option");
                self.strings.push(NewString {
                    name: name.clone(),
                    text: text.main().to_owned(),
                    translations: text.each(),
                });
                Ok(name)
            }
            (None, None) => Err(bad("an option needs a text")),
        }
    }

    /// Makes one change.
    pub fn edit(&mut self, edit: &TreeEdit) -> Result<()> {
        match edit {
            TreeEdit::Line {
                on,
                speaker,
                speech,
                name,
            } => {
                let event = self.event(*speaker, speech)?;
                let payload = line_payload(&mut self.tree, *speaker, event)?;
                self.add(on, node(KIND_LINE, 1, payload), name)?;
            }
            TreeEdit::Choice {
                on,
                options,
                seconds,
                timeout,
                name,
            } => {
                if options.is_empty() || options.len() > PLAYER_OPTIONS.len() {
                    return Err(bad(format!(
                        "a choice has 1 to {} options",
                        PLAYER_OPTIONS.len()
                    )));
                }
                if timeout.is_some() && seconds.is_none() {
                    return Err(bad("`timeout` needs `seconds`: the time to answer"));
                }
                let payload = choice_payload(&self.tree, *seconds);
                // Options without a target go where the branch led.
                let mut targets = Vec::new();
                for o in options {
                    targets.push(o.to.as_ref().map(|t| self.at(t)).transpose()?);
                }
                let timeout = timeout.as_ref().map(|t| self.at(t)).transpose()?;
                let labels: Vec<String> = options
                    .iter()
                    .map(|o| self.label(o))
                    .collect::<Result<_>>()?;
                let new = self.add(on, node(KIND_CHOICE, CHOICE_SLOTS, payload), name)?;
                let next = self.tree.nodes[new].children[0];
                let moved = |t: usize| if t >= new { t + 1 } else { t };
                let mut children = vec![None; CHOICE_SLOTS];
                for ((&slot, target), label) in PLAYER_OPTIONS.iter().zip(targets).zip(&labels) {
                    children[slot] = target.map(moved).or(next);
                    self.tree.set_option_label(new, slot, label)?;
                }
                if seconds.is_some() {
                    children[OPTION_TIMEOUT] = timeout.map(moved).or(next);
                }
                self.tree.nodes[new].children = children;
            }
            TreeEdit::Option {
                choice,
                place,
                option,
            } => {
                let at = self.choice(choice)?;
                let free = |d: &Dialogue, slot: usize| {
                    d.option_label(at, slot).is_none()
                        && d.nodes[at].children.get(slot).copied().flatten().is_none()
                };
                let slot = match place {
                    Some(p) => {
                        let slot = slot_of(*p)?;
                        if !free(&self.tree, slot) {
                            return Err(bad(format!(
                                "choice node {at} already has an option at place {p}"
                            )));
                        }
                        slot
                    }
                    None => PLAYER_OPTIONS
                        .into_iter()
                        .find(|&s| free(&self.tree, s))
                        .ok_or_else(|| {
                            bad(format!(
                                "choice node {at} has {} options already: the game shows no more",
                                PLAYER_OPTIONS.len()
                            ))
                        })?,
                };
                let to = match &option.to {
                    Some(t) => Some(self.at(t)?),
                    None => self.end(),
                };
                let label = self.label(option)?;
                self.tree.nodes[at].children.resize(CHOICE_SLOTS, None);
                self.tree.nodes[at].children[slot] = to;
                self.tree.set_option_label(at, slot, &label)?;
            }
            TreeEdit::Condition {
                on,
                variable,
                value,
                then,
                name,
            } => {
                let then = then.as_ref().map(|t| self.at(t)).transpose()?;
                let mut new = node(KIND_IF_EQUAL, 2, value.words(*variable)?);
                new.children[1] = then;
                let at = self.add(on, new, name)?;
                let next = self.tree.nodes[at].children[0];
                let yes = &mut self.tree.nodes[at].children[1];
                *yes = yes.or(next);
            }
            TreeEdit::Set {
                on,
                variable,
                value,
                name,
            } => {
                self.add(on, node(KIND_ASSIGN, 1, value.words(*variable)?), name)?;
            }
            TreeEdit::Flag { on, flag, name } => {
                if *flag >= variables::FLAGS {
                    return Err(bad(format!(
                        "the NPC has flags 0 to {}",
                        variables::FLAGS - 1
                    )));
                }
                let payload = vec![variables::FLAG_BASE + flag];
                self.add(on, node(KIND_SET_FLAG, 1, payload), name)?;
            }
            TreeEdit::Link { from, to } => {
                let (node, to) = (self.at(&from.node)?, self.at(to)?);
                self.tree.set_child(node, from.branch, Some(to))?;
            }
            TreeEdit::Remove { node, to } => {
                let at = self.at(node)?;
                let to = to.as_ref().map(|t| self.at(t)).transpose()?;
                if to == Some(at) {
                    return Err(bad("what led to a removed node cannot lead to it"));
                }
                self.remove(at, to)?;
            }
            TreeEdit::RemoveOption { choice, place } => {
                let at = self.choice(choice)?;
                let slot = slot_of(*place)?;
                self.tree.set_option_label(at, slot, "")?;
                if let Some(c) = self.tree.nodes[at].children.get_mut(slot) {
                    *c = None;
                }
            }
            TreeEdit::MoveOption { choice, place, to } => {
                let at = self.choice(choice)?;
                let (from, to) = (slot_of(*place)?, slot_of(*to)?);
                let order = |s: usize| PLAYER_OPTIONS.iter().position(|&p| p == s).unwrap_or(0);
                let (mut a, b) = (order(from), order(to));
                while a != b {
                    let next = if a < b { a + 1 } else { a - 1 };
                    self.tree
                        .swap_options(at, PLAYER_OPTIONS[a], PLAYER_OPTIONS[next])?;
                    a = next;
                }
            }
            TreeEdit::Prune => {
                while let Some(i) = super::check::reached(&self.tree)
                    .iter()
                    .zip(&self.tree.nodes)
                    .rposition(|(seen, n)| !seen && n.kind != KIND_END)
                {
                    self.remove(i, None)?;
                }
            }
        }
        Ok(())
    }

    fn choice(&self, node: &NodeName) -> Result<usize> {
        let at = self.at(node)?;
        if self.tree.nodes[at].kind != KIND_CHOICE {
            return Err(bad(format!("node {at} is not a choice")));
        }
        Ok(at)
    }

    fn remove(&mut self, at: usize, to: Option<usize>) -> Result<()> {
        if let Some(to) = to {
            if at == 0 || self.tree.nodes[at].kind == KIND_END {
                return Err(bad("the start node and the end node cannot be removed"));
            }
            for (parent, branch) in self.tree.parents(at) {
                self.tree.nodes[parent].children[branch] = Some(to);
            }
        }
        self.tree.remove_node(at)?;
        self.renumbered(|i| match i {
            i if i == at => None,
            i if i > at => Some(i - 1),
            i => Some(i),
        });
        Ok(())
    }
}

/// The option slot of place `p` on the screen: 0 left, 1 right, 2 bottom, 3 top.
pub fn slot_of(p: usize) -> Result<usize> {
    PLAYER_OPTIONS
        .get(p)
        .copied()
        .ok_or_else(|| bad(format!("a choice has places 0 to 3, not {p}")))
}

/// The hash of a speech event given by name or as `0x…` or eight digits.
pub fn event_of(text: &str) -> Result<u32> {
    let text = text.trim();
    let hex = text
        .strip_prefix("0x")
        .or((text.len() == 8).then_some(text));
    if let Some(hash) = hex.and_then(|h| u32::from_str_radix(h, 16).ok()) {
        return Ok(hash);
    }
    crate::voice::check_event(text)?;
    Ok(string_id(text))
}

fn node(kind: u32, children: usize, payload: Vec<u32>) -> Node {
    Node {
        kind,
        children: vec![None; children],
        payload: Some(payload),
    }
}

/// The payload of a new line: that of a line of the same speaker with
/// another event. When the speaker says nothing yet, the clips are those the
/// dialogue has for the actor, or those of the other one for this actor (the
/// game itself uses `f2f_player_talk_neutral_1` for both).
pub fn line_payload(d: &mut Dialogue, speaker: u32, event: u32) -> Result<Vec<u32>> {
    if !(1..=2).contains(&speaker) {
        return Err(bad("the speaker is 1 (the player) or 2 (the NPC)"));
    }
    let lines = || d.nodes.iter().filter(|n| n.kind == KIND_LINE);
    let own = |n: &&Node| n.word(LINE_SPEAKER) == Some(speaker);
    let same = lines()
        .filter(own)
        .find(|n| n.word(LINE_ANIM_LISTENER) != Some(NONE))
        .or_else(|| lines().find(own));
    let any = same.or_else(|| lines().next());
    let mut p = any.and_then(|n| n.payload.clone()).unwrap_or_else(|| {
        let mut p = vec![0; LINE_WORDS];
        p[1..5].copy_from_slice(&[0x14, 8, 8, 1]);
        p[11] = NONE;
        p[LINE_ANIM_LISTENER] = NONE;
        p[14] = 0x1A94;
        p[15] = 1.0f32.to_bits();
        p
    });
    let same = same.is_some();
    p[LINE_SPEAKER] = speaker;
    p[LINE_EVENT] = event;
    p[LINE_STATE] = NONE;
    if !same {
        p[LINE_ANIM_SPEAKER] = speaker_group(d, speaker);
        if p[LINE_ANIM_LISTENER] == NONE {
            p[LINE_ANIM_LISTENER] = group_with(d, CLIP_LISTEN, 0).unwrap_or(NONE);
        }
    }
    Ok(p)
}

/// A group whose clips all have the flags `with` and none of `without`.
fn group_with(d: &Dialogue, with: u32, without: u32) -> Option<u32> {
    let fits = |g: &Vec<u32>| {
        !g.is_empty()
            && g.iter().all(|&a| {
                d.animations
                    .get(a as usize)
                    .is_some_and(|a| a.flags & with == with && a.flags & without == 0)
            })
    };
    d.groups.iter().position(fits).map(|g| g as u32)
}

fn speaker_group(d: &mut Dialogue, speaker: u32) -> u32 {
    let (own, other) = match speaker {
        1 => (CLIP_PLAYER, CLIP_NPC),
        _ => (CLIP_NPC, CLIP_PLAYER),
    };
    if let Some(g) = group_with(d, own, CLIP_LISTEN) {
        return g;
    }
    let Some(from) = group_with(d, other, CLIP_LISTEN) else {
        return NONE;
    };
    let mut group = Vec::new();
    for a in d.groups[from as usize].clone() {
        let mut clip = d.animations[a as usize].clone();
        clip.flags = clip.flags & !other | own;
        group.push(d.animations.len() as u32);
        d.animations.push(clip);
    }
    d.groups.push(group);
    d.groups.len() as u32 - 1
}

/// The payload of a new choice: that of a choice the dialogue has, else what
/// most choices of the game have.
pub fn choice_payload(d: &Dialogue, seconds: Option<f32>) -> Vec<u32> {
    let mut p = d
        .nodes
        .iter()
        .find(|n| n.kind == KIND_CHOICE)
        .and_then(|n| n.payload.clone())
        .unwrap_or_else(|| {
            let idle = group_with(d, CLIP_LISTEN, 0).unwrap_or(NONE);
            let mut p = vec![0; CHOICE_LABELS + CHOICE_SLOTS];
            p[dlg::CHOICE_ANIMS[0]] = idle;
            p[dlg::CHOICE_ANIMS[1]] = idle;
            p[5] = 0x40102;
            p[8] = 0x1080;
            p[9] = 8;
            p[10] = 8;
            p
        });
    p[0] = seconds.unwrap_or(-1.0).to_bits();
    p[CHOICE_LABELS..CHOICE_LABELS + CHOICE_SLOTS].fill(NONE);
    p
}

/// What [`apply`] and [`super::create::create`] recorded.
#[derive(Debug, Clone, Default, Serialize)]
pub struct Recorded {
    /// Numbers of the new nodes that were given names.
    pub nodes: BTreeMap<String, usize>,
    /// Names of the strings added.
    pub strings: Vec<String>,
    /// Voice lines made: speech event and what was recorded.
    pub lines: Vec<(String, VoiceLineReport)>,
    /// Lines that got silence as they have no recording yet (event names).
    pub silent: Vec<String>,
    /// What [`Catalog::check`] says about the result and did not before.
    pub issues: Vec<super::check::Issue>,
}

/// The chatter sets new words go to, by speaker; what is not given is found
/// from who starts the dialogue.
pub type Voices = BTreeMap<u32, ResourceKey>;

/// Edits a dialogue: the tree, its new strings and voice lines, as one
/// operation of the workspace.
pub fn apply(
    game: &GameInstance,
    ws: &mut Workspace,
    catalog: &Catalog,
    dialogue: &DialogueRef,
    edits: &[TreeEdit],
    voices: &Voices,
) -> Result<Recorded> {
    let before = super::load(game, Some(ws), dialogue)?;
    let mut names = Names::new(game, ws, catalog, &dialogue.name);
    let mut fresh = |kind: &str| names.next(kind);
    let mut editor = Editor::new(before.clone(), &mut fresh);
    for (i, edit) in edits.iter().enumerate() {
        editor
            .edit(edit)
            .map_err(|e| bad(format!("change {}: {e}", i + 1)))?;
    }
    let (tree, strings, lines) = (
        editor.tree.clone(),
        editor.strings.clone(),
        editor.lines.clone(),
    );
    let mut out = Recorded {
        nodes: editor.named(),
        ..Default::default()
    };
    let usages = catalog.usages_of(dialogue).to_vec();
    let label = format!("Edit the dialogue {}", short(&dialogue.name));
    crate::level::edit::as_one(
        ws,
        |ws| {
            super::save(game, ws, dialogue, &tree, &label)?;
            add_texts(game, ws, catalog, &strings, &mut out)?;
            add_lines(game, ws, catalog, &usages, voices, &lines, &mut out)
        },
        |_| label.clone(),
    )?;
    let languages = super::language_strings(game, Some(ws), &catalog.languages);
    out.issues = super::check::new_issues(
        checked(catalog, &usages, &tree, &languages, &out),
        &catalog.check(dialogue, &before, &languages),
    );
    Ok(out)
}

/// The issues of a tree whose new voice lines the catalog does not have yet.
pub(super) fn checked(
    catalog: &Catalog,
    usages: &[Usage],
    tree: &Dialogue,
    languages: &[(String, crate::resource::lh2::StringTable)],
    done: &Recorded,
) -> Vec<super::check::Issue> {
    let made: Vec<u32> = done.lines.iter().map(|(e, _)| string_id(e)).collect();
    super::check::check(
        tree,
        super::check::Facts {
            sound: Some(&|speaker, event| {
                if made.contains(&event) {
                    super::check::Sound::Heard
                } else {
                    catalog.sound(usages, speaker, event)
                }
            }),
            text: Some(&|name| {
                languages
                    .iter()
                    .map(|(code, table)| (code.clone(), super::lookup(table, name)))
                    .collect()
            }),
        },
    )
}

pub(super) fn short(name: &str) -> &str {
    name.rsplit('/').next().unwrap_or(name)
}

pub(super) fn add_texts(
    game: &GameInstance,
    ws: &mut Workspace,
    catalog: &Catalog,
    strings: &[NewString],
    out: &mut Recorded,
) -> Result<()> {
    for s in strings {
        crate::text::plan_add(game, ws, &catalog.text_index, &catalog.languages, s)?
            .commit(ws, game)?;
        out.strings.push(s.name.clone());
    }
    Ok(())
}

/// The chatter set `speaker` talks with: the one given, Dominic's for the
/// player, that of the character for the NPC. A dialogue several characters
/// with different voices start needs it given.
pub fn voice_for(
    game: &GameInstance,
    catalog: &Catalog,
    usages: &[Usage],
    voices: &Voices,
    speaker: u32,
) -> Result<ResourceKey> {
    if let Some(key) = voices.get(&speaker) {
        return Ok(key.clone());
    }
    if speaker == 1 {
        return catalog.voice_key(game, PLAYER_VOICE).ok_or_else(|| {
            bad("the game does not have the player's chatter set: name the one to use")
        });
    }
    let mut found: Vec<(String, ResourceKey)> = Vec::new();
    for u in usages {
        let key = catalog
            .voices_of(u)
            .into_iter()
            .find_map(|id| catalog.voice_key(game, id));
        if let Some(key) = key
            && !found.iter().any(|(_, k)| *k == key)
        {
            found.push((u.object.clone(), key));
        }
    }
    match found.as_slice() {
        [(_, key)] => Ok(key.clone()),
        [] => Err(bad(
            "it is not known who speaks: no character with a chatter set starts this dialogue; \
             name the chatter set of the NPC",
        )),
        many => Err(bad(format!(
            "characters with different voices start this dialogue; name the chatter set that gets \
             the new line: {}",
            many.iter()
                .take(6)
                .map(|(who, key)| format!("{key} ({who})"))
                .collect::<Vec<_>>()
                .join(", ")
        ))),
    }
}

pub(super) fn add_lines(
    game: &GameInstance,
    ws: &mut Workspace,
    catalog: &Catalog,
    usages: &[Usage],
    voices: &Voices,
    lines: &[WantedLine],
    out: &mut Recorded,
) -> Result<()> {
    for line in lines {
        let chv = voice_for(game, catalog, usages, voices, line.speaker)?;
        let pcm = match &line.audio {
            Some(path) => read_audio_file(path)?,
            None => {
                out.silent.push(line.event.clone());
                silence(line.say.main())
            }
        };
        let mut subtitles: Vec<(String, String)> = line.say.each().into_iter().collect();
        if !subtitles.iter().any(|(l, _)| l == "en") {
            subtitles.insert(0, ("en".into(), line.say.main().to_owned()));
        }
        let new = NewVoiceLine {
            chv,
            event: line.event.clone(),
            name: line.event.to_ascii_lowercase(),
            subtitles,
            weight: 1.0,
            only: true,
            category: None,
            every_copy: true,
        };
        let label = format!("New voice line {}", line.event);
        let report = crate::voice::add_line(game, ws, &pcm, &new, &label)?;
        out.lines.push((line.event.clone(), report));
    }
    Ok(())
}

/// Silence as long as it takes to read `text`: 14 letters a second, 1.5 s
/// at least, so that the subtitle stays on the screen.
pub fn silence(text: &str) -> Pcm {
    let seconds = (text.chars().count() as f32 / 14.0 + 0.5).max(1.5);
    Pcm {
        channels: 1,
        sample_rate: SPEECH_RATE,
        samples: vec![0; (seconds * SPEECH_RATE as f32) as usize],
    }
}

/// Names for the strings and events of new nodes.
pub(super) struct Names<'a> {
    catalog: &'a Catalog,
    /// The strings of the game as the workspace has them.
    strings: HashSet<u32>,
    seed: String,
    count: usize,
}

impl<'a> Names<'a> {
    pub fn new(game: &GameInstance, ws: &Workspace, catalog: &'a Catalog, dialogue: &str) -> Self {
        Self {
            catalog,
            strings: super::language_strings(game, Some(ws), &catalog.languages)
                .into_iter()
                .flat_map(|(_, t)| t.hashes)
                .collect(),
            // The number of the operation: a second edit of the dialogue
            // does not start with the names of the first.
            seed: identity::seed(ws, &format!("dialogue/{dialogue}/{}", ws.head())),
            count: 0,
        }
    }

    /// `doctor_dlg_<8 digits>`, free among the speech events and strings.
    pub fn next(&mut self, kind: &str) -> String {
        loop {
            self.count += 1;
            let text = format!("{}/{kind}{}", self.seed, self.count);
            let sha = crate::workspace::store::sha256_hex(text.as_bytes());
            let name = format!("doctor_dlg_{}", &sha[..8]);
            let hash = string_id(&name);
            if !self.catalog.event_names.contains_key(&hash) && !self.strings.contains(&hash) {
                return name;
            }
        }
    }
}
