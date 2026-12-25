//! The list of everything the toolkit has in the files of a game
//! (`_doctor_toolkit/writers.json`, next to `game.lock`).
//!
//! Each owner — the mod manager, the game's own workspace, a workspace in any
//! other folder (`--dir`) — keeps the record of what it wrote
//! (`applied.json`, [`Deployment`]) with itself. The game folder has to know
//! them all: which files are not the originals, who holds them, and how to
//! put them back when the folder of the owner was moved or deleted. So every
//! write ([`crate::game::GameWrite`]) keeps here, in the same operation,
//!
//! - each file as it was written, and by whom ([`Ledger::files`]): what is
//!   neither this nor the backup was changed by somebody else;
//! - a copy of the record of each owner that has something in the game
//!   ([`Ledger::writers`]).
//!
//! The record next to the owner counts while it is there: versions up to
//! 1.4.2 write only that. The copy counts when it is gone ([`owners`]). The
//! mod manager and the game's own workspace are looked at even when they are
//! not in the list, which is how installations of those versions are taken
//! over; a workspace in another folder gets into it with its next write.
//!
//! Read without the lock, the list is only good for telling a person; what
//! decides about a write is read under [`super::GameLock`].

use std::collections::BTreeMap;
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use super::deploy::same_place;
use super::{APPLIED_FILE, Deployment, FileStamp, Workspace};
use crate::game::GameInstance;
use crate::{Error, Result};

/// The list, relative to the game directory.
pub const LEDGER_FILE: &str = "_doctor_toolkit/writers.json";

const FORMAT: &str = "doctor_toolkit writers";
const VERSION: u32 = 1;

/// The list of written files; see the module description.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ledger {
    format: String,
    version: u32,
    /// The files as the toolkit wrote them, by relative path. The game's own
    /// archives under an overlay only have other names: the record of the
    /// owner says which.
    #[serde(default)]
    pub files: BTreeMap<String, LedgerFile>,
    /// The owners that have something in the game.
    #[serde(default)]
    pub writers: Vec<Writer>,
}

/// A file the toolkit wrote.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct LedgerFile {
    pub written: FileStamp,
    /// Who: `mods`, `workspace`, `direct` (a command that writes a file
    /// itself), `old toolkit`.
    pub by: String,
}

/// What kind of owner it is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum WriterKind {
    Mods,
    Workspace,
}

/// Which owner it is.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct WriterId {
    pub kind: WriterKind,
    /// Its folder: relative to the game directory when it is in it, so that
    /// the game can be moved.
    pub dir: PathBuf,
    /// The identity of a workspace ([`crate::identity`]): it stays when the
    /// folder is moved.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub identity: Option<String>,
}

/// An owner and what it had in the game after its last write.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Writer {
    pub id: WriterId,
    /// A copy of its `applied.json`.
    pub record: Deployment,
}

impl Default for Ledger {
    fn default() -> Self {
        Self {
            format: FORMAT.to_owned(),
            version: VERSION,
            files: BTreeMap::new(),
            writers: Vec::new(),
        }
    }
}

impl WriterId {
    /// The owner whose record is `record_path`.
    pub(crate) fn of_record(root: &Path, record_path: &Path) -> Self {
        let dir = record_path.parent().unwrap_or(Path::new("."));
        if same_place(record_path, &crate::mods::manager::applied_path(root)) {
            return Self::new(root, WriterKind::Mods, dir);
        }
        Self::new(root, WriterKind::Workspace, dir)
    }

    fn new(root: &Path, kind: WriterKind, dir: &Path) -> Self {
        let real = |path: &Path| fs::canonicalize(path).unwrap_or_else(|_| path.to_owned());
        // A workspace that is not written yet has no folder: its name counts.
        let full = match (fs::canonicalize(dir), dir.parent(), dir.file_name()) {
            (Ok(full), _, _) => full,
            (Err(_), Some(parent), Some(name)) => real(parent).join(name),
            _ => std::path::absolute(dir).unwrap_or_else(|_| dir.to_owned()),
        };
        let inside = dir
            .strip_prefix(root)
            .or_else(|_| full.strip_prefix(real(root)));
        Self {
            kind,
            dir: inside.map_or(full.clone(), Path::to_path_buf),
            identity: match kind {
                WriterKind::Workspace => crate::identity::read_from(dir),
                WriterKind::Mods => None,
            },
        }
    }

