//! The check of the workspace's edits before they are written into the
//! game (stage 103): every changed resource is read by its parser, objects
//! can show their models, references an edit adds resolve (by the rule of
//! `navigation::placement`, with the streams a copy is needed in when not),
//! materials come before the meshes of their stream, copies of a changed
//! resource left with other data (`docs/analysis/resource-placement.md`
//! §6.1), conflicts with the game files, messages of the changed
//! SimGroups, the project.
//!
//! One function for every surface: the MCP tool `validate`, the command
//! `doctor-toolkit check-edits` and the editor's "Check edits".

pub mod variables;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::path::PathBuf;

use serde::{Deserialize, Serialize};

use crate::create::{
    self, OrderItem, Provided, ReferenceChecker, TYPE_MATERIAL, TYPE_MESH,
    TYPE_MESHVOLATILE as TYPE_MESH_VOLATILE, TYPE_METAMODEL, TYPE_SIMGROUP, Target,
};
use crate::cutscene::edit::last_key_past_end;
use crate::dialogue::check;
use crate::error::Result;
use crate::game::{GameInstance, ResourceIndex, StreamFile};
use crate::level::refs;
use crate::logic_graph::check::{ProblemKind, Severity};
use crate::project::{EntryState, Project};
use crate::resource::chv::{ChatterSet, TYPE_CHV};
use crate::resource::dlg::{Dialogue, TYPE_DLG};
use crate::resource::doc;
use crate::resource::graph::{Graph, TYPE_GRAPH};
use crate::resource::lh2::StringTable;
use crate::resource::lua::{Chunk, TYPE_LUA};
use crate::resource::metamodel::MetaModel;
use crate::resource::simgroup::SimGroup;
use crate::resource::texture::TYPE_TG4H;
use crate::resource::trinity::{SeqMaster, TYPE_TRINITY_SEQ_MASTER};
use crate::screens::check::Problem;
use crate::screens::render::Library;
use crate::script::check::{self as script_check, Globals};
use crate::text::{FontCoverage, TYPE_LH2};
use crate::work;
use crate::workspace::store::Blob;
use crate::workspace::{ChangeState, ResourceKey, StreamState, Workspace};

/// What the check does, in words (part of the report).
pub const CHECKS: [&str; 17] = [
    "every changed resource is read by its parser (SimGroup, string table, navigation graph, metamodel, Lua, dialogue, cut-scene shot, material, collision, effect, cover points)",
    "SimGroup objects can show their models (the game crashes otherwise)",
    "navigation graphs: what the file cannot hold or the game cannot use",
    "dialogues: animation groups that are not there, conversations without a way out, choices without options (errors); nodes never reached, speech events of no chatter set, labels of no string table, variables the game does not know (warnings)",
    "cut-scenes made or changed: actors without a model or a clip, shots without a camera, subtitles missing in a language (errors); clips and sounds that do not fit the shots, a skip that tells nobody (warnings)",
    "characters of new texts no font of the game draws, music an edited script names that is no streamed sound, textures and effects an edited effect names that are not there, sounds of a bank the game would cut short, keys past the end of a cut-scene shot, functions scripts call that the game does not have, attributes that name a removed object, in every stream (warnings)",
    "interface files: movies, pictures, clips and characters that are not there, variables of the game no screen has (errors); frames that are not there, letters the font does not draw, texts longer than their fields, strings no table has (warnings)",
    "references an edit adds resolve in the stream or the streams loaded with it (its prerequisites and the streams their SimGroup data loads); for one that does not, where the game has it and the streams a copy is needed in",
    "the materials of a mesh in a stream the workspace changes come before the mesh when only that stream holds them (the game binds materials when the mesh loads)",
    "copies of a changed resource (a material: the same name hash; else the same type and ids) left with other data in other streams (warnings: the game takes the copy it loads first)",
    "conflicts with the game files, streams changed outside the workspace",
    "messages of changed SimGroups: a new name with the hash of a game message (error), heard but never sent and sent but never heard (warnings)",
    "variables of the story the logic names: one no variable dictionary has, where the game switches the object off (error); one of a dictionary that is not loaded with the stream, one only a script makes (warnings)",
    "new venues: a number two cities share (error), the building, the settings, the host to intimidate, the name in every language, the marker of Don's View, the interior (warnings)",
    "characters: those sent to a post or a scene point have a way there by the navigation graphs, nobody new is put into a wall, under the ground or into the air (warnings)",
    "voice lines and sounds of cut-scenes that were changed: texts too fast to be read, texts past the end of the sound, recordings longer than those of the game (warnings)",
    "the project: entries to build, missing files",
];

/// What to check.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Params {
    /// Only changes whose key contains this text (case does not matter).
    #[serde(default)]
    pub filter: Option<String>,
    /// The mod project whose state is checked too.
    #[serde(default)]
    pub project: Option<PathBuf>,
}

/// The project a finding is about: its folder, or just "the project".
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(untagged)]
pub enum ProjectRef {
    Dir(PathBuf),
    Any(bool),
}

/// Which check made a [`Finding`]; not part of the reports in JSON, where
/// `what` says it ([`crate::release`] sorts by it).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub enum Check {
    /// The state of the workspace or the project.
    #[default]
    State,
    /// What the data of a resource says about itself.
    Data,
    /// What an edit of a text, a dialogue or a shot names that is not there.
    Names,
    /// A reference no stream loaded with the resource satisfies.
    Reference(Target),
    /// A material after its mesh.
    Order,
    /// Copies left with other data.
    Copies,
    /// Attributes that name a removed object.
    Removed,
    /// Messages of the logic.
    Messages,
    /// Variables the logic names that no dictionary has.
    Variables,
    /// A new venue that is not complete.
    Venues,
    /// Characters who do not get to their places.
    People,
    /// Texts and sounds that do not fit each other.
    Times,
}

