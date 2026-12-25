//! The content of a mod: what [`crate::validate`] says about its resources,
//! and what only a release needs to know — names that lead nowhere
//! (textures, objects, variables, texts), dialogues without a way out, and
//! sizes the game's own files never reach.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{Code, Issue, Level, Place};
use crate::Result;
use crate::create::{self, ReferenceChecker, TYPE_MATERIAL, TYPE_SIMGROUP, Target};
use crate::game::{GameInstance, ResourceIndex};
use crate::game_types::SemanticType;
use crate::game_types::message::MessageCatalog;
use crate::hash::string_id;
use crate::logic_graph::LogicSchema;
use crate::logic_graph::check::ProblemKind;
use crate::mods::{ModManager, ModManifest};
use crate::path_limit;
use crate::resource::dlg::{self, Dialogue, TYPE_DLG};
use crate::resource::lh2::StringTable;
use crate::resource::logic::TYPE_VARIABLE_DICTIONARY;
use crate::resource::lua::{Chunk, Constant, Proto};
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::resource::texture::TYPE_TG4H;
use crate::resource::variabledictionary::VariableDictionary;
use crate::text::TYPE_LH2;
use crate::validate::{self, Check, Finding};
use crate::workspace::{ResourceKey, Workspace};

/// The largest texture side of the game (1.0.789.0: 16 textures of
/// 1024 × 1024).
pub const LARGEST_GAME_TEXTURE: u16 = 1024;

/// Nothing smaller than this is told as large: the largest dictionary of the
/// game is no limit for a dictionary.
const LARGE: u64 = 1 << 20;

/// Objects that name a variable by its hash: class, attributes, whether the
/// game switches the object off when the variable is not found (VariableSwitch
/// and VariableWatcher: exe `0x004420F0`, `0x004088C0`).
const VARIABLE_USERS: [(u32, &str, std::ops::RangeInclusive<u16>, bool); 4] = [
    (0x5555_e170, "VariableSwitch", 1..=1, true),
    (0x2915_5ec0, "VariableWatcher", 4..=4, true),
    (0x5ee8_ce40, "VariableOperator", 2..=2, false),
    (0xc7be_cb2f, "VariableCombiner", 4..=11, false),
];

/// Checks the changes of `ws` on `game`. `installed` is the game whose mod
/// manager may have a mod that holds what is missing (`None`: `game`).
pub(super) fn check(
    game: &GameInstance,
    ws: &Workspace,
    installed: Option<&GameInstance>,
    manifest: &ModManifest,
    issues: &mut Vec<Issue>,
) -> Result<()> {
    let (index, _) = game.build_index(|_| {});
    let report = validate::validate(game, &index, ws, &validate::Params::default())?;
    let givers = Givers::new(installed.unwrap_or(game), manifest);
    let all = report
        .errors
        .iter()
        .map(|f| (Level::Error, f))
        .chain(report.warnings.iter().map(|f| (Level::Warning, f)));
    let mut as_in_game: Vec<&str> = Vec::new();
    for (level, finding) in all {
        match (finding.kind, &finding.message) {
            (Some(kind), Some(name)) if one_ended(name, kind) => as_in_game.push(name),
            _ => issues.extend(of_finding(level, finding, &givers)),
        }
    }
    issues.extend(messages_as_in_game(as_in_game));
    let changed = Changed::read(ws);
    textures(game, &index, ws, &changed, &givers, issues);
    dialogues(game, ws, &index, &changed, issues);
    empty_texts(&changed, issues);
    logic(game, ws, &index, &changed, issues)?;
    sizes(game, ws, &index, issues)?;
    Ok(())
}

fn at(key: &ResourceKey, element: impl Into<String>) -> Place {
    Place::Resource {
        key: key.to_string(),
        element: Some(element.into()),
    }
}

/// Mods installed in the game that the checked mod does not name, by what
/// they add.
struct Givers {
    by_ids: HashMap<[u32; 4], String>,
    textures: HashMap<u32, String>,
}