    /// Whether `self`, an owner now, is the one `other` of the list.
    fn is(&self, other: &Self) -> bool {
        self.kind == other.kind
            && match (&self.identity, &other.identity) {
                (Some(a), Some(b)) => a == b,
                _ => self.dir == other.dir,
            }
    }

    /// The owner for a message.
    pub fn describe(&self) -> String {
        match self.kind {
            WriterKind::Mods => "the mod manager".to_owned(),
            WriterKind::Workspace if self.dir == Path::new(super::DEFAULT_DIR) => {
                "the editor's workspace".to_owned()
            }
            WriterKind::Workspace => format!(
                "the workspace in {}",
                crate::project::paths::plain_path(self.dir.clone()).display()
            ),
        }
    }
}

impl Ledger {
    pub(crate) fn path(root: &Path) -> PathBuf {
        root.join(LEDGER_FILE)
    }

    /// Reads the list of the game in `root`; without one it is empty.
    pub fn load(root: &Path) -> Result<Self> {
        let path = Self::path(root);
        let text = match fs::read(&path) {
            Ok(text) => text,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Self::default()),
            Err(e) => return Err(Error::io(&path, e)),
        };
        #[derive(Deserialize)]
        struct Head {
            version: u32,
        }
        if serde_json::from_slice::<Head>(&text).is_ok_and(|h| h.version > VERSION) {
            return Err(Error::mod_error(format!(
                "{} was written by a newer version of the program: use that version to write \
                 into this game",
                path.display()
            )));
        }
        serde_json::from_slice::<Self>(&text)
            .map_err(|e| e.to_string())
            .and_then(|ledger| match ledger.format == FORMAT {
                true => Ok(ledger),
                false => Err("it is not a list of writers".to_owned()),
            })
            .map_err(|e| {
                Error::InvalidArgument(format!(
                    "{}, the list of what is written into the game, is damaged: {e}. Restore \
                     originals puts the game right and starts a new list",
                    path.display()
                ))
            })
    }

    /// The list of the game in `root` for a copy of it: a restore in the
    /// copy knows every owner and writes to none outside it. A workspace in
    /// another folder has its record in the list only; what the records
    /// beside the game's own owners say goes with their files. `None`: there
    /// is no list, or it is damaged.
    pub(crate) fn for_copy(root: &Path) -> Result<Option<Vec<u8>>> {
        let mut list = match Self::load(root) {
            Ok(list) => list,
            Err(Error::InvalidArgument(_)) => return Ok(None),
            Err(error) => return Err(error),
        };
        if !Self::path(root).is_file() {
            return Ok(None);
        }
        list.writers.clear();
        let own = [crate::mods::mods_dir(root), Workspace::default_dir(root)];
        let own = own.map(|dir| dir.join(APPLIED_FILE));
        for (number, owner) in owners(root, &mut Vec::new()).into_iter().enumerate() {
            let is_own = owner
                .path
                .as_ref()
                .is_some_and(|path| own.iter().any(|own| same_place(path, own)));
            if !is_own {
                list.writers.push(Writer {
                    id: WriterId {
                        kind: owner.id.kind,
                        dir: PathBuf::from(format!("_doctor_toolkit/elsewhere/{number}")),
                        identity: None,
                    },
                    record: owner.record,
                });
            }
        }
        list.contents(true)
    }

    /// Whether the list on disk cannot be read as one of this version or an
    /// older one, though it is not from a newer one.
    pub(crate) fn is_damaged(root: &Path) -> bool {
        matches!(Self::load(root), Err(Error::InvalidArgument(_)))
    }

    /// The contents of the file. An empty list has none, unless there are
    /// backups (`backups`): then it says that what differs from them was not
    /// written by the toolkit.
    pub(crate) fn contents(&self, backups: bool) -> Result<Option<Vec<u8>>> {
        if self.files.is_empty() && self.writers.is_empty() && !backups {
            return Ok(None);
        }
        super::json_text(Path::new(LEDGER_FILE), self).map(Some)
    }

    /// Notes what the owner `id` has in the game now.
    pub(crate) fn set_writer(&mut self, root: &Path, id: &WriterId, record: &Deployment) {
        // An owner that moved is the same one; so is one listed before its
        // folder had an identity.
        self.writers.retain(|w| !id.is(&w.id));
        if *record != Deployment::default() {
            self.writers.push(Writer {
                id: id.clone(),
                record: record.clone(),
            });
            self.writers.sort_by_key(|writer| root.join(&writer.id.dir));
        }
    }
}