/// The executable of the game is not the one the workspace was made with.
pub const OTHER_BUILD: &str = "the workspace was made for another build of the game";

/// One finding: what is wrong (`what`) and where.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize)]
pub struct Finding {
    /// The changed resource (`stream:type:ids`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub key: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project: Option<ProjectRef>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub project_entry: Option<String>,
    /// The message of a logic problem, its kind and the SimGroups using it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub kind: Option<ProblemKind>,
    pub what: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub groups: Option<Vec<String>>,
    #[serde(skip)]
    pub check: Check,
    /// [`Check::Reference`]: the streams that have the target, and those a
    /// copy is needed in ([`crate::missing::bring`]).
    #[serde(skip)]
    pub holders: Vec<String>,
    #[serde(skip)]
    pub copies: Vec<String>,
}

impl Finding {
    fn from(mut self, check: Check) -> Self {
        self.check = check;
        self
    }

    fn key(key: &ResourceKey, what: impl Into<String>) -> Self {
        Self {
            key: Some(key.to_string()),
            what: what.into(),
            ..Self::default()
        }
    }

    fn stream(stream: &str, what: impl Into<String>) -> Self {
        Self {
            stream: Some(stream.to_owned()),
            what: what.into(),
            ..Self::default()
        }
    }

    /// Where the finding is, in a few words (for lists).
    pub fn place(&self) -> String {
        if let Some(key) = &self.key {
            key.clone()
        } else if let Some(stream) = &self.stream {
            stream.clone()
        } else if let Some(entry) = &self.project_entry {
            entry.clone()
        } else if let Some(message) = &self.message {
            message.clone()
        } else if let Some(ProjectRef::Dir(dir)) = &self.project {
            dir.display().to_string()
        } else {
            String::new()
        }
    }
}

/// Result of [`validate`].
#[derive(Debug, Clone, Default, Serialize)]
pub struct Report {
    /// No errors (warnings do not count).
    pub ok: bool,
    /// Message names the edits introduce.
    pub new_messages: Vec<String>,
    pub checked_changes: usize,
    pub errors: Vec<Finding>,
    pub warnings: Vec<Finding>,
    pub pending: usize,
    pub applied: usize,
    pub game_running: bool,
    pub checks: Vec<&'static str>,
}

fn hex(v: u32) -> String {
    format!("{v:08x}")
}

/// A reference target in words: `material 0000abcd`.
pub fn target_text(t: &Target) -> String {
    t.text()
}

/// What the data of a changed resource says about itself: it is read by
/// its parser, and the parsers that know problems tell them.
fn check_data(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    key: &ResourceKey,
    data: &[u8],
    original: Option<&[u8]>,
) -> Vec<String> {
    let tag = crate::resource::names::type_tags().display(key.type_id);
    let mut problems = Vec::new();
    let unreadable = |e: &dyn std::fmt::Display| format!("{tag} cannot be read: {e}");
    match key.type_id {
        TYPE_SIMGROUP => match SimGroup::parse(data) {
            Ok(after) => {
                let before = original.and_then(|o| SimGroup::parse(o).ok());
                match crate::level::compat::check_edit(
                    game,
                    index,
                    Some(ws),
                    before.as_ref(),
                    &after,
                ) {
                    Ok(list) => problems.extend(list),
                    Err(e) => problems.push(format!("models cannot be checked: {e}")),
                }
            }
            Err(e) => problems.push(unreadable(&e)),
        },
        TYPE_LH2 => match StringTable::parse(data) {
            Ok(t) => {
                if let Some(o) = original.and_then(|o| StringTable::parse(o).ok())
                    && o.strings.len() != t.strings.len()
                {
                    problems.push(format!(
                        "{} language column(s) instead of {}",
                        t.strings.len(),
                        o.strings.len()
                    ));
                }
            }
            Err(e) => problems.push(unreadable(&e)),
        },
        TYPE_GRAPH => match Graph::parse(data) {
            Ok(g) => problems.extend(g.problems()),
            Err(e) => problems.push(unreadable(&e)),
        },
        TYPE_METAMODEL => match MetaModel::parse(data) {
            Ok(m) => problems.extend(m.state_problems()),
            Err(e) => problems.push(unreadable(&e)),
        },
        TYPE_LUA => {
            if let Err(e) = Chunk::parse(data) {
                problems.push(unreadable(&e));
            }
        }
        TYPE_DLG => match Dialogue::parse(data) {
            Ok(d) => {
                let had = original
                    .and_then(|o| Dialogue::parse(o).ok())
                    .map(|o| check::check(&o, check::Facts::default()))
                    .unwrap_or_default();
                let found = check::check(&d, check::Facts::default());
                problems.extend(
                    check::new_issues(found, &had)
                        .into_iter()
                        .filter(|i| i.level == check::Level::Error)
                        .map(|i| i.text),
                );
            }
            Err(e) => problems.push(unreadable(&e)),
        },
        TYPE_TRINITY_SEQ_MASTER => {
            if let Err(e) = SeqMaster::parse(data) {
                problems.push(unreadable(&e));
            }
        }
        type_id => {
            if let Some(why) = doc::problem(type_id, data, original) {
                problems.push(unreadable(&why));
            }
        }
    }
    problems
}

