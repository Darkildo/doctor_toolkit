//! Portable checks for one project and scope. No paths, launch instructions
//! or live commands are accepted from the project. Loading never plays a check.
use std::collections::BTreeMap;
use std::fs;
use std::io::Read;
use std::path::{Path, PathBuf};

use doctor_toolkit::atomic;
use doctor_toolkit::live::record::GameTrace;
use doctor_toolkit::logic_graph::LogicGraph;
use doctor_toolkit::logic_graph::run::{
    Actor, Breakpoint, Entry, Input, ManualOut, ManualReaction, Run, RunInput, Stop, Until,
};
use doctor_toolkit::logic_graph::trace::TraceMap;
use doctor_toolkit::play::profiles::{
    Profiles,
    restore::{Archive, Status},
};
use doctor_toolkit::project::Project;
use doctor_toolkit::workspace::{Workspace, store::sha256_hex};
use doctor_toolkit_mods::i18n::{tr, trf};
use serde::{Deserialize, Serialize};

const VERSION: u32 = 1;
const MAX_SIZE: usize = 32 << 20;
type Result<T> = std::result::Result<T, String>;

fn detail(e: impl std::fmt::Display) -> String {
    e.to_string()
}

fn digest(data: &impl Serialize) -> Result<String> {
    Ok(sha256_hex(&serde_json::to_vec(data).map_err(detail)?))
}

#[derive(Default, Debug, Clone, PartialEq, Serialize, Deserialize)]
pub(super) struct Context {
    pub scope: String,
    project: Option<String>,
    snapshot: Option<String>,
    workspace: Option<String>,
    profile: Option<String>,
    profile_sha256: Option<String>,
    // A reference from local build history. The live protocol does not
    // identify the installed build of the process that sent a message.
    last_launched_build: Option<String>,
    graph: String,
    nodes: BTreeMap<String, String>,
    pub unreadable: usize,
}

fn node_key(stream: &str, resource: usize, guid: impl std::fmt::Display) -> String {
    format!("{stream}#{resource}:{guid}")
}

fn key(a: &Actor) -> String {
    node_key(&a.stream, a.location.resource, a.guid)
}

#[derive(Default)]
pub(super) struct Source {
    pub root: Option<PathBuf>,
    pub settings: Option<PathBuf>,
    pub scope: String,
}

impl Source {
    pub fn capture(
        &self,
        input: &RunInput,
        unreadable: usize,
        ws: Option<&Workspace>,
    ) -> Result<Context> {
        let mut context = Context {
            scope: self.scope.clone(),
            unreadable,
            ..Context::default()
        };
        self.identify(&mut context, ws)?;
        let chunks: BTreeMap<_, _> = input
            .chunks
            .iter()
            .map(|(k, v)| (k, sha256_hex(v)))
            .collect();
        let lua = doctor_toolkit::hash::string_id("LuaAudioScript");
        let mut groups = Vec::new();
        for (g, only) in input
            .groups
            .iter()
            .map(|g| (g, None))
            .chain(input.around.iter().map(|(g, only)| (g, Some(only))))
        {
            groups.push((
                &g.stream,
                g.location.resource,
                only,
                sha256_hex(&g.group.encode()),
            ));
            for (i, o) in g.group.objects.iter().enumerate() {
                if only.is_some_and(|ids| !ids.contains(&i)) {
                    continue;
                }
                let packets: Vec<_> = o
                    .components
                    .iter()
                    .chain(&o.packets)
                    .map(|&p| &g.group.packets[p])
                    .collect();
                let mut id = node_key(&g.stream, g.location.resource, o.guid);
                if context.nodes.contains_key(&id) {
                    id.push_str(&format!("@{i}"));
                }
                let script = match g.group.attr(o, lua, 3) {
                    Some(doctor_toolkit::resource::simgroup::Value::Guid(guid)) => {
                        guid.resource_id().and_then(|id| chunks.get(&id))
                    }
                    _ => None,
                };
                context.nodes.insert(
                    id,
                    digest(&(o.class, o.flags, o.flags2, &o.links, packets, script))?,
                );
            }
        }
        let entries: BTreeMap<_, _> = input.entries.iter().collect();
        context.graph = digest(&(groups, chunks, entries, &input.variables))?;
        Ok(context)
    }

