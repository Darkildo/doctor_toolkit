//! Story variables the changed SimGroups name that the game will not find:
//! no variable dictionary has them, or none that is loaded with the stream.
//! The game switches some objects off for it, without a word.
//!
//! [`findings`] is a part of [`super::validate`]; [`of_last_edit`] is what
//! an editor says right after it recorded an edit.

use std::collections::{BTreeMap, HashMap, HashSet};

use super::{Check, Finding};
use crate::Result;
use crate::create::{ReferenceChecker, TYPE_SIMGROUP};
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::string_id;
use crate::resource::logic::TYPE_VARIABLE_DICTIONARY;
use crate::resource::lua::{Chunk, Constant, Proto, TYPE_LUA};
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::resource::variabledictionary::VariableDictionary;
use crate::workspace::{ResourceKey, Workspace};

/// Objects that name a variable by its hash: class, attributes, whether the
/// game switches the object off when the variable is not found (VariableSwitch
/// and VariableWatcher: exe `0x004420F0`, `0x004088C0`).
const USERS: [(u32, &str, std::ops::RangeInclusive<u16>, bool); 4] = [
    (0x5555_e170, "VariableSwitch", 1..=1, true),
    (0x2915_5ec0, "VariableWatcher", 4..=4, true),
    (0x5ee8_ce40, "VariableOperator", 2..=2, false),
    (0xc7be_cb2f, "VariableCombiner", 4..=11, false),
];

/// One attribute that names a variable.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Use {
    object: Guid,
    class: &'static str,
    attribute: u16,
    variable: u32,
    /// The game switches the object off without the variable.
    off: bool,
}

fn uses(group: &SimGroup) -> Vec<Use> {
    let mut out = Vec::new();
    for o in &group.objects {
        for (class, name, attributes, off) in &USERS {
            for attribute in attributes.clone() {
                if let Some(Value::Hash(hash)) = group.attr(o, *class, attribute)
                    && hash.0 != 0
                {
                    out.push(Use {
                        object: o.guid,
                        class: name,
                        attribute,
                        variable: hash.0,
                        off: *off,
                    });
                }
            }
        }
    }
    out
}

/// The uses the edit of `key` adds.
fn new_uses(ws: &Workspace, key: &ResourceKey) -> Vec<Use> {
    let group = |data: Option<Vec<u8>>| data.and_then(|d| SimGroup::parse(&d).ok());
    let Some(now) = group(ws.data(key).ok().flatten()) else {
        return Vec::new();
    };
    // A copy of a game object names what the game names.
    let had = group(ws.original_data(key).ok().flatten())
        .map(|g| uses(&g))
        .unwrap_or_default();
    let mut out = uses(&now);
    out.retain(|u| !had.contains(u));
    out
}