/// Checks the edits of `ws` against `game` (see the module).
pub fn validate(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    params: &Params,
) -> Result<Report> {
    let status = ws.status(game)?;
    let mut errors: Vec<Finding> = Vec::new();
    let mut warnings: Vec<Finding> = Vec::new();
    if !status.fingerprint_matches {
        warnings.push(Finding {
            what: OTHER_BUILD.to_owned(),
            ..Finding::default()
        });
    }
    for (key, state) in &status.changes {
        if *state == ChangeState::Conflict {
            errors.push(Finding::key(
                key,
                "conflict: the game file changed since the workspace was applied",
            ));
        }
    }
    for s in &status.streams {
        if s.state == StreamState::ChangedExternally {
            warnings.push(Finding::stream(
                &s.stream,
                "changed outside the workspace: `apply` would need force and lose that change",
            ));
        }
        if s.state == StreamState::Missing {
            errors.push(Finding::stream(&s.stream, "missing from the game"));
        }
    }
    let filter = params.filter.as_deref().map(str::to_ascii_lowercase);
    // What the workspace adds to each stream also resolves references.
    let added = crate::missing::added_provided(ws);
    let mut checker = ReferenceChecker::new(game)?;
    let game_textures: HashSet<u32> = index
        .entries
        .iter()
        .filter(|e| e.header.type_id == crate::resource::texture::TYPE_TG4H)
        .map(|e| e.header.ids[3])
        .collect();
    let parents = game.stream_parents().unwrap_or_default();
    let mut unresolved: Vec<(ResourceKey, Target)> = Vec::new();
    let mut names = Names::new(game, index, ws);
    // What the scripts of the game and of the workspace set, read once.
    let mut script_globals: Option<Globals> = None;
    let mut checked = 0usize;
    work::stage(work::Stage::Checking, ws.changes().count());
    for change in ws.changes() {
        work::check()?;
        work::advance();
        let key = &change.key;
        if !passes(filter.as_deref(), key) {
            continue;
        }
        checked += 1;
        let data = match ws.data(key) {
            Ok(Some(d)) => d,
            Ok(None) => continue,
            Err(e) => {
                errors
                    .push(Finding::key(key, format!("payload unreadable: {e}")).from(Check::Data));
                continue;
            }
        };
        let original = ws.original_data(key).ok().flatten();
        for problem in check_data(game, index, ws, key, &data, original.as_deref()) {
            errors.push(Finding::key(key, problem).from(Check::Data));
        }
        for problem in names.screens(key, &data, original.as_deref()) {
            let (list, check) = match problem.error {
                true => (&mut errors, Check::Data),
                false => (&mut warnings, Check::Names),
            };
            list.push(Finding::key(key, problem.what).from(check));
        }
        for warning in names.warnings(key, &data, original.as_deref()) {
            warnings.push(Finding::key(key, warning).from(Check::Names));
        }
        if key.type_id == TYPE_LUA
            && let Ok(chunk) = Chunk::parse(&data)
        {
            let others = match &mut script_globals {
                Some(known) => known,
                None => script_globals.insert(Globals::of_game(game, Some(ws), None)?),
            };
            let had = original
                .as_deref()
                .and_then(|o| Chunk::parse(o).ok())
                .map(|o| script_check::unknown(&o, others))
                .unwrap_or_default();
            let found = script_check::new_ones(script_check::unknown(&chunk, others), &had);
            for unknown in found.iter().filter(|u| u.stops()) {
                let what = format!("{unknown}: a script that gets there stops");
                warnings.push(Finding::key(key, what).from(Check::Names));
            }
        }
        // References resolve in the stream or a stream loaded with it: its
        // prerequisites (a stream the workspace creates is loaded after its
        // parents) and the streams their data loads.
        let prerequisites = ws.load_scope(&parents, &key.stream);
        let game_streams: Vec<usize> = prerequisites
            .iter()
            .filter_map(|s| game.find_stream(s))
            .collect();
        if game_streams.is_empty() {
            continue;
        }
        let Ok(targets) = create::references(key.type_id, &data) else {
            continue;
        };
        let scope = load_scope(game, &mut checker, prerequisites, &game_streams);
        // Only what the edit adds: the game's own SimGroups name resources
        // of streams loaded apart from theirs, and that works in the game.
        let had: Vec<Target> = original
            .as_deref()
            .filter(|o| !o.is_empty())
            .and_then(|o| create::references(key.type_id, o).ok())
            .unwrap_or_default();
        let mut models: Option<Vec<(u32, String)>> = None;
        for t in targets.into_iter().filter(|t| !had.contains(t)) {
            let by_workspace = scope
                .iter()
                .any(|s| added.get(s).is_some_and(|p| p.provides(&t)));
            let by_game = game_streams
                .iter()
                .any(|&s| checker.provides(s, &t).unwrap_or(true));
            // Textures of no stream are the engine's own: the game has them.
            let by_engine = matches!(t, Target::Texture(h) if !game_textures.contains(&h));
            if by_workspace || by_game || by_engine {
                continue;
            }
            // A car names the stream with its model, and that is loaded with
            // the car.
            if key.type_id == TYPE_SIMGROUP
                && let Target::Guid(ids) = &t
            {
                let models = models.get_or_insert_with(|| {
                    crate::car::model_streams(game, ws, &data).unwrap_or_default()
                });
                let with_car = models.iter().any(|(id, stream)| {
                    *id == ids[3]
                        && (added.get(stream).is_some_and(|p| p.provides(&t))
                            || game
                                .find_stream(stream)
                                .is_some_and(|s| checker.provides(s, &t).unwrap_or(true)))
                });
                if with_car {
                    continue;
                }
            }
            unresolved.push((key.clone(), t));
        }
    }
    errors.extend(unresolved_findings(
        game,
        index,
        ws,
        &added,
        &parents,
        &unresolved,
    ));
    let from = |check| move |f: Finding| f.from(check);
    let order = order_findings(game, ws, &mut checker, &parents, &added, filter.as_deref())?;
    errors.extend(order.into_iter().map(from(Check::Order)));
    for (stream, what) in crate::car::check::problems(game, ws)? {
        if filter.as_deref().is_none_or(|f| stream.contains(f)) {
            errors.push(Finding::stream(&stream, what).from(Check::Data));
        }
    }
    let copies = copy_findings(game, index, ws, filter.as_deref())?;
    warnings.extend(copies.into_iter().map(from(Check::Copies)));
    let removed = removed_findings(game, ws, filter.as_deref())?;
    warnings.extend(removed.into_iter().map(from(Check::Removed)));
    let passing = |key: &ResourceKey| passes(filter.as_deref(), key);
    for (error, finding) in variables::findings(game, index, ws, passing)? {
        match error {
            true => errors.push(finding),
            false => warnings.push(finding),
        }
    }
    if filter.is_none() {
        for (stream, fatal, what) in crate::level::new_venue::findings(game, index, ws)? {
            let item = Finding::stream(&stream, what).from(Check::Venues);
            if fatal {
                errors.push(item);
            } else {
                warnings.push(item);
            }
        }
    }
    let people = crate::level::reach::check::findings(game, index, ws)?;
    warnings.extend(
        people
            .into_iter()
            .filter(|(s, _)| filter.as_deref().is_none_or(|f| s.contains(f)))
            .map(|(s, what)| Finding::stream(&s, what).from(Check::People)),
    );
    warnings.extend(
        crate::line_times::findings(game, ws)
            .into_iter()
            .filter(|(file, _)| {
                (filter.as_deref()).is_none_or(|f| file.to_ascii_lowercase().contains(f))
            })
            .map(|(_, what)| {
                Finding {
                    what,
                    ..Finding::default()
                }
                .from(Check::Times)
            }),
    );
    let scenes = cutscene_findings(game, index, ws, filter.as_deref())?;
    for (error, finding) in scenes {
        match error {
            true => errors.push(finding.from(Check::Data)),
            false => warnings.push(finding.from(Check::Names)),
        }
    }
    let mut project_notes = Vec::new();
    if let Some(dir) = &params.project
        && let Ok(project) = Project::open(dir)
    {
        let pstatus = project.status_read_only(ws)?;
        let to_build = pstatus.to_build();
        if to_build > 0 {
            warnings.push(Finding {
                project: Some(ProjectRef::Dir(dir.clone())),
                what: format!(
                    "{to_build} entr(y/ies) changed since the last build: project_build records them"
                ),
                ..Finding::default()
            });
        }
        for e in &pstatus.entries {
            if e.state == EntryState::Conflict {
                warnings.push(Finding {
                    project_entry: Some(e.id.clone()),
                    what: "changed both in the file and in the workspace: neither a build nor a \
                           pull takes it before one of them is chosen (take_files, \
                           take_workspace)"
                        .into(),
                    ..Finding::default()
                });
            }
            if let EntryState::Missing(file) = &e.state {
                errors.push(Finding {
                    project_entry: Some(e.id.clone()),
                    what: format!("missing file {file}"),
                    ..Finding::default()
                });
            }
        }
        project_notes.extend(pstatus.warnings.iter().cloned());
        project_notes.extend(project.game_warnings(game));
    }
    for w in project_notes {
        warnings.push(Finding {
            project: Some(ProjectRef::Any(true)),
            what: w,
            ..Finding::default()
        });
    }
    // Messages of the changed SimGroups: a new name with the hash of a game
    // message, messages left with one end.
    let messages = crate::logic_graph::check::check_workspace(ws);
    for p in &messages.problems {
        let item = Finding {
            message: Some(p.message.clone()),
            kind: Some(p.kind),
            what: p.what.clone(),
            groups: Some(p.groups.clone()),
            check: Check::Messages,
            ..Finding::default()
        };
        match p.severity {
            Severity::Error => errors.push(item),
            Severity::Warning => warnings.push(item),
        }
    }
    let running = crate::play::game_processes();
    Ok(Report {
        ok: errors.is_empty(),
        new_messages: messages.custom,
        checked_changes: checked,
        errors,
        warnings,
        pending: status.count(ChangeState::Pending),
        applied: status.count(ChangeState::Applied),
        game_running: !running.is_empty(),
        checks: CHECKS.to_vec(),
    })
}

