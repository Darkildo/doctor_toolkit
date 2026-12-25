//! A new conversation: its stream, the tree, the texts of the options, the
//! voice lines, and who starts it.
//!
//! A [`Script`] is the conversation as a person writes it: who says what,
//! what can be answered, where it goes. [`create`] makes of it what the game
//! has for every one of its dialogues (`docs/formats/dialogues.md` §2.4):
//!
//! - a stream `gf2/globalfolder/dlg/<name>` below `gf2/globals_global` with
//!   the animation banks of a dialogue of the game;
//! - a tree in the shape of the game's: the opening assignments, a test
//!   whether the character was talked to before, one end node at the end;
//! - a string for every new option in the tables of every language, and a
//!   voice line for the new words of every line ([`crate::voice`]);
//! - an object of the level's logic that gives the conversation to a
//!   character ([`Start`]).

use std::collections::BTreeMap;

use serde::{Deserialize, Serialize};

use super::edit::{
    Editor, Names, NodeName, OptionText, Recorded, Speech, Texts, ValueText, VoiceKeys, add_lines,
    add_texts, checked, choice_payload, line_payload, voices_of,
};
use super::{Catalog, Usage, variables};
use crate::container::ustream::ResourceHeader;
use crate::create::{IdForm, type_defaults};
use crate::game::{GameInstance, ResourceIndex};
use crate::level::edit::{GroupAt, add_empty_at, as_one, current_group_at, set_group};
use crate::resource::dlg::{
    CHOICE_SLOTS, Dialogue, KIND_ASSIGN, KIND_CHOICE, KIND_END, KIND_IF_EQUAL, KIND_LINE,
    KIND_SET_FLAG, Node, OPTION_TIMEOUT, PLAYER_OPTIONS, TYPE_DLG,
};
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::workspace::{NewResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::zone_ops::{CloneParams, NewStreamParams, parse_group};
use crate::{Error, Result, identity};

/// The folder of the dialogue streams.
pub const FOLDER: &str = "gf2/globalfolder/dlg";
/// The dialogue whose clips a new one gets when none is named: the ticket
/// agent's, which has talking and listening clips of both actors.
pub const DEFAULT_CLIPS: &str = "0823c6d1";

fn bad(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

/// A conversation as it is written.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Script {
    /// Name of the dialogue: lower-case letters, digits and `_`.
    pub name: String,
    /// A dialogue of the game to take the animations from.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub clips: Option<String>,
    /// The conversation; it starts with the first one.
    pub nodes: Vec<ScriptNode>,
    /// Where the conversation starts when the character was talked to
    /// before; without it every conversation starts the same.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub again: Option<String>,
    /// Chatter sets (`gf2/globals_global:chv:18c7062e`) new words of
    /// `player` and `npc` are recorded into, when they are not found from who
    /// starts the dialogue.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub voices: BTreeMap<Who, VoiceKeys>,
    /// What starts the conversation; it can also be set later.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub start: Option<Start>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Who {
    Player,
    Npc,
}

impl Who {
    pub fn speaker(self) -> u32 {
        match self {
            Self::Player => 1,
            Self::Npc => 2,
        }
    }
}

/// One step of a conversation: a line (`who` with `say` or `event`), a
/// choice (`options`), a condition (`when`), an assignment (`set`) or a
/// result.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct ScriptNode {
    /// Name other steps lead here by.
    #[serde(skip_serializing_if = "String::is_empty")]
    pub id: String,
    /// The step after this one; the next in the list when not given, `end`
    /// for the end of the conversation.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub next: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub who: Option<Who>,
    /// New words, one text or one per language.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub say: Option<Texts>,
    /// A sound file with them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio: Option<std::path::PathBuf>,
    /// Recordings of voices of their own, as [`Speech::recordings`].
    #[serde(skip_serializing_if = "BTreeMap::is_empty")]
    pub recordings: BTreeMap<String, std::path::PathBuf>,
    /// A speech event of the game instead of new words.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub event: Option<String>,
    /// Up to four answers: left, right, bottom, top.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub options: Vec<OptionText>,
    /// Seconds to answer; no limit when not given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub seconds: Option<f32>,
    /// Where the conversation goes when the time is over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub timeout: Option<String>,
    /// A condition: goes to `then` when the variable has the value.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub when: Option<VariableValue>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub then: Option<String>,
    /// Sets a variable of the game.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub set: Option<VariableValue>,
    /// 1, 2 or 3: after this step the character sends the message its
    /// settings name for the result (1 is the success).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub result: Option<usize>,
}