    pub fn identify(&self, context: &mut Context, ws: Option<&Workspace>) -> Result<()> {
        context.profile = None;
        context.profile_sha256 = None;
        context.last_launched_build = None;
        if let Some(ws) = ws {
            context.workspace = Some(digest(ws.manifest())?);
        }
        if let Some(root) = &self.root {
            let project = Project::open_outline(root).map_err(detail)?;
            context.project = Some(project.config.project.id.clone());
            context.snapshot = Some(project.config.game.database_sha256.clone());
            if let Some(settings) = &self.settings
                && let Ok(profiles) = Profiles::load(&project, settings)
                && let Some(profile) = profiles.active()
            {
                context.profile = Some(profile.name.clone());
                context.profile_sha256 = Some(digest(profile)?);
                if let Ok(history) =
                    Archive::open(&project, settings, profile).and_then(|a| a.history())
                {
                    context.last_launched_build = history
                        .pending
                        .filter(|b| b.status == Status::Launched)
                        .or(history.confirmed)
                        .map(|b| b.id);
                }
            }
        }
        Ok(())
    }

    fn path(&self, create: bool) -> Result<PathBuf> {
        let root = self
            .root
            .as_ref()
            .ok_or_else(|| tr("logic_check.no_project").to_owned())?;
        let dir = root.join("logic-scenarios");
        if create && !dir.exists() {
            fs::create_dir(&dir).map_err(detail)?;
        }
        if fs::canonicalize(&dir).map_err(detail)?
            != fs::canonicalize(root)
                .map_err(detail)?
                .join("logic-scenarios")
        {
            return Err(tr("logic_check.invalid").to_owned());
        }
        let path = dir.join(format!("{}.json", sha256_hex(self.scope.as_bytes())));
        if path.is_symlink() {
            return Err(tr("logic_check.invalid").to_owned());
        }
        Ok(path)
    }
}

fn short(value: Option<&str>) -> &str {
    value.map(|s| s.get(..12).unwrap_or(s)).unwrap_or("—")
}

impl Context {
    pub fn same_graph(&self, other: &Self) -> bool {
        self.scope == other.scope
            && self.project == other.project
            && self.snapshot == other.snapshot
            && self.graph == other.graph
    }

    pub fn label(&self) -> String {
        trf(
            "logic_check.context",
            &[
                ("profile", &self.profile.as_deref().unwrap_or("—")),
                ("build", &short(self.last_launched_build.as_deref())),
                ("workspace", &short(self.workspace.as_deref())),
                ("graph", &short(Some(&self.graph))),
                ("errors", &self.unreadable),
            ],
        )
    }

    fn changes(&self, new: &Self) -> Vec<String> {
        let mut list = Vec::new();
        if self.project != new.project || self.snapshot != new.snapshot || self.scope != new.scope {
            list.push(tr("logic_check.different_scope").into());
        }
        if self.profile_sha256 != new.profile_sha256
            || self.last_launched_build != new.last_launched_build
            || self.workspace != new.workspace
        {
            list.push(tr("logic_check.build_changed").into());
        }
        if self.graph != new.graph || self.unreadable != new.unreadable {
            list.push(tr("logic_check.graph_changed").into());
            for (key, value) in &self.nodes {
                match new.nodes.get(key) {
                    None => list.push(format!("− {key}")),
                    Some(v) if value != v => list.push(format!("~ {key}")),
                    _ => {}
                }
            }
            list.extend(
                new.nodes
                    .keys()
                    .filter(|k| !self.nodes.contains_key(*k))
                    .map(|k| format!("+ {k}")),
            );
        }
        list
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) enum Action {
    Advance(Until),
    Input(String),
    ToggleMessage(u32),
    ToggleObject(String),
    React {
        object: String,
        on: Option<String>,
        send: ManualOut,
    },
}

impl Action {
    pub fn toggle(run: &Run, b: &Breakpoint) -> Self {
        match b {
            Breakpoint::Message(hash) => Self::ToggleMessage(*hash),
            Breakpoint::Object(i) => Self::ToggleObject(key(&run.actors()[*i])),
        }
    }