/// An owner of files of the game, with what it has in them.
#[derive(Debug, Clone)]
pub struct OwnerRecord {
    pub id: WriterId,
    pub record: Deployment,
    /// Its `applied.json`; `None` when its folder is gone, or is another
    /// workspace now, and the record comes from the list.
    pub path: Option<PathBuf>,
}

/// Every owner that has, or had, something in the files of the game in
/// `root`: the mod manager, the game's own workspace and those of the list.
/// Records that cannot be read are told in `problems`; the copy in the list
/// is taken for them when there is one.
pub fn owners(root: &Path, problems: &mut Vec<String>) -> Vec<OwnerRecord> {
    let ledger = Ledger::load(root).unwrap_or_else(|error| {
        problems.push(error.to_string());
        Ledger::default()
    });
    let own = [
        WriterId::new(root, WriterKind::Mods, &crate::mods::mods_dir(root)),
        WriterId::new(root, WriterKind::Workspace, &Workspace::default_dir(root)),
    ];
    let mut out: Vec<OwnerRecord> = Vec::new();
    for id in own {
        let path = root.join(&id.dir).join(APPLIED_FILE);
        if path.is_file() {
            match Deployment::load(&path) {
                Ok(record) => out.push(OwnerRecord {
                    id,
                    record,
                    path: Some(path),
                }),
                Err(error) => problems.push(error.to_string()),
            }
        }
    }
    for writer in ledger.writers {
        // The record next to the owner is the newer one, if it is this owner.
        if out.iter().any(|o| o.id.is(&writer.id)) {
            continue;
        }
        let dir = root.join(&writer.id.dir);
        let path = dir.join(APPLIED_FILE);
        let there = path.is_file() && WriterId::new(root, writer.id.kind, &dir).is(&writer.id);
        let (record, path) = match there.then(|| Deployment::load(&path)) {
            Some(Ok(record)) => (record, Some(path)),
            Some(Err(error)) => {
                let told = error.to_string();
                if !problems.contains(&told) {
                    problems.push(told);
                }
                (writer.record, Some(path))
            }
            None => (writer.record, None),
        };
        out.push(OwnerRecord {
            id: writer.id,
            record,
            path,
        });
    }
    out
}

/// The owners other than the one with the record `me` that have changes in
/// the game right now, with the streams and files.
pub(crate) fn others_holding(
    game: &GameInstance,
    me: &Path,
) -> Result<Vec<(WriterId, Vec<String>)>> {
    let root = game.root();
    let me = WriterId::of_record(root, me);
    let mut problems = Vec::new();
    let owners = owners(root, &mut problems);
    if let Some(problem) = problems.into_iter().next() {
        // Who holds the files is not known: nothing is written over them.
        return Err(Error::InvalidArgument(problem));
    }
    let mut out = Vec::new();
    for owner in owners {
        if !me.is(&owner.id) {
            let held = owner.record.held_streams(game)?;
            if !held.is_empty() {
                out.push((owner.id, held));
            }
        }
    }
    Ok(out)
}