impl Givers {
    fn new(game: &GameInstance, manifest: &ModManifest) -> Self {
        let mut out = Self {
            by_ids: HashMap::new(),
            textures: HashMap::new(),
        };
        if !crate::mods::mods_dir(game.root()).is_dir() {
            return out;
        }
        let Ok(manager) = ModManager::open(game) else {
            return out;
        };
        let mut named: HashSet<String> = [manifest.id.clone()].into();
        for id in manifest.depends.keys() {
            named.extend(manager.dependencies(id));
            named.insert(id.clone());
        }
        for m in manager.mods().iter().filter(|m| !named.contains(&m.id)) {
            for r in m.manifest.added() {
                if r.key.type_id == TYPE_TG4H {
                    out.textures.insert(r.key.ids[3], m.id.clone());
                }
                out.by_ids.insert(r.key.ids, m.id.clone());
            }
        }
        out
    }

    fn of(&self, target: &Target) -> Option<&String> {
        match target {
            Target::Guid(ids) => self.by_ids.get(ids),
            Target::Texture(hash) => self.textures.get(hash),
            Target::Material(_) => None,
        }
    }
}

/// A finding of [`crate::validate`] as an issue. The state of the workspace
/// and the project is looked at apart ([`super`]).
fn of_finding(level: Level, f: &Finding, givers: &Givers) -> Option<Issue> {
    let place = match (&f.key, &f.stream, &f.message) {
        (Some(key), ..) => Place::Resource {
            key: key.clone(),
            element: None,
        },
        (None, Some(stream), _) => Place::Stream {
            stream: stream.clone(),
        },
        (None, None, Some(message)) => Place::Message {
            message: message.clone(),
        },
        _ => Place::Mod,
    };
    let code = match f.check {
        Check::State => return None,
        Check::Data if f.what.contains("never ends") => Code::DialogueNoExit,
        Check::Data => Code::BadData,
        Check::Names if f.what.contains("no font") => Code::MissingLetters,
        Check::Names if f.what.contains("speech event") => Code::DialogueSilent,
        Check::Names if f.what.contains("string table") => Code::DialogueNoText,
        Check::Names => Code::ContentNote,
        Check::Reference(target) => {
            if let Some(id) = givers.of(&target) {
                return Some(from_other_mod(id, &place, &target.text()));
            }
            Code::BrokenReference
        }
        Check::Order => Code::WrongOrder,
        Check::Copies => Code::CopiesDiffer,
        Check::Removed => Code::MissingObject,
        Check::Messages => Code::Message,
        Check::Venues if level == Level::Error => Code::BadData,
        Check::Venues | Check::People | Check::Times => Code::ContentNote,
    };
    Some(Issue::new(level, code, place, f.what.clone()))
}

/// One line about the messages that have only one end in the game's own
/// logic too: a copy of a game object brings them along.
fn messages_as_in_game(mut names: Vec<&str>) -> Option<Issue> {
    const SHOWN: usize = 8;
    names.sort_unstable();
    names.dedup();
    if names.is_empty() {
        return None;
    }
    let more = match names.len().checked_sub(SHOWN) {
        None | Some(0) => String::new(),
        Some(n) => format!(" and {n} more"),
    };
    let shown = names[..names.len().min(SHOWN)].join("`, `");
    Some(Issue::advice(
        Code::Message,
        Place::Mod,
        format!(
            "`{shown}`{more}: sent but not heard, or heard but not sent by objects, as in the \
             game without the mod"
        ),
    ))
}

/// Whether the message has only this end in the game's own logic too.
fn one_ended(name: &str, kind: ProblemKind) -> bool {
    let Some(m) = MessageCatalog::gf2().get(string_id(name)) else {
        return false;
    };
    match kind {
        ProblemKind::HeardNeverSent => m.senders().is_empty() && !m.listeners().is_empty(),
        ProblemKind::SentNeverHeard => m.listeners().is_empty() && !m.senders().is_empty(),
        ProblemKind::HashCollision | ProblemKind::HashCollisionInEdit => false,
    }
}

