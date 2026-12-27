//! What an update of an installed mod changes, told before the player
//! agrees to it: a mod file against the installed version of the mod.

use std::collections::{BTreeMap, BTreeSet};
use std::path::Path;

use super::native::{self, Consent};
use super::version::parse_version;
use super::{Choice, ModArchive, ModManager, ModManifest};
use crate::Result;
use crate::resource::delta::{Delta, variables};
use crate::workspace::ResourceKey;

/// Which way an update goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Direction {
    Newer,
    Older,
    /// The same version with other contents.
    SameVersion,
    /// The file is what is installed.
    Same,
    /// The versions cannot be compared (free text of old formats).
    Other,
}

/// Executable code in an update.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct CodeChange {
    /// Files of modules that are new, that differ, that are gone.
    pub added: Vec<String>,
    pub changed: Vec<String>,
    pub removed: Vec<String>,
    /// The installed version has no code, this one has: the player is asked
    /// before it is installed.
    pub first: bool,
    /// The player agreed to the code of this mod before. That answer holds
    /// for the update.
    pub agreed: bool,
}

/// An installed mod against a file with another version of it.
#[derive(Debug, Clone, PartialEq, serde::Serialize)]
pub struct Update {
    pub id: String,
    pub name: String,
    pub installed_version: String,
    pub version: String,
    pub direction: Direction,
    /// What the author says is new ([`ModManifest::changes`]).
    pub changes: String,
    /// What the author says about saves ([`ModManifest::saves`]).
    pub saves: String,
    /// Story variables that begin or cease to be kept in saves.
    pub saved_variables: Vec<String>,
    /// Resources only this version has, only the installed one has, those
    /// that differ (their number) and those that are the same.
    pub new_resources: Vec<ResourceKey>,
    pub removed_resources: Vec<ResourceKey>,
    pub changed_resources: usize,
    pub same_resources: usize,
    /// New streams and files of the archives, `+name` and `-name`.
    pub streams: Vec<String>,
    pub files: Vec<String>,
    /// Dependencies that are new, gone or of another version, for people.
    pub depends: Vec<String>,
    pub code: Option<CodeChange>,
    /// The variants the mod would have after the update, and what of the
    /// choice cannot be kept.
    pub choice: Choice,
    pub variants: Vec<String>,
}

impl Update {
    /// Whether anything of the mod changes.
    pub fn is_change(&self) -> bool {
        self.direction != Direction::Same
    }

    /// For people, line by line.
    pub fn describe(&self) -> Vec<String> {
        let mut out = vec![match self.direction {
            Direction::Newer => format!(
                "update of {} from {} to {}",
                self.name, self.installed_version, self.version
            ),
            Direction::Older => format!(
                "{} {} is OLDER than the installed {}",
                self.name, self.version, self.installed_version
            ),
            Direction::SameVersion => format!(
                "{} {} is installed already with other contents",
                self.name, self.version
            ),
            Direction::Same => {
                return vec![format!(
                    "{} {} is installed already",
                    self.name, self.version
                )];
            }
            Direction::Other => format!(
                "{}: version {} instead of {}",
                self.name, self.version, self.installed_version
            ),
        }];
        if !self.changes.is_empty() {
            out.push("what is new, in the words of the author:".into());
            out.extend(self.changes.lines().map(|l| format!("  {l}")));
        }
        out.push(format!(
            "resources: {} new, {} no longer changed, {} changed, {} as before",
            self.new_resources.len(),
            self.removed_resources.len(),
            self.changed_resources,
            self.same_resources
        ));
        for (what, list) in [
            ("streams", &self.streams),
            ("files", &self.files),
            ("needs", &self.depends),
            ("variants", &self.variants),
        ] {
            if !list.is_empty() {
                out.push(format!("{what}: {}", super::list_some(list)));
            }
        }
        if let Some(code) = &self.code {
            let mut parts = Vec::new();
            for (what, list) in [
                ("new", &code.added),
                ("changed", &code.changed),
                ("gone", &code.removed),
            ] {
                if !list.is_empty() {
                    parts.push(format!("{what} {}", list.join(", ")));
                }
            }
            if !parts.is_empty() {
                out.push(format!("EXECUTABLE CODE: {}", parts.join("; ")));
            }
            if code.first {
                out.push(
                    "the installed version has no code: you are asked before it is installed"
                        .into(),
                );
            } else if code.agreed && !parts.is_empty() {
                out.push("you agreed to the code of this mod before; that holds".into());
            }
        }
        if !self.saves.is_empty() {
            out.push(format!("saves: {}", self.saves));
        }
        if !self.saved_variables.is_empty() {
            out.push(format!(
                "variables kept in saves: {}",
                super::list_some(&self.saved_variables)
            ));
        }
        out
    }
}

/// The payloads of each resource of a mod with its chosen variants.
fn contents(m: &ModManifest) -> BTreeMap<&ResourceKey, Vec<(&str, bool)>> {
    let mut out: BTreeMap<_, Vec<_>> = BTreeMap::new();
    for r in &m.resources {
        out.entry(&r.key)
            .or_default()
            .push((r.payload.sha256.as_str(), r.removed));
    }
    out
}

