//! What tells the new objects and resources of one workspace or project
//! from those of another.
//!
//! The GUID of a new object and the id of a cloned resource are derived from
//! a text that says where they were made (`<stream>#<group>/new81`). Two
//! authors who start from the same game make the same text, so without
//! anything of their own their mods would give different objects one GUID,
//! and such mods do not merge. [`seed`] puts the identity of the workspace
//! in front of the text:
//!
//! - of the workspace of a project, the id of its mod: the same project
//!   gives the same GUIDs wherever it is built;
//! - of any other workspace, a random number kept in the file
//!   [`IDENTITY_FILE`] of its folder. A workspace made before the file
//!   existed gets one with its first new object.
//!
//! What a workspace already holds is never renamed: the identity is only
//! read when something new is made. A new GUID must not repeat inside the
//! workspace either: [`object_guids`] lists the objects of every SimGroup it
//! changes, also those of an edit that is not in the game files yet.

use std::collections::{HashMap, HashSet};
use std::hash::{BuildHasher, Hasher};
use std::path::{Path, PathBuf};
use std::sync::{Arc, LazyLock, Mutex};

use crate::create::TYPE_SIMGROUP;
use crate::project::config::ProjectConfig;
use crate::resource::simgroup::{Guid, SimGroup};
use crate::workspace::Workspace;

/// The file of a workspace folder that holds its identity.
pub const IDENTITY_FILE: &str = "identity";

/// Identities of workspaces that are not on disk yet: a command that records
/// nothing must leave no folder behind, so the file is written after the
/// first operation ([`keep`]).
static PENDING: LazyLock<Mutex<HashMap<PathBuf, String>>> = LazyLock::new(Default::default);

fn locked<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|e| e.into_inner())
}

/// 128 random bits as text, from the keys the standard library gives every
/// hash map (the random numbers of the system), the time and the process.
fn random() -> String {
    let word = || {
        let mut hasher = std::collections::hash_map::RandomState::new().build_hasher();
        hasher.write_u32(std::process::id());
        hasher.write_u128(
            std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_nanos()),
        );
        hasher.finish()
    };
    format!("{:016x}{:016x}", word(), word())
}

fn read(path: &Path) -> Option<String> {
    let text = std::fs::read_to_string(path).ok()?;
    let text = text.trim();
    let valid = (8..=64).contains(&text.len()) && text.bytes().all(|b| b.is_ascii_hexdigit());
    valid.then(|| text.to_owned())
}

/// The identity kept in the workspace folder `dir`, if there is one.
pub(crate) fn read_from(dir: &Path) -> Option<String> {
    read(&dir.join(IDENTITY_FILE))
}

/// The identity of `ws` (see the module documentation).
pub fn of(ws: &Workspace) -> String {
    if let Some(root) = crate::project::project_of_workspace(ws.dir())
        && let Ok(config) = ProjectConfig::read(&root)
    {
        return format!("project:{}", config.project.id);
    }
    let path = ws.dir().join(IDENTITY_FILE);
    let id = match read(&path) {
        Some(id) => id,
        None => locked(&PENDING)
            .entry(ws.dir().to_owned())
            .or_insert_with(random)
            .clone(),
    };
    keep(ws);
    id
}

/// Writes the identity of a workspace that is now on disk. A folder that
/// cannot be written keeps the identity for this process only: GUIDs still
/// differ from those of other workspaces.
pub fn keep(ws: &Workspace) {
    if !ws.is_saved() {
        return;
    }
    let mut pending = locked(&PENDING);
    if let Some(id) = pending.get(ws.dir()) {
        let path = ws.dir().join(IDENTITY_FILE);
        if read(&path).is_some() || crate::atomic::write(&path, id.as_bytes()).is_ok() {
            pending.remove(ws.dir());
        }
    }
}

/// The text new GUIDs and ids of `ws` are derived from: `what` with the
/// identity of the workspace.
pub fn seed(ws: &Workspace, what: &str) -> String {
    format!("{}/{what}", of(ws))
}

/// GUIDs of SimGroups by the SHA-256 of their data.
type Known = HashMap<String, Arc<HashSet<Guid>>>;
static KNOWN: LazyLock<Mutex<Known>> = LazyLock::new(Default::default);
/// SimGroups [`KNOWN`] remembers before it starts again.
const KNOWN_LIMIT: usize = 512;

/// The GUIDs of the objects of every SimGroup `ws` changes or adds.
pub fn object_guids(ws: &Workspace) -> Vec<Arc<HashSet<Guid>>> {
    let mut out = Vec::new();
    for change in ws.changes().filter(|c| c.key.type_id == TYPE_SIMGROUP) {
        let sha = &change.payload.sha256;
        if let Some(known) = locked(&KNOWN).get(sha) {
            out.push(known.clone());
            continue;
        }
        // A SimGroup that does not read is reported where it is used.
        let Ok(data) = ws.store().get(&change.payload) else {
            continue;
        };
        let Ok(group) = SimGroup::parse(&data) else {
            continue;
        };
        let guids: Arc<HashSet<Guid>> = Arc::new(group.objects.iter().map(|o| o.guid).collect());
        let mut known = locked(&KNOWN);
        if known.len() >= KNOWN_LIMIT {
            known.clear();
        }
        known.insert(sha.clone(), guids.clone());
        out.push(guids);
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::game::GameInstance;
    use crate::testing as mini;

    #[test]
    fn a_workspace_keeps_its_identity_and_a_project_uses_its_id() {
        let dir = tempfile::tempdir().unwrap();
        mini::write_game(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let at = |name: &str| dir.path().join(name);

        // Not on disk yet: the identity is stable and leaves no folder.
        let ws = Workspace::for_game(&game, Some(&at("a"))).unwrap();
        let first = of(&ws);
        assert_eq!(of(&ws), first);
        assert!(!at("a").exists());

        // On disk: kept in the folder, another workspace has its own.
        let ws = Workspace::create(at("b"), &game).unwrap();
        let second = of(&ws);
        assert_ne!(first, second);
        assert_eq!(read(&at("b").join(IDENTITY_FILE)), Some(second.clone()));
        assert_eq!(of(&Workspace::open(at("b")).unwrap()), second);

        // Two builds of one project agree, two projects do not.
        let project = |folder: &str, id: &str| {
            let new = crate::project::NewDocument {
                name: id.into(),
                id: Some(id.into()),
                author: String::new(),
            };
            let project = crate::project::create_document(&game, &at(folder), &new).unwrap();
            of(&project.workspace(&game).unwrap())
        };
        assert_eq!(project("p1", "my-mod"), project("p2", "my-mod"));
        assert_ne!(project("p3", "my-mod"), project("p4", "your-mod"));
    }
}