fn from_other_mod(id: &str, place: &Place, what: &str) -> Issue {
    Issue::error(
        Code::MissingDependency,
        Place::Dependency { id: id.to_owned() },
        format!(
            "{place} needs {what}, which the installed mod {id} adds; the dependencies do not name that mod"
        ),
    )
}

/// The changed resources the checks below read.
struct Changed {
    /// Key, data now, data before (`None`: added).
    list: Vec<(ResourceKey, Vec<u8>, Option<Vec<u8>>)>,
}

impl Changed {
    fn read(ws: &Workspace) -> Self {
        let wanted = [
            TYPE_MATERIAL,
            TYPE_DLG,
            TYPE_LH2,
            TYPE_SIMGROUP,
            TYPE_VARIABLE_DICTIONARY,
        ];
        let list = ws
            .changes()
            .filter(|c| !c.removed && wanted.contains(&c.key.type_id))
            .filter_map(|c| {
                let data = ws.data(&c.key).ok().flatten()?;
                let before = match c.is_added() {
                    true => None,
                    false => ws.original_data(&c.key).ok().flatten(),
                };
                Some((c.key.clone(), data, before))
            })
            .collect();
        Self { list }
    }

    fn of(
        &self,
        type_id: u32,
    ) -> impl Iterator<Item = (&ResourceKey, &[u8], Option<&[u8]>)> + use<'_> {
        self.list
            .iter()
            .filter(move |(key, ..)| key.type_id == type_id)
            .map(|(key, data, before)| (key, data.as_slice(), before.as_deref()))
    }
}

/// Every resource of type `type_id` in the game files.
fn each(game: &GameInstance, index: &ResourceIndex, type_id: u32, mut f: impl FnMut(usize, &[u8])) {
    let mut open: Option<(u32, crate::game::StreamFile)> = None;
    for e in index.entries.iter().filter(|e| e.header.type_id == type_id) {
        if open.as_ref().is_none_or(|(s, _)| *s != e.stream) {
            open = game
                .open_stream(e.stream as usize)
                .ok()
                .map(|file| (e.stream, file));
        }
        if let Some((_, file)) = &open
            && let Ok(data) = file.resource_data(e.resource as usize)
        {
            f(e.stream as usize, &data);
        }
    }
}

/// Textures a changed material names that are nowhere: not in the game, not
/// in the mod, and no material of the game names them either (five textures
/// of the engine are in no stream).
fn textures(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    changed: &Changed,
    givers: &Givers,
    issues: &mut Vec<Issue>,
) {
    let of = |data: &[u8]| -> Vec<u32> {
        create::references(TYPE_MATERIAL, data)
            .unwrap_or_default()
            .into_iter()
            .filter_map(|t| match t {
                Target::Texture(hash) => Some(hash),
                _ => None,
            })
            .collect()
    };
    let mut there: HashSet<u32> = index
        .entries
        .iter()
        .filter(|e| e.header.type_id == TYPE_TG4H)
        .map(|e| e.header.ids[3])
        .collect();
    there.extend(
        ws.changes()
            .filter(|c| c.key.type_id == TYPE_TG4H)
            .map(|c| c.key.ids[3]),
    );
    let missing: Vec<(&ResourceKey, u32)> = changed
        .of(TYPE_MATERIAL)
        .flat_map(|(key, data, before)| {
            let had = before.map(of).unwrap_or_default();
            of(data)
                .into_iter()
                .filter(|t| !there.contains(t) && !had.contains(t))
                .map(move |t| (key, t))
                .collect::<Vec<_>>()
        })
        .collect();
    if missing.is_empty() {
        return;
    }
    let mut engine = HashSet::new();
    each(game, index, TYPE_MATERIAL, |_, data| {
        engine.extend(of(data))
    });
    for (key, texture) in missing {
        if engine.contains(&texture) {
            continue;
        }
        let text = Target::Texture(texture).text();
        issues.push(match givers.textures.get(&texture) {
            Some(id) => from_other_mod(id, &super::resource(key), &text),
            None => Issue::error(
                Code::MissingTexture,
                super::resource(key),
                format!("{text} is in no stream of the game or the mod"),
            ),
        });
    }
}