/// The streams each variable is declared in.
fn declarations(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
) -> BTreeMap<u32, HashSet<String>> {
    let mut out: BTreeMap<u32, HashSet<String>> = BTreeMap::new();
    let mut declare = |stream: &str, data: &[u8]| {
        for v in VariableDictionary::parse(data)
            .map(|d| d.variables)
            .unwrap_or_default()
        {
            out.entry(v.hash.0).or_default().insert(stream.to_owned());
        }
    };
    for e in &index.entries {
        if e.header.type_id == TYPE_VARIABLE_DICTIONARY
            && let Ok(data) = ws.current_data(game, e.stream as usize, e.resource as usize)
        {
            declare(&game.streams()[e.stream as usize].stream_name(), &data);
        }
    }
    for change in ws.changes() {
        if change.key.type_id == TYPE_VARIABLE_DICTIONARY
            && change.is_added()
            && let Ok(Some(data)) = ws.data(&change.key)
        {
            declare(&change.key.stream, &data);
        }
    }
    out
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

/// The hashes of every string of the scripts: `FindVariable` of a script
/// makes a variable that is not there.
fn named_by_scripts(game: &GameInstance, index: &ResourceIndex, ws: &Workspace) -> HashSet<u32> {
    let mut out = HashSet::new();
    let mut read = |data: &[u8]| {
        if let Ok(chunk) = Chunk::parse(data) {
            script_strings(&chunk.main, &mut |s| {
                if let Ok(s) = std::str::from_utf8(s) {
                    out.insert(string_id(s));
                }
            });
        }
    };
    for c in ws.changes().filter(|c| c.key.type_id == TYPE_LUA) {
        if let Ok(Some(data)) = ws.data(&c.key) {
            read(&data);
        }
    }
    let mut open: Option<(u32, crate::game::StreamFile)> = None;
    for e in (index.entries.iter()).filter(|e| e.header.type_id == TYPE_LUA) {
        if open.as_ref().is_none_or(|(s, _)| *s != e.stream) {
            let file = game.open_stream(e.stream as usize).ok();
            open = file.map(|file| (e.stream, file));
        }
        if let Some((_, file)) = &open
            && let Ok(data) = file.resource_data(e.resource as usize)
        {
            read(&data);
        }
    }
    out
}

/// What the changed SimGroups for which `wanted` holds name in vain, each
/// with whether it is an error: the game switches the object off.
pub(super) fn findings(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    wanted: impl Fn(&ResourceKey) -> bool,
) -> Result<Vec<(bool, Finding)>> {
    let mut used: Vec<(&ResourceKey, Use)> = Vec::new();
    for change in ws.changes() {
        if change.key.type_id == TYPE_SIMGROUP && !change.removed && wanted(&change.key) {
            let uses = new_uses(ws, &change.key);
            used.extend(uses.into_iter().map(|u| (&change.key, u)));
        }
    }
    check(game, index, ws, used)
}

/// The findings of the uses `used`.
fn check(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    used: Vec<(&ResourceKey, Use)>,
) -> Result<Vec<(bool, Finding)>> {
    if used.is_empty() {
        return Ok(Vec::new());
    }
    let declared = declarations(game, index, ws);
    let by_scripts = match used.iter().all(|(_, u)| declared.contains_key(&u.variable)) {
        true => HashSet::new(),
        false => named_by_scripts(game, index, ws),
    };
    let parents = game.stream_parents().unwrap_or_default();
    let mut checker = ReferenceChecker::new(game)?;
    let mut scopes: HashMap<&str, Vec<String>> = HashMap::new();
    let mut out = Vec::new();
    for (key, u) in used {
        let names = format!(
            "object {}: {} (attribute {}) names the variable {:08x}",
            u.object, u.class, u.attribute, u.variable
        );
        let mut tell = |error: bool, why: &str| {
            let finding = Finding::key(key, format!("{names}, {why}"));
            out.push((error, finding.from(Check::Variables)));
        };
        let Some(streams) = declared.get(&u.variable) else {
            match (by_scripts.contains(&u.variable), u.off) {
                (true, _) => tell(
                    false,
                    "which only a script names: until the script runs the game does not find it",
                ),
                (false, true) => tell(
                    true,
                    "which no dictionary of the game or the mod declares: the game switches the \
                     object off",
                ),
                (false, false) => tell(
                    false,
                    "which no dictionary of the game or the mod declares; what the game does \
                     then in this object is not known",
                ),
            }
            continue;
        };
        let scope = scopes.entry(&key.stream).or_insert_with(|| {
            let before = ws.load_scope(&parents, &key.stream);
            let streams: Vec<usize> = before.iter().filter_map(|s| game.find_stream(s)).collect();
            super::load_scope(game, &mut checker, before, &streams)
        });
        if !scope.iter().any(|s| streams.contains(s)) {
            let mut streams: Vec<&str> = streams.iter().map(String::as_str).collect();
            streams.sort_unstable();
            tell(
                false,
                &format!(
                    "declared in {}: not loaded with this stream",
                    streams.join(", ")
                ),
            );
        }
    }
    Ok(out)
}

/// What the last edit recorded in `ws` names in vain, for an editor to say
/// at once: only what that edit added. Cheap when it names no variable.
pub fn of_last_edit(game: &GameInstance, ws: &Workspace) -> Result<Vec<String>> {
    let Some(operation) = ws.head().checked_sub(1).map(|i| &ws.operations()[i]) else {
        return Ok(Vec::new());
    };
    let mut added: Vec<(&ResourceKey, Vec<Use>)> = Vec::new();
    for edit in &operation.edits {
        if edit.key.type_id != TYPE_SIMGROUP || edit.after.is_none() {
            continue;
        }
        let mut now = new_uses(ws, &edit.key);
        let before = (edit.before.as_ref())
            .and_then(|b| ws.store().get(&b.payload).ok())
            .and_then(|d| SimGroup::parse(&d).ok());
        if let Some(before) = before {
            let had = uses(&before);
            now.retain(|u| !had.contains(u));
        }
        if !now.is_empty() {
            added.push((&edit.key, now));
        }
    }
    if added.is_empty() {
        return Ok(Vec::new());
    }
    let (index, _) = game.build_index(|_| {});
    let used = added
        .into_iter()
        .flat_map(|(key, uses)| uses.into_iter().map(move |u| (key, u)))
        .collect();
    let found = check(game, &index, ws, used)?;
    Ok(found.into_iter().map(|(_, f)| f.what).collect())
}

#[cfg(test)]
mod tests;
