//! Missions, characters, cars and conversations.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::car::{self, CarSpec};
use doctor_toolkit::dialogue::create::{self, Script, Start, Who};
use doctor_toolkit::dialogue::edit::{self, TreeEdit, VoiceKeys};
use doctor_toolkit::dialogue::{self, Catalog, DialogueRef, read, run, variables};
use doctor_toolkit::game::GameAssets;
use doctor_toolkit::mission::{self, MissionSpec, check::Severity};
use doctor_toolkit::npc::{self, CharacterSpec};
use doctor_toolkit::workspace::ResourceKey;
use doctor_toolkit::{Error, Result};
use pyo3::prelude::*;
use serde_json::{Map, Value, json};

use super::{Changes, Ctx, bad};
use crate::params::{structure, structure_or_default};
use crate::util::to_python;
use crate::workspace::Workspace;

fn json_of<T: serde::Serialize>(value: &T) -> Result<Value> {
    serde_json::to_value(value).map_err(|e| Error::InvalidArgument(e.to_string()))
}

fn dialogue_of(catalog: &Catalog, name: &str) -> Result<DialogueRef> {
    catalog
        .find(name.trim())
        .cloned()
        .ok_or_else(|| bad(format!("no dialogue `{name}`: `dialogues` lists them")))
}

/// `<stream>#<index>` of a SimGroup named by its key, as the operations of
/// the core take it; other texts (`<stream>`, `<stream>#<index>`) as they are.
fn group_place(ctx: &Ctx, ws: &Changes, text: &str) -> Result<String> {
    if text.parse::<ResourceKey>().is_err() {
        return Ok(text.to_owned());
    }
    let at = ctx.group(ws, text)?.file.ok_or_else(|| {
        bad(format!(
            "{text} is a SimGroup added to a stream of the game: apply the workspace first"
        ))
    })?;
    let stream = ctx.game.streams()[at.stream].stream_name();
    Ok(format!("{stream}#{}", at.resource))
}

/// The conversations as the workspace has them.
fn catalog(ctx: &Ctx, ws: &Changes) -> Result<Arc<Catalog>> {
    let base = ctx.dialogues()?;
    if base.is_current(&ctx.game, Some(ws)) {
        return Ok(base);
    }
    base.updated(&ctx.game, Some(ws)).map(Arc::new)
}