/// Option names that an option of the dialogue shows, by node and option.
fn options(d: &Dialogue) -> Vec<(usize, usize, &str)> {
    let mut out = Vec::new();
    for (i, node) in d.nodes.iter().enumerate() {
        if node.kind == dlg::KIND_CHOICE {
            for o in 0..dlg::CHOICE_SLOTS {
                if let Some(label) = d.option_label(i, o) {
                    out.push((i, o, label));
                }
            }
        }
    }
    out
}

fn blank(text: &str) -> bool {
    text.chars().all(char::is_whitespace)
}

/// Texts of new options. Whether a conversation can end is a finding of
/// [`crate::validate`] ([`crate::dialogue::check`]).
fn dialogues(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    changed: &Changed,
    issues: &mut Vec<Issue>,
) {
    let mut shown: Vec<(&ResourceKey, usize, usize, String)> = Vec::new();
    for (key, data, before) in changed.of(TYPE_DLG) {
        // One that cannot be read is told by `validate`.
        let Ok(d) = Dialogue::parse(data) else {
            continue;
        };
        let old = before.and_then(|b| Dialogue::parse(b).ok());
        let had: HashSet<&str> = old
            .iter()
            .flat_map(|d| options(d).into_iter().map(|(_, _, label)| label))
            .collect();
        for (node, option, label) in options(&d) {
            if !had.contains(label) {
                shown.push((key, node, option, label.to_owned()));
            }
        }
    }
    if shown.is_empty() {
        return;
    }
    // Texts of the new options that are blank in some language column.
    let wanted: HashSet<u32> = shown.iter().map(|(.., label)| string_id(label)).collect();
    let mut empty: HashSet<u32> = HashSet::new();
    let mut look = |data: &[u8]| {
        if let Ok(t) = StringTable::parse(data) {
            for (i, hash) in t.hashes.iter().enumerate() {
                if wanted.contains(hash)
                    && t.strings.iter().any(|c| c.get(i).is_none_or(|s| blank(s)))
                {
                    empty.insert(*hash);
                }
            }
        }
    };
    for e in &index.entries {
        if e.header.type_id == TYPE_LH2
            && let Ok(data) = ws.current_data(game, e.stream as usize, e.resource as usize)
        {
            look(&data);
        }
    }
    for (_, data, before) in changed.of(TYPE_LH2) {
        if before.is_none() {
            look(data);
        }
    }
    for (key, node, option, label) in shown {
        if empty.contains(&string_id(&label)) {
            issues.push(Issue::warning(
                Code::DialogueNoText,
                at(key, format!("node {node}, option {option}")),
                format!("the text `{label}` is empty"),
            ));
        }
    }
}

/// Texts the mod leaves empty that had words, or that it adds without any.
/// (The game has four empty ones in a language.)
fn empty_texts(changed: &Changed, issues: &mut Vec<Issue>) {
    for (key, data, before) in changed.of(TYPE_LH2) {
        let Ok(t) = StringTable::parse(data) else {
            continue;
        };
        let old = before.and_then(|b| StringTable::parse(b).ok());
        let is_blank = |t: &StringTable, i: usize, column: usize| {
            t.strings
                .get(column)
                .and_then(|c| c.get(i))
                .is_none_or(|s| blank(s))
        };
        for (i, &hash) in t.hashes.iter().enumerate() {
            let was = old.as_ref().and_then(|o| Some((o, o.find(hash)?)));
            let columns: Vec<usize> = (0..t.strings.len())
                .filter(|&c| is_blank(&t, i, c) && was.is_none_or(|(o, at)| !is_blank(o, at, c)))
                .collect();
            if !columns.is_empty() {
                issues.push(Issue::warning(
                    Code::EmptyText,
                    at(key, format!("string {hash:08x}")),
                    format!(
                        "empty in {} of {} language column(s)",
                        columns.len(),
                        t.strings.len()
                    ),
                ));
            }
        }
    }
}