/// What is wrong with the cut-scenes the workspace makes or changes and was
/// not wrong in the game: whether it is an error, and the finding.
fn cutscene_findings(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    filter: Option<&str>,
) -> Result<Vec<(bool, Finding)>> {
    use crate::cutscene::check::{self, Severity};
    use crate::cutscene::{Cutscene, Source};
    let languages = check::languages(game, index);
    // `game` may not have the streams the workspace makes.
    let missing = ws
        .new_streams()
        .any(|s| game.find_stream(&s.name).is_none());
    let staged = if missing { Some(ws.stage(game)?) } else { None };
    let game = staged.as_ref().unwrap_or(game);
    let streams = check::changed(game, ws)?;
    if streams.is_empty() {
        return Ok(Vec::new());
    }
    let mut out = Vec::new();
    for name in streams {
        if filter.is_some_and(|f| !name.to_ascii_lowercase().contains(f)) {
            continue;
        }
        let Some(stream) = game.find_stream(&name) else {
            continue;
        };
        let look = |ws: Option<&Workspace>| -> Result<Vec<check::Finding>> {
            let source = Source::new(game, ws);
            check::check(&source, &languages, &Cutscene::load(&source, stream, None)?)
        };
        let had = match ws.new_stream(&name) {
            Some(_) => Vec::new(),
            None => look(None).unwrap_or_default(),
        };
        match look(Some(ws)) {
            Ok(found) => {
                for f in found.into_iter().filter(|f| !had.contains(f)) {
                    let shot = f.shot.map(|s| format!("{s}: ")).unwrap_or_default();
                    let finding = Finding::stream(&name, format!("{shot}{}", f.text));
                    match f.severity {
                        Severity::Error => out.push((true, finding)),
                        Severity::Warning => out.push((false, finding)),
                        Severity::Note => {}
                    }
                }
            }
            Err(e) => {
                let what = format!("the cut-scene cannot be read: {e}");
                out.push((true, Finding::stream(&name, what)));
            }
        }
    }
    Ok(out)
}