/// `+` what is only in `new`, `-` what is only in `old`.
fn plus_minus<T: Ord + ToString>(old: BTreeSet<T>, new: BTreeSet<T>) -> Vec<String> {
    let added = new.difference(&old).map(|n| format!("+{}", n.to_string()));
    let gone = old.difference(&new).map(|n| format!("-{}", n.to_string()));
    added.chain(gone).collect()
}

/// The variables a mod adds that are kept in saves, by the deltas it has.
fn saved_variables(
    m: &ModManifest,
    mut payload: impl FnMut(&crate::workspace::Blob) -> Result<Vec<u8>>,
) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for r in m.deltas() {
        if r.key.type_id != crate::resource::logic::TYPE_VARIABLE_DICTIONARY {
            continue;
        }
        let Some(Delta::Variables(delta)) =
            payload(&r.payload).ok().and_then(|d| Delta::parse(&d).ok())
        else {
            continue;
        };
        for op in delta.ops {
            // Bit 0 of the kind puts a variable into saves.
            let (name, kind) = match op {
                variables::Op::Add { name, kind, .. } => (name, kind),
                variables::Op::Set {
                    name,
                    field: variables::Field::Kind,
                    value,
                    ..
                } => (name, value),
                _ => continue,
            };
            if kind & 1 != 0 {
                out.insert(name);
            }
        }
    }
    out
}

impl ModManager {
    /// What installing the mod file `path` would change of the installed
    /// mod of the same id; `None` when no such mod is installed, and for a
    /// patch of the old toolkit. Nothing is changed.
    pub fn review_update(&self, path: &Path) -> Result<Option<Update>> {
        if super::vpat::is_vpat_file(path) {
            return Ok(None);
        }
        let mut archive = ModArchive::open(path)?;
        let new = archive.manifest().for_data(&self.root)?;
        let Some(m) = self.get(&new.id).filter(|m| m.problem.is_none()) else {
            return Ok(None);
        };
        let old = m.package();
        let (choice, mut variants) = new.settle_choice(&m.choice);
        for group in &new.variants {
            if old.variant_group(&group.id).is_none() {
                variants.push(format!("new to choose: {}", group.name));
            }
        }
        let is = new.chosen(&choice);
        let was = &m.manifest;
        let (before, after) = (contents(was), contents(&is));
        let only = |a: &BTreeMap<&ResourceKey, _>, b: &BTreeMap<&ResourceKey, _>| {
            let keys = a.keys().filter(|k| !b.contains_key(*k));
            keys.map(|k| (*k).clone()).collect::<Vec<_>>()
        };
        let common = after.iter().filter(|(k, _)| before.contains_key(*k));
        let (same, changed): (Vec<_>, Vec<_>) = common.partition(|(k, v)| before[*k] == **v);
        let store = m.store();
        let saved = plus_minus(
            saved_variables(was, |blob| store.get(blob)),
            saved_variables(&is, |blob| archive.read_payload(blob)),
        );
        let depends = |m: &ModManifest| -> BTreeSet<String> {
            let list = m.depends.iter();
            list.map(|(id, v)| format!("{id} {v}")).collect()
        };
        let modules = |m: &ModManifest| -> BTreeMap<String, String> {
            let modules = m.native.iter().flat_map(|n| &n.modules);
            modules
                .map(|m| (m.file.clone(), m.payload.sha256.clone()))
                .collect()
        };
        let code = (old.native.is_some() || new.native.is_some()).then(|| {
            let (was, is) = (modules(old), modules(&new));
            CodeChange {
                added: is
                    .keys()
                    .filter(|f| !was.contains_key(*f))
                    .cloned()
                    .collect(),
                changed: is
                    .iter()
                    .filter(|(f, sha)| was.get(*f).is_some_and(|w| w != *sha))
                    .map(|(f, _)| f.clone())
                    .collect(),
                removed: was
                    .keys()
                    .filter(|f| !is.contains_key(*f))
                    .cloned()
                    .collect(),
                first: old.native.is_none(),
                agreed: old.native.is_some()
                    && native::consent(self, &new.id).is_ok_and(|c| c == Consent::Code),
            }
        });
        let direction = if old.sha256() == new.sha256() {
            Direction::Same
        } else if old.version == new.version {
            Direction::SameVersion
        } else {
            match (parse_version(&old.version), parse_version(&new.version)) {
                (Ok(a), Ok(b)) if b > a => Direction::Newer,
                (Ok(a), Ok(b)) if b < a => Direction::Older,
                _ => Direction::Other,
            }
        };
        let names = |m: &ModManifest| m.streams.iter().map(|s| s.name.clone()).collect();
        let files = |m: &ModManifest| m.files.iter().map(|f| f.key.to_string()).collect();
        Ok(Some(Update {
            id: new.id.clone(),
            name: new.name.clone(),
            installed_version: old.version.clone(),
            version: new.version.clone(),
            direction,
            changes: new.changes.clone(),
            saves: new.saves.clone(),
            saved_variables: saved,
            new_resources: only(&after, &before),
            removed_resources: only(&before, &after),
            changed_resources: changed.len(),
            same_resources: same.len(),
            streams: plus_minus(names(was), names(&is)),
            files: plus_minus(files(was), files(&is)),
            depends: plus_minus(depends(old), depends(&new)),
            code,
            choice,
            variants,
        }))
    }
}

#[cfg(test)]
mod tests;