/// Every string of a script, also of its inner functions.
fn script_strings(p: &Proto, f: &mut dyn FnMut(&[u8])) {
    for c in &p.constants {
        if let Constant::String(s) = c {
            f(s);
        }
    }
    for inner in &p.protos {
        script_strings(inner, f);
    }
}

/// `(object, attribute, named object, the class it should have)`.
type ObjectRef = (Guid, String, Guid, &'static str);

/// Attributes of `g` that name another object.
fn object_references(schema: &LogicSchema, g: &SimGroup) -> Vec<ObjectRef> {
    let mut out = Vec::new();
    for o in &g.objects {
        for p in g.object_packets(o) {
            for a in &p.attrs {
                if let Value::Guid(id) = &a.value
                    && !id.is_nil()
                    && let Some((SemanticType::Ref(class), _)) = schema.semantic(p.class.0, a.index)
                {
                    let name = a
                        .name
                        .map_or_else(|| format!("attribute {}", a.index), str::to_owned);
                    out.push((o.guid, name, *id, class));
                }
            }
        }
    }
    out
}

/// `(object, class, attribute, variable, switched off without it)`.
type VariableUse = (Guid, &'static str, u16, u32, bool);

fn variable_uses(g: &SimGroup) -> Vec<VariableUse> {
    let mut out = Vec::new();
    for o in &g.objects {
        for (class, name, attrs, off) in &VARIABLE_USERS {
            for index in attrs.clone() {
                if let Some(Value::Hash(hash)) = g.attr(o, *class, index)
                    && hash.0 != 0
                {
                    out.push((o.guid, *name, index, hash.0, *off));
                }
            }
        }
    }
    out
}

/// Objects and variables the changed SimGroups name that are nowhere.
fn logic(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    changed: &Changed,
    issues: &mut Vec<Issue>,
) -> Result<()> {
    let schema = LogicSchema::gf2();
    let mut references: Vec<(&ResourceKey, ObjectRef)> = Vec::new();
    let mut variables: Vec<(&ResourceKey, VariableUse)> = Vec::new();
    let mut objects: HashSet<Guid> = HashSet::new();
    for (key, data, before) in changed.of(TYPE_SIMGROUP) {
        let Ok(now) = SimGroup::parse(data) else {
            continue;
        };
        objects.extend(now.objects.iter().map(|o| o.guid));
        let before = before.and_then(|b| SimGroup::parse(b).ok());
        let had: HashSet<(Guid, String, Guid)> = before
            .iter()
            .flat_map(|g| object_references(schema, g))
            .map(|(o, a, id, _)| (o, a, id))
            .collect();
        references.extend(
            object_references(schema, &now)
                .into_iter()
                .filter(|(o, a, id, _)| !had.contains(&(*o, a.clone(), *id)))
                .map(|r| (key, r)),
        );
        let had: HashSet<(Guid, u16, u32)> = before
            .iter()
            .flat_map(variable_uses)
            .map(|(o, _, a, v, _)| (o, a, v))
            .collect();
        variables.extend(
            variable_uses(&now)
                .into_iter()
                .filter(|(o, _, a, v, _)| !had.contains(&(*o, *a, *v)))
                .map(|u| (key, u)),
        );
    }

    references.retain(|(_, (_, _, id, _))| !objects.contains(id));
    if !references.is_empty() {
        // Which kinds of attributes name missing objects in the game itself.
        let mut game_objects: HashSet<Guid> = HashSet::new();
        let mut game_references: Vec<(Guid, &'static str)> = Vec::new();
        each(game, index, TYPE_SIMGROUP, |_, data| {
            if let Ok(g) = SimGroup::parse(data) {
                game_objects.extend(g.objects.iter().map(|o| o.guid));
                game_references.extend(
                    object_references(schema, &g)
                        .into_iter()
                        .map(|(_, _, id, class)| (id, class)),
                );
            }
        });
        let loose: HashSet<&str> = game_references
            .iter()
            .filter(|(id, _)| !game_objects.contains(id))
            .map(|(_, class)| *class)
            .collect();
        let known_missing: HashSet<Guid> = game_references
            .iter()
            .filter(|(id, _)| !game_objects.contains(id))
            .map(|(id, _)| *id)
            .collect();
        // Told by `validate`: the mod removed the object itself.
        let removed = crate::level::refs::removed_objects(ws);
        for (key, (object, attribute, id, class)) in references {
            if game_objects.contains(&id) || known_missing.contains(&id) || removed.contains(&id) {
                continue;
            }
            let level = match loose.contains(class) {
                true => Level::Warning,
                false => Level::Error,
            };
            issues.push(Issue::new(
                level,
                Code::MissingObject,
                at(key, format!("object {object}")),
                format!("{attribute} names the object {id} ({class}), which is nowhere"),
            ));
        }
    }

    if variables.is_empty() {
        return Ok(());
    }
    // Where each variable is declared, by stream.
    let mut declared: BTreeMap<u32, HashSet<String>> = BTreeMap::new();
    let mut declare = |stream: &str, data: &[u8]| {
        if let Ok(d) = VariableDictionary::parse(data) {
            for v in d.variables {
                declared
                    .entry(v.hash.0)
                    .or_default()
                    .insert(stream.to_owned());
            }
        }
    };
    for e in &index.entries {
        if e.header.type_id == TYPE_VARIABLE_DICTIONARY
            && let Ok(data) = ws.current_data(game, e.stream as usize, e.resource as usize)
        {
            declare(&game.streams()[e.stream as usize].stream_name(), &data);
        }
    }
    for (key, data, before) in changed.of(TYPE_VARIABLE_DICTIONARY) {
        if before.is_none() {
            declare(&key.stream, data);
        }
    }
    let unknown = variables
        .iter()
        .any(|(_, (.., v, _))| !declared.contains_key(v));
    // `FindVariable` of a script makes a variable that is not there.
    let mut by_scripts: HashSet<u32> = HashSet::new();
    if unknown {
        let lua = crate::hash::sdbm(b"lua");
        let mut read = |data: &[u8]| {
            if let Ok(chunk) = Chunk::parse(data) {
                script_strings(&chunk.main, &mut |s| {
                    if let Ok(s) = std::str::from_utf8(s) {
                        by_scripts.insert(string_id(s));
                    }
                });
            }
        };
        for c in ws.changes().filter(|c| c.key.type_id == lua) {
            if let Ok(Some(data)) = ws.data(&c.key) {
                read(&data);
            }
        }
        each(game, index, lua, |_, data| read(data));
    }
    let parents = game.stream_parents().unwrap_or_default();
    let mut checker = ReferenceChecker::new(game)?;
    let mut scopes: HashMap<String, Vec<String>> = HashMap::new();
    for (key, (object, class, attribute, variable, off)) in variables {
        let place = at(key, format!("object {object}"));
        let names = format!("{class} (attribute {attribute}) names the variable {variable:08x}");
        let Some(streams) = declared.get(&variable) else {
            let (level, why) = match (by_scripts.contains(&variable), off) {
                (true, _) => (
                    Level::Warning,
                    "which only a script names: until the script runs the game does not find it",
                ),
                (false, true) => (
                    Level::Error,
                    "which no dictionary of the game or the mod declares",
                ),
                (false, false) => (
                    Level::Warning,
                    "which no dictionary of the game or the mod declares; what the game does \
                     then in this object is not known",
                ),
            };
            issues.push(Issue::new(
                level,
                Code::UndeclaredVariable,
                place,
                format!("{names}, {why}"),
            ));
            continue;
        };
        let scope = scopes.entry(key.stream.clone()).or_insert_with(|| {
            let before = ws.load_scope(&parents, &key.stream);
            let streams: Vec<usize> = before.iter().filter_map(|s| game.find_stream(s)).collect();
            validate::load_scope(game, &mut checker, before, &streams)
        });
        if !scope.iter().any(|s| streams.contains(s)) {
            let mut streams: Vec<&str> = streams.iter().map(String::as_str).collect();
            streams.sort_unstable();
            issues.push(Issue::warning(
                Code::UndeclaredVariable,
                place,
                format!(
                    "{names}, declared in {}: not loaded with this stream",
                    streams.join(", ")
                ),
            ));
        }
    }
    Ok(())
}

/// Sizes the files of the original game never reach.
fn sizes(
    game: &GameInstance,
    ws: &Workspace,
    index: &ResourceIndex,
    issues: &mut Vec<Issue>,
) -> Result<()> {
    for stream in ws.new_streams() {
        let len = stream.rel_path().chars().count();
        if len > path_limit::LONGEST_GAME_STREAM {
            issues.push(Issue::warning(
                Code::LongPath,
                Place::Stream {
                    stream: stream.name.clone(),
                },
                format!(
                    "the path has {len} characters, the longest of the game {}: the game folder \
                     may have at most {} instead of {}",
                    path_limit::LONGEST_GAME_STREAM,
                    (path_limit::BUFFER - 2).saturating_sub(len),
                    path_limit::LONGEST_SAFE_FOLDER,
                ),
            ));
        }
    }
    let mut largest: HashMap<u32, u32> = HashMap::new();
    let mut streams: HashMap<u32, u64> = HashMap::new();
    for e in &index.entries {
        let size = largest.entry(e.header.type_id).or_default();
        *size = (*size).max(e.header.data_size);
        *streams.entry(e.stream).or_default() += u64::from(e.header.data_size);
    }
    let largest_stream = streams.values().copied().max().unwrap_or(0);
    let mut grown: BTreeMap<&str, i64> = BTreeMap::new();
    for c in ws.changes() {
        *grown.entry(&c.key.stream).or_default() += c.payload.size as i64
            - if c.is_added() {
                0
            } else {
                c.original.size as i64
            };
        if c.key.type_id == TYPE_TG4H {
            let Ok(Some(data)) = ws.data(&c.key) else {
                continue;
            };
            for h in crate::resource::tg4::parse_set(&data).unwrap_or_default() {
                if h.width.max(h.height) > LARGEST_GAME_TEXTURE {
                    issues.push(Issue::warning(
                        Code::LargeTexture,
                        super::resource(&c.key),
                        format!("{}: {} × {} pixels", h.name, h.width, h.height),
                    ));
                }
            }
            continue;
        }
        // The data of a texture is told with its header.
        if c.key.type_id == crate::resource::texture::TYPE_TG4D {
            continue;
        }
        if let Some(&max) = largest.get(&c.key.type_id)
            && c.payload.size > u64::from(max)
            && c.payload.size > c.original.size.max(LARGE)
        {
            issues.push(Issue::advice(
                Code::LargeResource,
                super::resource(&c.key),
                format!(
                    "{} bytes; the largest {} of the game has {max}",
                    c.payload.size,
                    c.key.type_name()
                ),
            ));
        }
    }
    for (name, more) in grown.into_iter().filter(|(_, more)| *more > 0) {
        let was = game
            .find_stream(name)
            .and_then(|s| streams.get(&(s as u32)))
            .copied()
            .unwrap_or(0);
        let now = was.saturating_add_signed(more);
        if now > largest_stream.max(LARGE) {
            issues.push(Issue::warning(
                Code::LargeStream,
                Place::Stream {
                    stream: name.to_owned(),
                },
                format!(
                    "{:.1} MB of resources; the largest stream of the game has {:.1}",
                    now as f64 / 1e6,
                    largest_stream as f64 / 1e6
                ),
            ));
        }
    }
    Ok(())
}