/// What the checks of texts, dialogues and cut-scenes look names up in, read
/// from the game when the first of them needs it.
struct Names<'a> {
    game: &'a GameInstance,
    index: &'a ResourceIndex,
    ws: &'a Workspace,
    fonts: Option<FontCoverage>,
    /// Movies, fonts and strings the interface files are checked with.
    interface: Option<Library>,
    /// Speech events of the chatter sets and entries of the string tables,
    /// by hash.
    speech: Option<(HashSet<u32>, HashSet<u32>)>,
    /// Names of the textures and the effects, in lower case.
    pictures: Option<doc::effect::Uses>,
}

impl<'a> Names<'a> {
    fn new(game: &'a GameInstance, index: &'a ResourceIndex, ws: &'a Workspace) -> Self {
        Self {
            game,
            index,
            ws,
            fonts: None,
            interface: None,
            speech: None,
            pictures: None,
        }
    }

    /// What is wrong with a changed interface file.
    fn screens(&mut self, key: &ResourceKey, data: &[u8], original: Option<&[u8]>) -> Vec<Problem> {
        if key.type_id != crate::text::TYPE_APX {
            return Vec::new();
        }
        let (game, ws, index) = (self.game, self.ws, self.index);
        let lib = (self.interface).get_or_insert_with(|| Library::new(game, ws, index, None));
        crate::screens::check::of_data(lib, &key.stream, data, original)
    }

    /// Every resource of type `type_id` as the workspace has it.
    fn each(&self, type_id: u32, mut f: impl FnMut(&[u8])) {
        for e in &self.index.entries {
            if e.header.type_id == type_id
                && let Ok(data) =
                    self.ws
                        .current_data(self.game, e.stream as usize, e.resource as usize)
            {
                f(&data);
            }
        }
        for c in self.ws.changes() {
            if c.key.type_id == type_id
                && c.is_added()
                && let Ok(Some(data)) = self.ws.data(&c.key)
            {
                f(&data);
            }
        }
    }

    /// `(speech events, strings)` by hash.
    fn speech(&mut self) -> &(HashSet<u32>, HashSet<u32>) {
        if self.speech.is_none() {
            let (mut events, mut strings) = (HashSet::new(), HashSet::new());
            self.each(TYPE_CHV, |d| {
                if let Ok(set) = ChatterSet::parse(d) {
                    events.extend(set.events.iter().map(|e| e.hash));
                }
            });
            self.each(TYPE_LH2, |d| {
                if let Ok(table) = StringTable::parse(d) {
                    strings.extend(table.hashes);
                }
            });
            // What the game's own dialogues name that is nowhere (44 lines,
            // three option names of 1.0.789.0): a copy of such a dialogue
            // is no worse than the game's.
            for e in &self.index.entries {
                if e.header.type_id == TYPE_DLG
                    && let Ok(file) = self.game.open_stream(e.stream as usize)
                    && let Ok(data) = file.resource_data(e.resource as usize)
                    && let Ok(d) = Dialogue::parse(&data)
                {
                    events.extend(d.events().into_iter().map(|(_, event)| event));
                    strings.extend(d.labels.iter().map(|l| crate::hash::string_id(l)));
                }
            }
            self.speech = Some((events, strings));
        }
        self.speech.as_ref().expect("just read")
    }

    /// What an edit of a string table, a dialogue or a shot names that is
    /// not there; what the game's own data did already is left out.
    fn warnings(&mut self, key: &ResourceKey, data: &[u8], original: Option<&[u8]>) -> Vec<String> {
        match key.type_id {
            TYPE_LH2 => self.texts(data, original),
            TYPE_DLG => self.dialogue(data, original),
            TYPE_TRINITY_SEQ_MASTER => {
                let late = |d: &[u8]| SeqMaster::parse(d).ok().and_then(|s| last_key_past_end(&s));
                match late(data) {
                    Some(t) if original.and_then(late).is_none_or(|o| t > o) => vec![format!(
                        "a key at {t:.3} s is past the end of the shot: the game never reaches it"
                    )],
                    _ => Vec::new(),
                }
            }
            crate::resource::audio::TYPE_SBK => {
                let Ok(bank) = crate::resource::sbk::SoundBank::parse(data) else {
                    return Vec::new();
                };
                let split = |s: &&crate::resource::sbk::BankSample| {
                    crate::resource::audio_encode::joined_sample(&s.bytes).is_some()
                };
                match bank.samples.iter().filter(split).count() {
                    0 => Vec::new(),
                    n => vec![format!(
                        "{n} sound(s) of the bank were written by an older toolkit in several \
                         parts: the game plays only the first 0.1 s of each. Any edit of this bank \
                         puts them right"
                    )],
                }
            }
            doc::effect::TYPE_VFX => self.effect(data, original),
            crate::resource::lua::TYPE_LUA => {
                let mut new = crate::music::new_names(data, original);
                if new.is_empty() {
                    return Vec::new();
                }
                if let Ok(banks) = crate::stream_bank::StreamBanks::load(self.game, self.ws) {
                    new.retain(|n| banks.by_name(n).is_none());
                }
                new.iter()
                    .map(|n| {
                        format!(
                            "the script plays `{n}`, and no bank of streamed sounds has it: there \
                             will be silence"
                        )
                    })
                    .collect()
            }
            _ => Vec::new(),
        }
    }