#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct VariableValue {
    pub variable: u32,
    #[serde(default = "yes")]
    pub value: ValueText,
}

fn yes() -> ValueText {
    ValueText::Bool(true)
}

/// What gives a conversation to a character.
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Start {
    /// The SimGroup: `<stream>#<resource>`, or the key of one the workspace
    /// added.
    pub group: String,
    /// An object there that names a dialogue already: a `CommonNPC` (the
    /// character always has this conversation), a `ChangeNPCSettings` or a
    /// `ChangeDialog`. Without it a new `ChangeNPCSettings` is made.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub object: Option<usize>,
    /// New object: the message on which the character gets the conversation,
    /// such as the one its `SpawnPoint` sends (attribute 6) when it is there.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    /// New object: GUID of the character (`CommonNPC`); the sender of the
    /// message when not given.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub npc: Option<String>,
    /// Messages the character sends for the results 1, 2 and 3.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub results: Vec<String>,
    /// Message when the conversation starts.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started: Option<String>,
    /// Message when it is over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub finished: Option<String>,
}

/// What [`create`] made.
#[derive(Debug, Clone, Serialize)]
pub struct Created {
    /// The new stream, `gf2/globalfolder/dlg/<name>`.
    pub stream: String,
    /// The path logic objects name it by.
    pub path: String,
    pub resource: ResourceKey,
    /// The object that starts it: SimGroup and index.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub started_by: Option<(String, usize)>,
    #[serde(flatten)]
    pub recorded: Recorded,
}

/// The path logic objects name dialogue stream `stream` by.
pub fn path_of(stream: &str) -> String {
    stream.replace('/', "\\")
}

/// Checks a dialogue name.
pub fn check_name(name: &str) -> Result<()> {
    let ok = (1..=40).contains(&name.len())
        && name
            .bytes()
            .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_');
    if ok {
        Ok(())
    } else {
        Err(bad(format!(
            "bad dialogue name `{name}`: use 1 to 40 lower-case letters, digits and `_`"
        )))
    }
}

/// The numbers the steps of a script get in the tree.
struct Plan<'a> {
    script: &'a Script,
    /// First node of every step.
    first: Vec<usize>,
    end: usize,
}

impl Plan<'_> {
    fn by_id(&self, id: &str) -> Result<usize> {
        if id == "end" {
            return Ok(self.end);
        }
        self.script
            .nodes
            .iter()
            .position(|n| !n.id.is_empty() && n.id == id)
            .map(|i| self.first[i])
            .ok_or_else(|| bad(format!("nothing in the conversation is called `{id}`")))
    }

    /// The node after step `i`.
    fn next(&self, i: usize) -> Result<usize> {
        match &self.script.nodes[i].next {
            Some(id) => self.by_id(id),
            None => Ok(self.first.get(i + 1).copied().unwrap_or(self.end)),
        }
    }
}

fn assign(variable: u32, value: u32, next: usize) -> Node {
    Node {
        kind: KIND_ASSIGN,
        children: vec![Some(next)],
        payload: Some(vec![0, 0, variable, value]),
    }
}