#[pymethods]
impl Workspace {
    /// Makes a mission from its description, a dict `MissionSpec`
    /// (`mission_example` gives one): the logic, the texts, the entry in the
    /// journal. A description the check finds errors in is refused unless
    /// `force`; with `dry_run` nothing is made. One undoable operation.
    /// Returns a dict `made` (or `would_make`) and `findings` (dicts
    /// `severity`, `text`, …).
    #[pyo3(signature = (mission, *, dry_run = false, force = false))]
    fn create_mission<'py>(
        &mut self,
        py: Python<'py>,
        mission: &Bound<'_, PyAny>,
        dry_run: bool,
        force: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let spec: MissionSpec = structure(mission, "mission")?;
        let check = |ctx: &Ctx, ws: &Changes| {
            mission::check::check_spec(&ctx.game, &ctx.index, Some(ws), &spec)
        };
        let made = if dry_run {
            self.view(py, |ctx, ws| {
                let plan = json_of(&mission::plan(&spec)?)?;
                Ok(json!({ "would_make": plan, "findings": check(ctx, ws)? }))
            })?
        } else {
            self.run(py, &format!("New mission {}", spec.id), |ctx, ws| {
                let findings = check(ctx, ws)?;
                let errors: Vec<&str> = findings
                    .iter()
                    .filter(|f| f.severity == Severity::Error)
                    .map(|f| f.text.as_str())
                    .collect();
                if !errors.is_empty() && !force {
                    return Err(bad(format!(
                        "the mission was not made: {}. Correct the description or pass \
                         `force=True`",
                        errors.join("; ")
                    )));
                }
                let made = mission::create(&ctx.game, &ctx.index, ws, &spec, &ctx.taken())?;
                Ok(json!({ "made": json_of(&made)?, "findings": findings }))
            })?
        };
        to_python(py, &made)
    }

    /// The missions made from a description that the game and the workspace
    /// have: dicts `id` and where they are.
    #[getter]
    fn missions<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        let found = self.view(py, |ctx, ws| {
            let found = mission::missions(&ctx.game, &ctx.index, Some(ws))?;
            Ok(found.into_iter().map(|m| m.id).collect::<Vec<_>>())
        })?;
        to_python(py, &found)
    }

    /// Checks a mission made from a description and plays its logic without
    /// the game: a dict with the findings and `playable`.
    fn check_mission<'py>(&self, py: Python<'py>, id: &str) -> PyResult<Bound<'py, PyAny>> {
        let report = self.view(py, |ctx, ws| {
            let report = mission::check(&ctx.game, &ctx.index, Some(ws), id)?;
            let mut row = json_of(&report)?;
            row["playable"] = report.ok().into();
            Ok(row)
        })?;
        to_python(py, &report)
    }

    /// The characters a new one can be made after: dicts `designer_name`,
    /// `guid`, `kind` (`citizen`, `soldier`, `merchant`, …), `name` (on the
    /// screen, in `language`), `family`, `health`, `set`, `preset`, `item`.
    /// `filter` keeps those whose names contain the text.
    #[pyo3(signature = (filter = None, language = "en"))]
    fn characters<'py>(
        &self,
        py: Python<'py>,
        filter: Option<String>,
        language: &str,
    ) -> PyResult<Bound<'py, PyAny>> {
        let filter = filter.unwrap_or_default().to_lowercase();
        let has = |text: &str| text.to_lowercase().contains(&filter);
        let bases = self.view(py, |ctx, ws| {
            let mut bases = npc::bases(&ctx.game, &ctx.index, ws, language)?;
            bases.retain(|b| has(&b.designer_name) || b.name.as_deref().is_some_and(has));
            Ok(bases)
        })?;
        to_python(py, &bases)
    }

    /// What a character (designer name or GUID) wears: a dict `database`,
    /// `set`, `preset`, `item`, `items`, `slots` (by name: `wears` and the
    /// `variants` he can wear there).
    fn appearance<'py>(&self, py: Python<'py>, character: &str) -> PyResult<Bound<'py, PyAny>> {
        let look = self.view(py, |ctx, ws| {
            let a = npc::appearance_of(&ctx.game, &ctx.index, ws, character)?;
            let slots: Map<String, Value> = a
                .worn()
                .into_iter()
                .map(|(slot, worn)| {
                    let row = json!({ "wears": worn, "variants": a.variants(slot) });
                    (a.db.slots[slot].clone(), row)
                })
                .collect();
            Ok(json!({
                "database": a.db.name,
                "set": a.db.sets[a.set].name,
                "preset": a.preset.map(|p| &a.db.presets[p].name),
                "item": a.item,
                "items": a.items(),
                "slots": slots,
            }))
        })?;
        to_python(py, &look)
    }

    /// Makes a character from its description, a dict `CharacterSpec`: his
    /// template, name, clothes, abilities and the place he stands at. One
    /// undoable operation; returns a dict of what was made.
    fn create_character<'py>(
        &mut self,
        py: Python<'py>,
        character: &Bound<'_, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let spec: CharacterSpec = structure(character, "character")?;
        let made = self.run(py, &format!("New character {}", spec.id), |ctx, ws| {
            npc::create(&ctx.game, &ctx.index, ws, &spec, &ctx.taken())
        })?;
        to_python(py, &made)
    }

    /// Checks a character (designer name or GUID): his template, name,
    /// clothes, and his place in the SimGroups the workspace changes and in
    /// `streams`. A dict.
    #[pyo3(signature = (character, streams = Vec::new()))]
    fn check_character<'py>(
        &self,
        py: Python<'py>,
        character: &str,
        streams: Vec<String>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let checked = self.view(py, |ctx, ws| {
            npc::check(&ctx.game, &ctx.index, ws, character, &streams)
        })?;
        to_python(py, &checked)
    }

    /// The cars a new one can be made after: dicts `name`, `guid`, `stream`,
    /// `parts`, … With `traffic` (a level, `gf2/cuba`) the lists of cars its
    /// districts use instead.
    #[pyo3(signature = (traffic = None))]
    fn cars<'py>(&self, py: Python<'py>, traffic: Option<String>) -> PyResult<Bound<'py, PyAny>> {
        let rows = self.view(py, |ctx, ws| match &traffic {
            None => json_of(&car::bases(&ctx.game, ws)?),
            Some(level) => {
                let mut lists = car::traffic_lists(&ctx.game, ws, std::slice::from_ref(level))?;
                lists.retain(|l| !l.districts.is_empty());
                json_of(&lists)
            }
        })?;
        to_python(py, &rows)
    }

    /// Makes a car from the model file `path` (an object for each part) and
    /// its description, a dict `CarSpec`: its stream, template, skeleton,
    /// collision, places in traffic and in the world. One undoable operation
    /// unless `dry_run`; returns a dict of what was made.
    #[pyo3(signature = (path, car, *, dry_run = false))]
    fn create_car<'py>(
        &mut self,
        py: Python<'py>,
        path: PathBuf,
        car: &Bound<'_, PyAny>,
        dry_run: bool,
    ) -> PyResult<Bound<'py, PyAny>> {
        let spec: CarSpec = structure(car, "car")?;
        let made = if dry_run {
            self.view(py, |ctx, ws| {
                let scene = doctor_toolkit::scene::read_file(&path)?;
                let mut assets = GameAssets::new(ctx.game.clone(), &ctx.index);
                car::plan(&ctx.game, &ctx.index, ws, &mut assets, &scene, &spec).map(|p| p.report)
            })?
        } else {
            self.run(py, &format!("New car {}", spec.id), |ctx, ws| {
                let scene = doctor_toolkit::scene::read_file(&path)?;
                let mut assets = GameAssets::new(ctx.game.clone(), &ctx.index);
                let taken = ctx.taken();
                car::create::create(
                    &ctx.game,
                    &ctx.index,
                    ws,
                    &mut assets,
                    &scene,
                    &spec,
                    &taken,
                )
            })?
        };
        to_python(py, &made)
    }

    /// Checks a car (name or GUID of its template): its stream, bones, the
    /// places of the wheels, size, collision, references. A dict.
    fn check_car<'py>(&self, py: Python<'py>, car: &str) -> PyResult<Bound<'py, PyAny>> {
        let checked = self.view(py, |ctx, ws| car::check(&ctx.game, ws, car))?;
        to_python(py, &checked)
    }

    /// The names of the conversations, those of the workspace included.
    #[getter]
    fn dialogues(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        self.view(py, |ctx, ws| {
            let catalog = catalog(ctx, ws)?;
            Ok(catalog.dialogues.iter().map(|d| d.name.clone()).collect())
        })
    }

    /// A conversation (its stream or the last part of the name): a dict
    /// `dialogue`, `started_by`, `conversation` (text in `language`),
    /// `nodes` (in reading order), `tree` (the data), `issues`, `variables`.
    #[pyo3(signature = (dialogue, language = "en"))]
    fn read_dialogue<'py>(
        &self,
        py: Python<'py>,
        dialogue: &str,
        language: &str,
    ) -> PyResult<Bound<'py, PyAny>> {
        let out = self.view(py, |ctx, ws| {
            let (game, catalog) = (&ctx.game, catalog(ctx, ws)?);
            let d = dialogue_of(&catalog, dialogue)?;
            let tree = dialogue::load(game, Some(ws), &d)?;
            let languages = dialogue::language_strings(game, Some(ws), &catalog.languages);
            let texts = read::Texts {
                catalog: &catalog,
                game,
                ws: Some(ws),
                strings: languages
                    .iter()
                    .find(|(c, _)| c.eq_ignore_ascii_case(language))
                    .map(|(_, t)| t),
                language,
            };
            let started_by: Vec<Value> = catalog
                .usages_of(&d)
                .iter()
                .map(|u| {
                    json!({
                        "object": format!(
                            "{}#{}:{}",
                            game.streams()[u.stream].stream_name(),
                            u.resource,
                            u.index
                        ),
                        "name": u.object,
                        "class": u.class,
                        "attribute": u.attribute,
                    })
                })
                .collect();
            let parts = read::read(&texts, &d, &tree);
            let usages = catalog.usages_of(&d);
            Ok(json!({
                "dialogue": d.name,
                "started_by": started_by,
                "conversation": read::text(&parts),
                "nodes": parts,
                "tree": tree,
                "issues": catalog.check(&d, &tree, &languages),
                "voices": {
                    "player": catalog.speaking(game, usages, 1),
                    "npc": catalog.speaking(game, usages, 2),
                },
                "unrecorded": catalog.unrecorded(usages, &tree),
                "variables": variables::used(&tree),
            }))
        })?;
        to_python(py, &out)
    }

    /// Plays a conversation without the game by its tree alone: `answers` in
    /// order, each `left`, `right`, `bottom`, `top` or `timeout`; `variables`
    /// their values at the start by number (`{"0x0E": 1}`). A dict `steps`,
    /// `state`, `can_answer`, `variables`.
    #[pyo3(signature = (dialogue, answers = Vec::new(), variables = BTreeMap::new()))]
    fn play_dialogue<'py>(
        &self,
        py: Python<'py>,
        dialogue: &str,
        answers: Vec<String>,
        variables: BTreeMap<String, u32>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let played = self.view(py, |ctx, ws| {
            let d = dialogue_of(&*catalog(ctx, ws)?, dialogue)?;
            let tree = dialogue::load(&ctx.game, Some(ws), &d)?;
            run::play(&tree, &answers, &variables)
        })?;
        to_python(py, &played)
    }

    /// Makes a conversation from a dict `DialogueScript`: the tree, the
    /// texts, the stream, who starts it. One undoable operation; returns a
    /// dict of what was made.
    fn create_dialogue<'py>(
        &mut self,
        py: Python<'py>,
        script: &Bound<'_, PyAny>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let mut script: Script = structure(script, "script")?;
        let made = self.run(py, &format!("New dialogue {}", script.name), |ctx, ws| {
            if let Some(start) = &mut script.start {
                start.group = group_place(ctx, ws, &start.group)?;
            }
            let catalog = catalog(ctx, ws)?;
            create::create(&ctx.game, &ctx.index, ws, &catalog, &script, &ctx.taken())
        })?;
        to_python(py, &made)
    }

    /// Changes the tree of a conversation: `changes` is a list of dicts
    /// `DialogueEdit`, made in order as one undoable operation; the numbers
    /// of nodes are those before the changes. `voices` gives the chatter sets
    /// (a key or a list of keys) that get new words of `player` and `npc`,
    /// else the voices of all who start it. Returns a dict of what was
    /// recorded.
    #[pyo3(signature = (dialogue, changes, voices = None))]
    fn edit_dialogue<'py>(
        &mut self,
        py: Python<'py>,
        dialogue: &str,
        changes: &Bound<'_, PyAny>,
        voices: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Bound<'py, PyAny>> {
        let changes: Vec<TreeEdit> = structure(changes, "changes")?;
        let voices: BTreeMap<Who, VoiceKeys> = structure_or_default(voices, "voices")?;
        let done = self.run(py, "Edit a dialogue", |ctx, ws| {
            let voices = edit::voices_of(&voices)?;
            let catalog = catalog(ctx, ws)?;
            let d = dialogue_of(&catalog, dialogue)?;
            edit::apply(&ctx.game, ws, &catalog, &d, &changes, &voices)
        })?;
        to_python(py, &done)
    }

    /// Gives a conversation to a character or an object: `start` is a dict
    /// `DialogueStart` (its `group` may be a key). One undoable operation; returns the object that
    /// starts it (`<SimGroup>:<number>`).
    #[pyo3(signature = (dialogue, start = None))]
    fn start_dialogue(
        &mut self,
        py: Python<'_>,
        dialogue: &str,
        start: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<String> {
        let mut start: Start = structure_or_default(start, "start")?;
        self.run(py, "Start a dialogue", |ctx, ws| {
            start.group = group_place(ctx, ws, &start.group)?;
            let d = dialogue_of(&*catalog(ctx, ws)?, dialogue)?;
            let ((group, object), _) = create::attach(
                &ctx.game,
                &ctx.index,
                ws,
                &create::path_of(&d.name),
                &start,
                &ctx.taken(),
            )?;
            Ok(format!("{group}:{object}"))
        })
    }
}

/// An example of the description `Workspace.create_mission` takes: a dict
/// `MissionSpec`; `full` shows every kind of stage.
#[pyfunction]
#[pyo3(signature = (full = false))]
fn mission_example(py: Python<'_>, full: bool) -> PyResult<Bound<'_, PyAny>> {
    to_python(py, &MissionSpec::example(full))
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(mission_example, m)?)?;
    Ok(())
}