    /// Textures and effects an edited effect names that nothing is called.
    fn effect(&mut self, data: &[u8], original: Option<&[u8]>) -> Vec<String> {
        let Ok(new) = doc::effect::uses(data) else {
            return Vec::new();
        };
        let had = original
            .and_then(|o| doc::effect::uses(o).ok())
            .unwrap_or_default();
        if new.textures.is_subset(&had.textures) && new.effects.is_subset(&had.effects) {
            return Vec::new();
        }
        if self.pictures.is_none() {
            let mut known = doc::effect::Uses::default();
            self.each(TYPE_TG4H, |data| {
                if let Ok(header) = crate::resource::tg4::Tg4Header::parse(data) {
                    known.textures.insert(header.name.to_ascii_lowercase());
                }
            });
            self.each(doc::effect::TYPE_VFX, |data| {
                known
                    .effects
                    .extend(doc::effect::name(data).map(|n| n.to_ascii_lowercase()));
            });
            self.pictures = Some(known);
        }
        let known = self.pictures.as_ref().expect("just read");
        let textures = (new.textures.difference(&had.textures))
            .filter(|n| !known.textures.contains(*n))
            .map(|n| format!("the effect uses the texture `{n}`, and nothing is called so"));
        let effects = (new.effects.difference(&had.effects))
            .filter(|n| !known.effects.contains(*n))
            .map(|n| format!("the effect starts the effect `{n}`, and there is none"));
        textures.chain(effects).collect()
    }

    fn texts(&mut self, data: &[u8], original: Option<&[u8]>) -> Vec<String> {
        let Ok(table) = StringTable::parse(data) else {
            return Vec::new();
        };
        let old = original.and_then(|o| StringTable::parse(o).ok());
        let had: HashSet<&str> = old
            .iter()
            .flat_map(|t| t.strings.iter().flatten().map(String::as_str))
            .collect();
        let new: Vec<&str> = table
            .strings
            .iter()
            .flatten()
            .map(String::as_str)
            .filter(|s| !s.is_ascii() && !had.contains(s))
            .collect();
        if new.is_empty() {
            return Vec::new();
        }
        let (game, ws, index) = (self.game, self.ws, self.index);
        self.fonts
            .get_or_insert_with(|| FontCoverage::read(game, ws, index))
            .warning(new.into_iter())
            .into_iter()
            .collect()
    }

    fn dialogue(&mut self, data: &[u8], original: Option<&[u8]>) -> Vec<String> {
        let Ok(d) = Dialogue::parse(data) else {
            return Vec::new();
        };
        let (events, strings) = self.speech();
        let sound = |_: u32, event: u32| {
            if events.contains(&event) {
                check::Sound::Heard
            } else {
                check::Sound::Silent(format!(
                    "no chatter set has the speech event {event:08x}: nothing is said"
                ))
            }
        };
        let text = |name: &str| {
            let there = strings.contains(&crate::hash::string_id(name));
            vec![(String::new(), there.then(|| name.to_owned()))]
        };
        let facts = check::Facts {
            sound: Some(&sound),
            text: Some(&text),
        };
        let had = original
            .and_then(|o| Dialogue::parse(o).ok())
            .map(|o| check::check(&o, facts))
            .unwrap_or_default();
        let mut new = check::new_issues(check::check(&d, facts), &had);
        new.retain(|i| i.level == check::Level::Warning);
        check::lines(&new)
    }
}

/// Attributes that still name objects the edits removed: in the whole game,
/// as objects name objects of other streams.
fn removed_findings(
    game: &GameInstance,
    ws: &Workspace,
    filter: Option<&str>,
) -> Result<Vec<Finding>> {
    let removed = refs::removed_objects(ws);
    let mut by_group: BTreeMap<ResourceKey, Vec<refs::Reference>> = BTreeMap::new();
    for r in refs::references_to(game, ws, &removed)? {
        if passes(filter, &r.key) {
            by_group.entry(r.key.clone()).or_default().push(r);
        }
    }
    Ok(by_group
        .into_iter()
        .map(|(key, list)| {
            let shown: Vec<String> = list
                .iter()
                .take(4)
                .map(|r| format!("object {} ({}) {}", r.object, r.class, r.attribute))
                .collect();
            Finding::key(
                &key,
                format!(
                    "{} attribute(s) name an object the edits removed: {}{}",
                    list.len(),
                    shown.join(", "),
                    if list.len() > 4 { ", …" } else { "" }
                ),
            )
        })
        .collect())
}

/// Whether `key` passes the filter of [`Params::filter`] (lower case).
fn passes(filter: Option<&str>, key: &ResourceKey) -> bool {
    filter.is_none_or(|f| key.to_string().to_ascii_lowercase().contains(f))
}

/// The streams loaded with a stream: its `prerequisites`
/// ([`Workspace::load_scope`], the stream first) and what the game streams
/// among them (`game_streams`) reach ([`ReferenceChecker::reach`]: the
/// streams their data loads).
pub(crate) fn load_scope(
    game: &GameInstance,
    checker: &mut ReferenceChecker<'_>,
    mut scope: Vec<String>,
    game_streams: &[usize],
) -> Vec<String> {
    for &s in game_streams {
        for r in checker.reach(s).unwrap_or_default() {
            let name = game.streams()[r].stream_name();
            if !scope.contains(&name) {
                scope.push(name);
            }
        }
    }
    scope
}

/// A few stream names: the first three and how many more.
fn some_streams(streams: &[String]) -> String {
    match streams.len() {
        0..=3 => streams.join(", "),
        n => format!("{} and {} more", streams[..3].join(", "), n - 3),
    }
}