/// Builds the tree of a script. `editor` holds the tree whose clips are used
/// and collects the strings and voice lines; the numbers of the steps with a
/// name are returned with the tree.
pub fn build(
    script: &Script,
    editor: &mut Editor<'_>,
) -> Result<(Dialogue, BTreeMap<String, usize>)> {
    if script.nodes.is_empty() {
        return Err(bad("the conversation has no steps"));
    }
    let results = script.nodes.iter().any(|n| {
        let set = (n.set.as_ref()).is_some_and(|s| variables::RESULTS.contains(&s.variable));
        n.result.is_some() || set
    });
    // The opening: every dialogue of the game that shows a menu writes the
    // two variables; one without results of its own reports success.
    let mut opening: Vec<u32> = variables::OPENING.to_vec();
    if !results {
        opening.push(variables::RESULTS[0]);
    }
    let test = script.again.is_some();
    let mut at = opening.len() + if test { 2 } else { 0 };
    let mut first = Vec::with_capacity(script.nodes.len());
    for (i, n) in script.nodes.iter().enumerate() {
        let place = || match n.id.as_str() {
            "" => format!("step {}", i + 1),
            id => format!("step `{id}`"),
        };
        if n.id == "end" {
            return Err(bad("`end` is the end of the conversation, not a name"));
        }
        if !n.id.is_empty() && script.nodes[..i].iter().any(|o| o.id == n.id) {
            return Err(bad(format!("two steps are called `{}`", n.id)));
        }
        let line = n.say.is_some() || n.event.is_some();
        let kinds = [
            line,
            !n.options.is_empty(),
            n.when.is_some(),
            n.set.is_some(),
        ];
        let count = kinds.iter().filter(|&&k| k).count();
        if count > 1 {
            return Err(bad(format!(
                "{} is two things at once: a line, a choice, a condition and an assignment are \
                 steps of their own",
                place()
            )));
        }
        if count == 0 && n.result.is_none() {
            return Err(bad(format!("{} does nothing", place())));
        }
        if line && n.who.is_none() {
            return Err(bad(format!("{}: `who` says it, player or npc?", place())));
        }
        if n.result.is_some_and(|r| !(1..=3).contains(&r)) {
            return Err(bad(format!("{}: the results are 1, 2 and 3", place())));
        }
        if n.result.is_some() && (n.when.is_some() || !n.options.is_empty()) {
            return Err(bad(format!(
                "{}: a result goes with a line or a step of its own",
                place()
            )));
        }
        first.push(at);
        at += count + n.result.is_some() as usize;
    }
    let plan = Plan {
        script,
        first,
        end: at,
    };
    let mut nodes = Vec::with_capacity(at + 1);
    if let Some(again) = &script.again {
        nodes.push(Node {
            kind: KIND_IF_EQUAL,
            children: vec![Some(plan.by_id(again)?), Some(1)],
            payload: Some(vec![0, 0, variables::FIRST_FLAG + variables::FLAG_MET, 0]),
        });
        nodes.push(Node {
            kind: KIND_SET_FLAG,
            children: vec![Some(2)],
            payload: Some(vec![variables::FLAG_BASE + variables::FLAG_MET]),
        });
    }
    for v in opening {
        let next = nodes.len() + 1;
        nodes.push(assign(v, 1, next));
    }
    // Option labels are set when every choice is in the tree.
    let mut labels: Vec<(usize, usize, String)> = Vec::new();
    for (i, n) in script.nodes.iter().enumerate() {
        let next = plan.next(i)?;
        let after = if n.result.is_some() {
            nodes.len() + 1
        } else {
            next
        };
        if let Some(who) = n.who.filter(|_| n.say.is_some() || n.event.is_some()) {
            let speech = Speech {
                event: n.event.clone(),
                say: n.say.clone(),
                audio: n.audio.clone(),
                recordings: n.recordings.clone(),
            };
            let event = editor.event(who.speaker(), &speech)?;
            nodes.push(Node {
                kind: KIND_LINE,
                children: vec![Some(after)],
                payload: Some(line_payload(&mut editor.tree, who.speaker(), event)?),
            });
        } else if !n.options.is_empty() {
            if n.options.len() > PLAYER_OPTIONS.len() {
                return Err(bad(format!(
                    "a choice has 1 to {} options",
                    PLAYER_OPTIONS.len()
                )));
            }
            if n.timeout.is_some() && n.seconds.is_none() {
                return Err(bad("`timeout` needs `seconds`: the time to answer"));
            }
            let at = nodes.len();
            let mut children = vec![None; CHOICE_SLOTS];
            for (&slot, option) in PLAYER_OPTIONS.iter().zip(&n.options) {
                children[slot] = Some(match &option.to {
                    Some(NodeName::Name(id)) => plan.by_id(id)?,
                    Some(NodeName::Number(_)) => {
                        return Err(bad("`to` of an option is the `id` of a step"));
                    }
                    None => next,
                });
                labels.push((at, slot, editor.label(option)?));
            }
            if n.seconds.is_some() {
                children[OPTION_TIMEOUT] = Some(match &n.timeout {
                    Some(id) => plan.by_id(id)?,
                    None => next,
                });
            }
            nodes.push(Node {
                kind: KIND_CHOICE,
                children,
                payload: Some(choice_payload(&editor.tree, n.seconds)),
            });
        } else if let Some(when) = &n.when {
            let then = n
                .then
                .as_ref()
                .ok_or_else(|| bad("a condition needs `then`: where it goes when it is met"))?;
            nodes.push(Node {
                kind: KIND_IF_EQUAL,
                children: vec![Some(next), Some(plan.by_id(then)?)],
                payload: Some(when.value.words(when.variable)?),
            });
        } else if let Some(set) = &n.set {
            nodes.push(Node {
                kind: KIND_ASSIGN,
                children: vec![Some(after)],
                payload: Some(set.value.words(set.variable)?),
            });
        }
        if let Some(r) = n.result {
            nodes.push(assign(variables::RESULTS[r - 1], 1, next));
        }
    }
    nodes.push(Node {
        kind: KIND_END,
        children: Vec::new(),
        payload: None,
    });
    let mut tree = Dialogue {
        labels: vec![
            String::new();
            CHOICE_SLOTS * nodes.iter().filter(|n| n.kind == KIND_CHOICE).count()
        ],
        nodes,
        groups: editor.tree.groups.clone(),
        animations: editor.tree.animations.clone(),
    };
    for (node, option, label) in labels {
        tree.set_option_label(node, option, &label)?;
    }
    tree.renumber();
    let named = script
        .nodes
        .iter()
        .zip(&plan.first)
        .filter(|(n, _)| !n.id.is_empty())
        .map(|(n, &at)| (n.id.clone(), at))
        .collect();
    Ok((tree, named))
}