    pub fn reaction(a: &Actor, on: Option<String>, send: ManualOut) -> Self {
        Self::React {
            object: key(a),
            on,
            send,
        }
    }

    fn actor(run: &Run, id: &str) -> Result<usize> {
        let mut found = run
            .actors()
            .iter()
            .enumerate()
            .filter(|(_, a)| key(a) == id);
        if let Some((i, _)) = found.next()
            && found.next().is_none()
        {
            return Ok(i);
        }
        Err(trf("logic_check.missing", &[("id", &id)]))
    }

    pub fn apply(&self, run: &mut Run) -> Result<()> {
        match self {
            Self::Advance(until) => {
                let left = 20_000usize.saturating_sub(run.steps() as usize);
                if left == 0 || run.run(*until, left) == Stop::Limit {
                    return Err(tr("logic_run.stopped_limit").into());
                }
            }
            Self::Input(s) => run.schedule(run.time(), Input::parse(s).map_err(detail)?),
            Self::ToggleMessage(hash) => {
                run.toggle_breakpoint(Breakpoint::Message(*hash));
            }
            Self::ToggleObject(id) => {
                run.toggle_breakpoint(Breakpoint::Object(Self::actor(run, id)?));
            }
            Self::React { object, on, send } => {
                let i = Self::actor(run, object)?;
                run.add_reaction(&ManualReaction {
                    object: format!("#{i}"),
                    on: on.clone(),
                    send: vec![send.clone()],
                });
            }
        }
        Ok(())
    }
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Script {
    pub start: String,
    pub lua: bool,
    pub seed: u32,
    pub until: String,
    pub actions: Vec<Action>,
}

#[derive(Serialize, Deserialize)]
pub(super) struct Check {
    version: u32,
    pub context: Context,
    pub script: Script,
    pub journal: Vec<Entry>,
}

#[derive(Default)]
pub(super) struct Lab {
    pub source: Source,
    pub current: Option<Context>,
    pub script: Option<Script>,
    pub saved: Option<Check>,
    pub changes: Vec<String>,
}

impl Lab {
    pub fn begin(&mut self, context: Result<Context>, script: Option<Script>) {
        self.current = context.ok();
        if self.current.is_none() {
            self.saved = None;
        }
        self.script = script;
        self.changes.clear();
        if let (Some(saved), Some(now)) = (&self.saved, &self.current) {
            if saved.context.scope != now.scope || saved.context.project != now.project {
                self.saved = None;
            } else {
                self.changes = saved.context.changes(now);
            }
        }
    }

    pub fn record(&mut self, action: Action) {
        if let Some(script) = &mut self.script {
            script.actions.push(action);
        }
    }

    pub fn save(&mut self, run: &Run, until: &str) -> Result<PathBuf> {
        let (Some(context), Some(script)) = (&self.current, &self.script) else {
            return Err(tr("logic_check.invalid").into());
        };
        let mut script = script.clone();
        script.until = until.to_owned();
        if script.actions.len() > 4096 || run.steps() > 20_000 {
            return Err(tr("logic_check.limit").into());
        }
        let path = self.source.path(true)?;
        let check = Check {
            version: VERSION,
            context: context.clone(),
            script,
            journal: run.journal().to_vec(),
        };
        write_json(&path, &check)?;
        self.saved = Some(check);
        self.changes.clear();
        Ok(path)
    }