/// The findings of references an edit adds that no stream loaded with
/// their stream satisfies: where the game has the target, and the streams
/// a copy is needed in — the rule of [`crate::navigation::placement::place`]: every stream
/// that refers to it, except one under another such stream.
fn unresolved_findings(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    added: &HashMap<String, Provided>,
    parents: &HashMap<String, Vec<String>>,
    unresolved: &[(ResourceKey, Target)],
) -> Vec<Finding> {
    if unresolved.is_empty() {
        return Vec::new();
    }
    let mut users: BTreeMap<Target, Vec<String>> = BTreeMap::new();
    for (key, t) in unresolved {
        let list = users.entry(*t).or_default();
        if !list.contains(&key.stream) {
            list.push(key.stream.clone());
        }
    }
    let ancestors: HashMap<String, Vec<String>> = users
        .values()
        .flatten()
        .map(|u| {
            let mut a = ws.load_scope(parents, u);
            a.retain(|s| s != u);
            (u.clone(), a)
        })
        .collect();
    let mut materials = None;
    let mut out = Vec::new();
    for (t, list) in &users {
        let holders = crate::missing::holders(game, index, added, &mut materials, t);
        let copies = crate::missing::copy_streams(list, &ancestors);
        let what = if holders.is_empty() {
            format!(
                "unresolved reference: {} is in no stream loaded with it, nor in any stream of the game or the workspace",
                target_text(t)
            )
        } else {
            format!(
                "unresolved reference: {} is in no stream loaded with it; it is in {}: a copy is needed in {}",
                target_text(t),
                some_streams(&holders),
                copies.join(", ")
            )
        };
        for (key, _) in unresolved.iter().filter(|(_, u)| u == t) {
            out.push(Finding {
                holders: holders.clone(),
                copies: copies.clone(),
                ..Finding::key(key, what.clone()).from(Check::Reference(*t))
            });
        }
    }
    out
}

/// The resources of stream `name` in the order the workspace writes them:
/// the original stream with the added resources at their places (a stream
/// the workspace creates: its resources in file order), each with its
/// data as the workspace leaves it when it is a mesh or a material.
fn written_order(
    game: &GameInstance,
    ws: &Workspace,
    name: &str,
) -> Result<Vec<(ResourceKey, Option<Vec<u8>>)>> {
    let wanted = |t: u32| t == TYPE_MESH || t == TYPE_MATERIAL;
    let Some(stream) = game
        .find_stream(name)
        .filter(|_| ws.new_stream(name).is_none())
    else {
        return ws
            .new_stream_resources(name)
            .into_iter()
            .map(|c| {
                let data = if wanted(c.key.type_id) {
                    ws.data(&c.key)?
                } else {
                    None
                };
                Ok((c.key.clone(), data))
            })
            .collect();
    };
    let original = StreamFile::open(game.original_path(&game.streams()[stream]))?;
    let layout = original.layout();
    // (place, after the additions there, order among them)
    let mut list: Vec<((usize, bool, u64), ResourceKey)> = layout
        .resources
        .iter()
        .enumerate()
        .map(|(i, r)| ((i, true, 0), ResourceKey::new(name, &r.header)))
        .collect();
    for c in ws.changes().filter(|c| c.key.stream == name) {
        let Some(added) = &c.added else { continue };
        let at = added
            .before
            .as_ref()
            .and_then(|b| b.find_in(layout))
            .unwrap_or(layout.resources.len());
        list.push(((at, false, added.order), c.key.clone()));
    }
    list.sort_by_key(|(place, _)| *place);
    list.into_iter()
        .map(|((at, original_resource, _), key)| {
            let data = if !wanted(key.type_id) {
                None
            } else if ws.change(&key).is_some() {
                ws.data(&key)?
            } else if original_resource {
                Some(original.resource_data(at)?)
            } else {
                None
            };
            Ok((key, data))
        })
        .collect()
}

/// Meshes the workspace leaves before their material in streams it changes
/// (added resources, their places, changed meshes and materials): the game
/// binds the materials of a mesh when the mesh loads, so a material only
/// its own stream holds must come before the mesh
/// ([`create::materials_after_meshes`]).
fn order_findings(
    game: &GameInstance,
    ws: &Workspace,
    checker: &mut ReferenceChecker<'_>,
    parents: &HashMap<String, Vec<String>>,
    added: &HashMap<String, Provided>,
    filter: Option<&str>,
) -> Result<Vec<Finding>> {
    let streams: BTreeSet<String> = ws
        .changes()
        .filter(|c| passes(filter, &c.key))
        .filter(|c| c.is_added() || matches!(c.key.type_id, TYPE_MESH | TYPE_MATERIAL))
        .map(|c| c.key.stream.clone())
        .collect();
    let mut out = Vec::new();
    for name in streams {
        let order = written_order(game, ws, &name)?;
        let items: Vec<OrderItem> = order
            .iter()
            .map(|(key, data)| match (key.type_id, data) {
                (TYPE_MATERIAL, Some(d)) => crate::io::read_u32(d, 8, crate::io::Endian::Little)
                    .map_or(OrderItem::Other, OrderItem::Material),
                (TYPE_MESH, Some(d)) => create::references(TYPE_MESH, d)
                    .map_or(OrderItem::Other, |t| {
                        OrderItem::Mesh(create::material_targets(&t))
                    }),
                _ => OrderItem::Other,
            })
            .collect();
        if !items.iter().any(|i| matches!(i, OrderItem::Mesh(_))) {
            continue;
        }
        // Streams loaded with this one, without it.
        let prerequisites = ws.load_scope(parents, &name);
        let own = game
            .find_stream(&name)
            .filter(|_| ws.new_stream(&name).is_none());
        let others: Vec<usize> = prerequisites
            .iter()
            .filter(|s| **s != name)
            .filter_map(|s| game.find_stream(s))
            .collect();
        let mut game_streams = others.clone();
        game_streams.extend(own);
        let scope = load_scope(game, checker, prerequisites, &game_streams);
        let found = create::materials_after_meshes(&items, |hash| {
            let t = Target::Material(hash);
            scope
                .iter()
                .filter(|s| **s != name)
                .any(|s| added.get(s).is_some_and(|p| p.provides(&t)))
                || own.is_some_and(|s| checker.provided_elsewhere(s, &t).unwrap_or(true))
                || others
                    .iter()
                    .any(|&s| checker.provides(s, &t).unwrap_or(true))
        });
        for f in found {
            out.push(Finding::key(
                &order[f.mesh].0,
                format!(
                    "material {:08x} comes after the mesh in the stream ({}): the game binds \
                     materials when the mesh loads; the material must come before the mesh",
                    f.material, order[f.at].0
                ),
            ));
        }
    }
    Ok(out)
}

