//! Conversations: reading and playing one without the game, making one,
//! changing its tree, giving it to a character. The operations are those of
//! `doctor_toolkit::dialogue`, the same the editor and the command line use.

use std::collections::BTreeMap;

use schemars::JsonSchema;
use serde::Deserialize;
use serde_json::json;

use doctor_toolkit::dialogue::create::{self, Script, Start};
use doctor_toolkit::dialogue::edit::{self, TreeEdit, VoiceKeys};
use doctor_toolkit::dialogue::{self, Catalog, DialogueRef, read, run, variables};
use doctor_toolkit::game::GameInstance;
use doctor_toolkit::workspace::Workspace;

use super::Output;
use super::edit::finish;
use crate::state::{ToolError, ToolResult, Toolkit};

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DialogueReadParams {
    /// The dialogue: its stream (`gf2/globalfolder/dlg/0823c6d1`) or the last
    /// part of it.
    pub dialogue: String,
    /// Language of the texts (default `en`).
    #[serde(default)]
    pub language: Option<String>,
    /// Play it: the answers in order, each `left`, `right`, `bottom`, `top`
    /// or `timeout`. The run stops at the first choice without an answer.
    #[serde(default)]
    pub answers: Option<Vec<String>>,
    /// Values of variables the run starts with, by number (`"0x0E": 1`).
    #[serde(default)]
    pub variables: BTreeMap<String, u32>,
    /// Also give the tree as data, the form `import_file` reads.
    #[serde(default)]
    pub tree: Option<bool>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DialogueNewParams {
    /// The conversation: its steps in order, who starts it.
    pub script: Script,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DialogueEditParams {
    /// The dialogue: its stream or the last part of it.
    pub dialogue: String,
    /// The changes, made in order as one operation. Node numbers are those
    /// `dialogue_read` shows, for the whole list; new nodes are called by
    /// the name given with `as`.
    pub changes: Vec<TreeEdit>,
    /// The chatter sets that get new words of `player` and `npc`, as resource
    /// keys, one or several of them; when not given the voices of all who
    /// start the dialogue (`voices` of `dialogue_read`).
    #[serde(default)]
    pub voices: BTreeMap<create::Who, VoiceKeys>,
}

#[derive(Debug, Default, Deserialize, JsonSchema)]
pub struct DialogueStartParams {
    /// The dialogue: its stream or the last part of it.
    pub dialogue: String,
    pub start: Start,
}

/// The catalog with the workspace as it is, and the game it is of.
fn view<T>(
    kit: &Toolkit,
    ws: Option<&Workspace>,
    f: impl FnOnce(&GameInstance, &Catalog) -> ToolResult<T>,
) -> ToolResult<T> {
    let staged = kit.with_new_streams(ws)?;
    let game = staged.as_deref().map_or(&kit.game, |k| &k.game);
    let base = kit.dialogues()?;
    if base.is_current(game, ws) {
        return f(game, base);
    }
    let catalog = base
        .updated(game, ws)
        .map_err(|e| ToolError(format!("cannot read the dialogues: {e}")))?;
    f(game, &catalog)
}

fn find(catalog: &Catalog, name: &str) -> ToolResult<DialogueRef> {
    catalog.find(name.trim()).cloned().ok_or_else(|| {
        ToolError(format!(
            "no dialogue `{name}`: `search` with `type:dlg` lists them"
        ))
    })
}

pub fn dialogue_read(kit: &Toolkit, p: DialogueReadParams) -> ToolResult<Output> {
    let ws = kit.workspace()?;
    let ws = ws.as_ref();
    view(kit, ws, |game, catalog| {
        let d = find(catalog, &p.dialogue)?;
        let tree = dialogue::load(game, ws, &d)?;
        let languages = dialogue::language_strings(game, ws, &catalog.languages);
        let language = p.language.as_deref().unwrap_or("en");
        let texts = read::Texts {
            catalog,
            game,
            ws,
            strings: languages
                .iter()
                .find(|(c, _)| c.eq_ignore_ascii_case(language))
                .map(|(_, t)| t),
            language,
        };
        let usages = catalog.usages_of(&d);
        let mut out = json!({
            "dialogue": d.name,
            "voices": {
                "player": catalog.speaking(game, usages, 1),
                "npc": catalog.speaking(game, usages, 2),
            },
            "unrecorded": catalog.unrecorded(usages, &tree),
            "started_by": usages.iter().take(20).map(|u| json!({
                "object": u.object,
                "class": u.class,
                "attribute": u.attribute,
                "at": format!("{}#{} object {}", game.streams()[u.stream].stream_name(), u.resource, u.index),
            })).collect::<Vec<_>>(),
            "conversation": read::text(&read::read(&texts, &d, &tree)),
            "issues": catalog.check(&d, &tree, &languages),
            "variables": variables::used(&tree),
        });
        if p.tree == Some(true) {
            out["data"] = serde_json::to_value(&tree)?;
        }
        if let Some(answers) = &p.answers {
            out["run"] = serde_json::to_value(run::play(&tree, answers, &p.variables)?)?;
            out["run"]["note"] =
                "played by the tree alone: what the game does with a variable is not done".into();
        }
        Ok(Output::Json(out))
    })
}

pub fn dialogue_new(kit: &Toolkit, p: DialogueNewParams) -> ToolResult<Output> {
    let taken = kit.object_guids();
    let mut access = kit.write_workspace(&format!("dialogue_new: {}", p.script.name))?;
    let ws = &mut access.ws;
    let since = ws.head();
    let made = view(kit, Some(ws), |game, catalog| {
        Ok((game.clone(), catalog.updated(game, Some(ws))?))
    })?;
    let (game, catalog) = made;
    let index = game.staged_index(kit.resources());
    let made = create::create(&game, &index, ws, &catalog, &p.script, &|g| {
        taken.contains(g)
    })?;
    let label = format!("New dialogue {}", p.script.name);
    finish(ws, since, &label, serde_json::to_value(&made)?)
}

pub fn dialogue_edit(kit: &Toolkit, p: DialogueEditParams) -> ToolResult<Output> {
    let voices = edit::voices_of(&p.voices).map_err(|e| ToolError(format!("`voices`: {e}")))?;
    let mut access = kit.write_workspace(&format!("dialogue_edit: {}", p.dialogue))?;
    let ws = &mut access.ws;
    let since = ws.head();
    let (game, catalog) = view(kit, Some(ws), |game, catalog| {
        Ok((game.clone(), catalog.updated(game, Some(ws))?))
    })?;
    let d = find(&catalog, &p.dialogue)?;
    let done = edit::apply(&game, ws, &catalog, &d, &p.changes, &voices)?;
    let label = format!("Edit the dialogue {}", d.name);
    finish(ws, since, &label, serde_json::to_value(&done)?)
}

pub fn dialogue_start(kit: &Toolkit, p: DialogueStartParams) -> ToolResult<Output> {
    let taken = kit.object_guids();
    let mut access = kit.write_workspace(&format!("dialogue_start: {}", p.dialogue))?;
    let ws = &mut access.ws;
    let since = ws.head();
    let (game, d) = view(kit, Some(ws), |game, catalog| {
        Ok((game.clone(), find(catalog, &p.dialogue)?))
    })?;
    let index = game.staged_index(kit.resources());
    let ((group, object), users) = create::attach(
        &game,
        &index,
        ws,
        &create::path_of(&d.name),
        &p.start,
        &|g| taken.contains(g),
    )?;
    let label = format!("Start the dialogue {}", d.name);
    finish(
        ws,
        since,
        &label,
        json!({ "group": group, "object": object, "starts": users }),
    )
}