/// Makes a new dialogue (see the module documentation), as one operation of
/// the workspace. `taken` says which object GUIDs the game has.
pub fn create(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    catalog: &Catalog,
    script: &Script,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Created> {
    check_name(&script.name)?;
    let stream = format!("{FOLDER}/{}", script.name);
    if catalog.find(&stream).is_some() || game.find_stream(&stream).is_some() {
        return Err(bad(format!(
            "there is already a dialogue `{}`: choose another name",
            script.name
        )));
    }
    let clips = script.clips.as_deref().unwrap_or(DEFAULT_CLIPS);
    let from = catalog
        .find(clips)
        .ok_or_else(|| bad(format!("no dialogue `{clips}` to take the animations from")))?;
    let voices = voices_of(&script.voices)?;
    let mut names = Names::new(game, ws, catalog, &stream);
    let mut fresh = |kind: &str| names.next(kind);
    let mut editor = Editor::new(super::load(game, Some(ws), from)?, &mut fresh);
    let (tree, nodes) = build(script, &mut editor)?;
    let data = tree.to_bytes()?;
    let (strings, lines) = (editor.strings.clone(), editor.lines.clone());
    let banks: Vec<usize> = game
        .open_stream(from.stream)?
        .layout()
        .resources
        .iter()
        .enumerate()
        .filter(|(_, r)| r.header.type_id != TYPE_DLG)
        .map(|(i, _)| i)
        .collect();
    let mut out = Recorded {
        nodes,
        ..Default::default()
    };
    let path = path_of(&stream);
    let label = format!("New dialogue {}", script.name);
    let (resource, started_by, usages) = as_one(
        ws,
        |ws| {
            crate::zone_ops::add_stream(
                game,
                ws,
                &NewStreamParams {
                    name: stream.clone(),
                    parent: crate::voice::GLOBAL_STREAM.into(),
                    ..Default::default()
                },
            )?;
            if !banks.is_empty() {
                crate::zone_ops::clone_resources(
                    game,
                    index,
                    ws,
                    &CloneParams {
                        stream: from.name.clone(),
                        indices: banks,
                        to: Some(stream.clone()),
                        ..Default::default()
                    },
                )?;
            }
            let seed = identity::seed(ws, &format!("{stream}:dlg"));
            let ids =
                ws.used_ids(index)
                    .new_ids(IdForm::for_type(TYPE_DLG), TYPE_DLG, &[0; 4], &seed);
            let defaults = type_defaults(TYPE_DLG);
            let header = ResourceHeader {
                mem_policy: defaults.mem_policy,
                alignment: defaults.alignment,
                type_id: TYPE_DLG,
                ids,
                data_size: 0,
            };
            let key = ResourceKey::new(&stream, &header);
            ws.add_resources(
                game,
                &label,
                &[NewResourceEdit {
                    stream: stream.clone(),
                    header,
                    data: data.clone(),
                    storage: StorageChoice::Raw,
                    before: None,
                }],
            )?;
            add_texts(game, ws, catalog, &strings, &mut out)?;
            let (started, usages) = match &script.start {
                Some(start) => {
                    let (at, usages) = attach(game, index, ws, &path, start, taken)?;
                    (Some(at), usages)
                }
                None => (None, Vec::new()),
            };
            add_lines(game, ws, catalog, &usages, &voices, &lines, &mut out)?;
            Ok((key, started, usages))
        },
        |_| label.clone(),
    )?;
    let languages = super::language_strings(game, Some(ws), &catalog.languages);
    out.issues = checked(catalog, &usages, &tree, &languages, &out);
    Ok(Created {
        stream,
        path,
        resource,
        started_by,
        recorded: out,
    })
}

/// The attribute of an object that names its dialogue: `(packet, index)`.
fn dialogue_attribute(class: u32) -> Option<(u32, u16)> {
    match class {
        super::COMMON_NPC => Some((super::NPC, 5)),
        super::CHANGE_NPC_SETTINGS => Some((super::CHANGE_NPC_SETTINGS, 27)),
        super::CHANGE_DIALOG => Some((super::CHANGE_DIALOG, 3)),
        _ => None,
    }
}

/// Lets the logic of a level start the dialogue at `path` (one undoable
/// operation): sets the dialogue of an object, or adds a `ChangeNPCSettings`
/// that gives it to a character on a message. Returns the SimGroup, the
/// object and what it starts.
pub fn attach(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    path: &str,
    start: &Start,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<((String, usize), Vec<Usage>)> {
    let group = parse_group(game, &start.group)?;
    let label = format!(
        "Start the dialogue {}",
        super::edit::short(&path.replace('\\', "/"))
    );
    let object = as_one(
        ws,
        |ws| match start.object {
            Some(object) => {
                give(game, ws, &group, object, path, start, &label)?;
                Ok(object)
            }
            None => {
                if start.message.as_deref().is_none_or(|m| m.trim().is_empty()) {
                    return Err(bad(
                        "name the object that starts the dialogue, or the message a new one waits \
                         for",
                    ));
                }
                let (object, _) = add_empty_at(
                    game,
                    index,
                    ws,
                    &group,
                    super::CHANGE_NPC_SETTINGS,
                    None,
                    taken,
                )?;
                give(game, ws, &group, object, path, start, &label)?;
                Ok(object)
            }
        },
        |_| label.clone(),
    )?;
    let g = current_group_at(game, ws, &group)?;
    let (stream, resource) = match &group {
        GroupAt::Game(at) => (at.stream, at.resource),
        GroupAt::Added(_) => (usize::MAX, usize::MAX),
    };
    let mut scan = super::Scan::default();
    super::usages_of(&g.encode(), stream, resource, &mut scan)?;
    let usages = scan
        .usages
        .into_iter()
        .filter(|(p, u)| p.eq_ignore_ascii_case(path) && u.index == object)
        .map(|(_, u)| u)
        .collect();
    Ok(((start.group.clone(), object), usages))
}

fn give(
    game: &GameInstance,
    ws: &mut Workspace,
    group: &GroupAt,
    object: usize,
    path: &str,
    start: &Start,
    label: &str,
) -> Result<()> {
    let mut g = current_group_at(game, ws, group)?;
    let class = g
        .objects
        .get(object)
        .ok_or_else(|| bad(format!("{} has no object {object}", start.group)))?
        .class;
    let (packet, attr) = dialogue_attribute(class).ok_or_else(|| {
        bad(format!(
            "object {object} starts no dialogue: a CommonNPC, a ChangeNPCSettings or a \
             ChangeDialog does"
        ))
    })?;
    let text = |t: &str| Some(Value::String(t.to_owned()));
    let mut set: Vec<(u16, Option<Value>)> = vec![(attr, text(path))];
    let settings = class == super::CHANGE_NPC_SETTINGS;
    let messages = settings || class == super::CHANGE_DIALOG;
    // (results 1 to 3, started, finished, the character)
    let (results, started, finished, npc) = if settings {
        ([3, 4, 5], 6, 7, 2)
    } else {
        ([4, 5, 6], 7, 8, 1)
    };
    if messages {
        if let Some(m) = &start.message {
            set.push((0, text(m)));
        }
        if start.results.len() > results.len() {
            return Err(bad("a conversation has three results"));
        }
        for (attr, m) in results.into_iter().zip(&start.results) {
            if !m.is_empty() {
                set.push((attr, text(m)));
            }
        }
        for (attr, m) in [(started, &start.started), (finished, &start.finished)] {
            if let Some(m) = m {
                set.push((attr, text(m)));
            }
        }
        if let Some(guid) = &start.npc {
            set.push((npc, Some(Value::Guid(guid.trim().parse()?))));
        }
        if settings {
            // What the objects of the game that give a dialogue have. 26 is
            // what the player does with him: 2 is "Talk"; the owner of a
            // shop is there to be extorted without it.
            for (attr, value) in [(26, 2), (28, 3)] {
                if g.attr(&g.objects[object], class, attr).is_none() {
                    set.push((attr, Some(Value::Int(value))));
                }
            }
        }
    } else if !start.results.is_empty() || start.started.is_some() || start.finished.is_some() {
        return Err(bad(
            "a CommonNPC has no messages for the results of a conversation: use a \
             ChangeNPCSettings",
        ));
    }
    let slot = slot_of(&g, object, packet)?;
    for (attr, value) in set {
        g.set_attr(object, slot, attr, value)?;
    }
    set_group(game, ws, group, &g, label)?;
    Ok(())
}

fn slot_of(g: &SimGroup, object: usize, packet: u32) -> Result<usize> {
    g.objects[object]
        .packets
        .iter()
        .position(|&p| g.packets[p].class.0 == packet)
        .ok_or_else(|| {
            bad(format!(
                "object {object} has no packet that names a dialogue"
            ))
        })
}