/// `(stream, resource)` of resources of the game.
type Places = Vec<(usize, usize)>;

/// How copies of a resource are found: a material by the name hash in its
/// data (the game keeps materials by it), anything else by type and ids.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord)]
enum CopyGroup {
    Material(u32),
    Key(u32, [u32; 4]),
}

/// Copies of a resource the workspace changes or adds that it leaves with
/// other data in other streams (warnings): the game uses the copy it loads
/// first, so which data shows depends on the order the streams load.
/// Copies whose data differed in the game already are left out.
fn copy_findings(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    filter: Option<&str>,
) -> Result<Vec<Finding>> {
    let group_of = |c: &crate::workspace::Change| -> Option<CopyGroup> {
        if c.key.type_id == TYPE_MATERIAL {
            let data = ws.data(&c.key).ok().flatten()?;
            crate::io::read_u32(&data, 8, crate::io::Endian::Little)
                .ok()
                .map(CopyGroup::Material)
        } else {
            // SimGroups are not copies of each other; a texture's data and a
            // mesh's vertices go with the header and the mesh: one warning
            // for the pair.
            let paired = [
                TYPE_SIMGROUP,
                crate::resource::texture::TYPE_TG4D,
                TYPE_MESH_VOLATILE,
            ];
            (c.key.ids != [0; 4] && !paired.contains(&c.key.type_id))
                .then_some(CopyGroup::Key(c.key.type_id, c.key.ids))
        }
    };
    // Changes by group, in the order of the workspace.
    let mut groups: BTreeMap<CopyGroup, Vec<&crate::workspace::Change>> = BTreeMap::new();
    for c in ws.changes() {
        if let Some(g) = group_of(c) {
            groups.entry(g).or_default().push(c);
        }
    }
    groups.retain(|_, list| list.iter().any(|c| passes(filter, &c.key)));
    if groups.is_empty() {
        return Ok(Vec::new());
    }
    let materials = groups
        .keys()
        .any(|g| matches!(g, CopyGroup::Material(_)))
        .then(|| crate::resource::material::game_copies(game));
    // `(stream, resource)` of the game's copies of each key.
    let mut keys: HashMap<(u32, [u32; 4]), Places> = groups
        .keys()
        .filter_map(|g| match g {
            CopyGroup::Key(t, ids) => Some(((*t, *ids), Vec::new())),
            CopyGroup::Material(_) => None,
        })
        .collect();
    for e in &index.entries {
        if let Some(list) = keys.get_mut(&(e.header.type_id, e.header.ids)) {
            list.push((e.stream as usize, e.resource as usize));
        }
    }
    let mut out = Vec::new();
    for (group, changes) in &groups {
        let in_game: &[(usize, usize)] = match group {
            CopyGroup::Material(h) => materials
                .as_ref()
                .and_then(|m| m.get(h))
                .map_or(&[], Vec::as_slice),
            CopyGroup::Key(t, ids) => keys.get(&(*t, *ids)).map_or(&[], Vec::as_slice),
        };
        // Every copy: key, data now, data in the game (`None`: added).
        let mut copies: Vec<(ResourceKey, Blob, Option<Blob>)> = Vec::new();
        for &(s, r) in in_game {
            let file = game.open_stream(s)?;
            let Some(header) = file.layout().resources.get(r).map(|r| r.header) else {
                continue;
            };
            let key = ResourceKey::new(&game.streams()[s].stream_name(), &header);
            if let Some(c) = ws.change(&key) {
                if !c.is_added() && !c.removed && group_of(c) == Some(*group) {
                    copies.push((key, c.payload.clone(), Some(c.made_on().clone())));
                }
                continue;
            }
            let data = Blob::of(&ws.current_data(game, s, r)?);
            copies.push((key, data.clone(), Some(data)));
        }
        for c in changes.iter().filter(|c| c.is_added()) {
            copies.push((c.key.clone(), c.payload.clone(), None));
        }
        let Some(first) = changes.iter().find(|c| passes(filter, &c.key)) else {
            continue;
        };
        let Some((_, now, base)) = copies.iter().find(|(k, ..)| k == &first.key).cloned() else {
            continue;
        };
        let mut differ: Vec<String> = copies
            .iter()
            .filter(|(k, n, b)| {
                k != &first.key && *n != now && (base.is_none() || b.is_none() || *b == base)
            })
            .map(|(k, ..)| k.stream.clone())
            .collect();
        differ.dedup();
        if differ.is_empty() {
            continue;
        }
        let what = match group {
            CopyGroup::Material(h) => {
                let name = ws
                    .data(&first.key)
                    .ok()
                    .flatten()
                    .and_then(|d| crate::resource::material::Material::parse(&d).ok())
                    .map_or_else(|| format!("{h:08x}"), |m| m.name);
                format!("material {name}")
            }
            CopyGroup::Key(t, ids) => format!(
                "{} {}",
                crate::resource::names::type_tags().display(*t),
                ids.map(hex).join(".")
            ),
        };
        out.push(Finding::key(
            &first.key,
            format!(
                "copies of {what} are left with other data in {} of {} stream(s): {}; the game \
                 takes whichever copy it loads first",
                differ.len(),
                copies.len(),
                some_streams(&differ)
            ),
        ));
    }
    Ok(out)
}