    pub fn open(&mut self) -> Result<()> {
        self.saved = None;
        self.changes.clear();
        let check: Check = read_json(&self.source.path(false)?)?;
        let Some(now) = &self.current else {
            return Err(tr("logic_check.invalid").into());
        };
        if check.version != VERSION
            || check.context.scope != now.scope
            || check.context.project != now.project
            || check.script.actions.len() > 4096
        {
            return Err(tr("logic_check.invalid").into());
        }
        self.changes = check.context.changes(now);
        self.saved = Some(check);
        Ok(())
    }
}

fn write_json(path: &Path, value: &impl Serialize) -> Result<()> {
    let bytes = serde_json::to_vec(value).map_err(detail)?;
    if bytes.len() > MAX_SIZE {
        return Err(tr("logic_check.limit").into());
    }
    atomic::write(path, &bytes).map_err(detail)
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let mut bytes = Vec::new();
    fs::File::open(path)
        .map_err(detail)?
        .take(MAX_SIZE as u64 + 1)
        .read_to_end(&mut bytes)
        .map_err(detail)?;
    if bytes.len() > MAX_SIZE {
        return Err(tr("logic_check.limit").into());
    }
    serde_json::from_slice(&bytes).map_err(detail)
}

#[derive(Default, Clone, Copy, Debug, PartialEq, Serialize, Deserialize)]
pub(super) struct Quality {
    pub lost: u64,
    pub counted: u64,
    pub inferred: usize,
    pub unknown: usize,
}

impl Quality {
    pub fn count(trace: &GameTrace, graph: &LogicGraph) -> Self {
        let map = TraceMap::new(graph);
        let mut stats = Self {
            lost: trace.dropped(),
            counted: trace
                .events
                .iter()
                .filter(|e| e.tallied())
                .map(|e| u64::from(e.count))
                .sum(),
            ..Self::default()
        };
        for e in trace
            .events
            .iter()
            .filter(|e| !e.tallied() && e.sender.is_none())
        {
            if map.hits(graph, e).sent.is_empty() {
                stats.unknown += 1
            } else {
                stats.inferred += 1
            }
        }
        stats
    }

    pub fn label(self) -> String {
        trf(
            "logic_check.quality",
            &[
                ("lost", &self.lost),
                ("counted", &self.counted),
                ("inferred", &self.inferred),
                ("unknown", &self.unknown),
            ],
        )
    }
}

#[derive(Serialize, Deserialize)]
struct Link {
    version: u32,
    sha256: String,
    context: Context,
    quality: Option<Quality>,
}

fn sibling(path: &Path) -> PathBuf {
    let mut p = path.as_os_str().to_os_string();
    p.push(".context.json");
    p.into()
}

// Keep both existing journal formats readable by the CLI and old editors.
// A partially replaced pair can never link an old context to a new journal.
pub(super) fn export(
    path: &Path,
    bytes: &[u8],
    context: Option<&Context>,
    quality: Option<Quality>,
) -> Result<()> {
    if let Some(dir) = path.parent()
        && !dir.as_os_str().is_empty()
    {
        fs::create_dir_all(dir).map_err(detail)?;
    }
    atomic::write(path, bytes).map_err(detail)?;
    let Some(context) = context else {
        return Err(tr("logic_check.unlinked").into());
    };
    write_json(
        &sibling(path),
        &Link {
            version: VERSION,
            sha256: sha256_hex(bytes),
            context: context.clone(),
            quality,
        },
    )
}

pub(super) fn linked(path: &Path, bytes: &[u8], now: Option<&Context>) -> String {
    if let Ok(link) = read_json::<Link>(&sibling(path))
        && link.version == VERSION
        && link.sha256 == sha256_hex(bytes)
    {
        let mut label = link.context.label();
        if let Some(now) = now {
            for change in link.context.changes(now).iter().take(12) {
                label.push('\n');
                label.push_str(change);
            }
        }
        label
    } else {
        tr("logic_check.unlinked").into()
    }
}

#[cfg(test)]
mod tests;
