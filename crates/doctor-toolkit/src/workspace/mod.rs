//! The workspace: edits kept on disk with their history, applied to the game
//! on demand.
//!
//! Edits are not written into the game files directly. Each edit replaces the
//! data of one resource, identified by a [`ResourceKey`]; the new data is
//! stored in the workspace directory together with the original data and a
//! log of operations. The log gives undo and redo; the stored originals give a
//! diff without the game. [`Workspace::apply`] writes the edits into the game,
//! one rewrite per stream; [`Workspace::unapply`] puts the original files back.
//! Writing straight into the game ("direct mode") is recording an edit and
//! applying its stream at once.
//!
//! # Layout
//!
//! ```text
//! <game>/_doctor_toolkit/workspace/      default location, any directory works
//! ├── manifest.json     format, version, game fingerprint, current changes
//! ├── log.json          operations with their before/after state, undo position
//! ├── applied.json      what has been written into the game files
//! ├── payloads/ab/ab12…  resource data, named by SHA-256
//! └── staged/           new streams as files for readers ([`stage`]); a cache
//! ```
//!
//! `manifest.json` alone describes the result of the edits: which resources
//! are replaced and by which payload. A mod is that manifest plus the payload
//! files it names. See `docs/workspace.md` for the formats.
//!
//! Every file is replaced atomically. The manifest records the sequence
//! number of the last operation in effect, so a crash between writing the log
//! and the manifest is repaired when the workspace is opened again. An
//! operation that cannot be saved is not made: the workspace in memory goes
//! back to what is on disk. Payloads are deleted only after the log and the
//! manifest that no longer name them are written.

mod archives;
pub mod assets;
pub mod deploy;
pub mod diff;
pub mod files;
pub mod key;
pub mod ledger;
pub mod lock;
mod matching;
pub mod originals;
pub mod rebase;
pub mod remove;
pub mod restore;
pub mod sources;
pub mod stage;
pub mod state;
pub mod store;

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::container::ustream::{ResourceHeader, Storage, StreamLayout};
use crate::game::{GameFile, GameInstance, StreamFile};
use crate::resource::lh2::StringTable;
use crate::resource::picture::Purpose;
use crate::resource::texture::{self, Texture, TexturePair};
use crate::{Error, Result};

pub use assets::EditedAssets;
pub use deploy::{AppliedStream, DeployStatus, Deployment, Recipe, SyncProgress};
pub use diff::{
    ApxDiff, BlockChange, ByteDiff, LogicDiff, SemanticDiff, StringChange, StringTableDiff,
    TextureDiff, ValueChange,
};
pub use files::{FileChange, FileEdit, FileKey, FileSet};
pub use key::ResourceKey;
pub use lock::{GameLock, LockHolder, WorkspaceLock};
pub use matching::Reverted;
pub(crate) use rebase::Selection;
pub use rebase::{Given, RebaseOutcome, RebaseReport, RebaseRequest, Rebased, Stale};
pub use sources::{NewSource, Source, SourceEdit, SourceText, SourcedChange};
pub use store::{Blob, FileStamp, PayloadStore};

/// Value of the `format` field of `manifest.json`.
pub const FORMAT: &str = "doctor-toolkit-workspace";
/// Current version of the workspace format. Version 2 added new resources
/// ([`Change::added`]) and new streams ([`Manifest::streams`]); version 1
/// workspaces are read as they are and saved as version 2.
pub const VERSION: u32 = 2;
/// Version of a workspace that removes a resource of the game
/// ([`Change::removed`]), or can undo or redo that. A program that reads up
/// to version 2 would skip the field and take the resource for a replaced
/// one, so it must refuse the workspace. Without removals a workspace is
/// written as [`VERSION`].
pub const REMOVING_VERSION: u32 = 3;
/// Version of a workspace that keeps the texts resources were compiled from
/// ([`Manifest::sources`]), or can undo or redo that. A program that reads
/// up to version 3 would drop the texts — the comments and the names in
/// them — when it saves, so it must refuse the workspace. Without texts a
/// workspace is written as before.
pub const SOURCES_VERSION: u32 = 4;
/// The first workspace format that preserves a database snapshot binding.
pub const DATABASE_VERSION: u32 = 5;
/// Default location of the workspace, relative to the game directory.
pub const DEFAULT_DIR: &str = "_doctor_toolkit/workspace";

const MANIFEST_FILE: &str = "manifest.json";
const LOG_FILE: &str = "log.json";
const APPLIED_FILE: &str = "applied.json";
const PAYLOAD_DIR: &str = "payloads";

/// How the new data of a resource is stored in its stream.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum StorageChoice {
    /// Like the original resource: compressed if it was compressed.
    #[default]
    Keep,
    /// Uncompressed `SDAT` blocks.
    Raw,
    /// RefPack-compressed `Rpak` blocks.
    Refpack,
}

impl StorageChoice {
    pub fn is_keep(&self) -> bool {
        *self == Self::Keep
    }

    fn resolve(self, original_compressed: bool) -> Storage {
        match self {
            Self::Keep if original_compressed => Storage::RefPack,
            Self::Keep | Self::Raw => Storage::Raw,
            Self::Refpack => Storage::RefPack,
        }
    }
}

/// One resource whose data the workspace replaces or adds.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Change {
    pub key: ResourceKey,
    /// The new data.
    pub payload: Blob,
    /// The data of the resource in the unmodified game; empty for an added resource.
    pub original: Blob,
    #[serde(default, skip_serializing_if = "StorageChoice::is_keep")]
    pub storage: StorageChoice,
    /// Label of the operation that made this change.
    #[serde(default)]
    pub label: String,
    /// Set when the resource is not in the game: the workspace adds it.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub added: Option<Added>,
    /// The data the change was made on (stage 111), when that was not
    /// [`Self::original`]: what the game gave the resource when it was
    /// first changed — the game as it was, with the mods the mod manager
    /// had written into it ([`Workspace::current_data`]). It is kept
    /// through later edits of the resource, and it is what tells that the
    /// game gives other data now ([`Workspace::stale`]) and what a rebase
    /// takes the difference to ([`Workspace::rebase`]). Left out of the
    /// file when the change was made on the original, so a workspace
    /// without mods under it is written as before this field existed; a
    /// change recorded before it existed reads as made on the original.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub made_on: Option<Blob>,
    /// The resource is taken out of its stream ([`Workspace::remove_resources`],
    /// workspace version 3). [`Self::payload`] is then the original data:
    /// until the change is applied the game has the resource, and what reads
    /// the workspace sees it as it is there.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub removed: bool,
}

impl Change {
    pub fn is_added(&self) -> bool {
        self.added.is_some()
    }

    /// The size of the new data; 0 for a removed resource.
    pub fn new_size(&self) -> u64 {
        match self.removed {
            true => 0,
            false => self.payload.size,
        }
    }

    /// The data the change was made on: [`Self::made_on`], else the
    /// original.
    pub fn made_on(&self) -> &Blob {
        self.made_on.as_ref().unwrap_or(&self.original)
    }
}

/// Where and how an added resource goes into its stream. The type and the
/// ids are in the key.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Added {
    /// SDBM hash of the memory policy name.
    pub mem_policy: u32,
    pub alignment: u32,
    /// The resource of the original stream the new one is placed before; at
    /// the end of the stream when absent or no longer there.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub before: Option<ResourceKey>,
    /// Order among resources added at the same place: lower first.
    pub order: u64,
}

impl Added {
    /// The resource header of an added resource with key `key`.
    pub fn header(&self, key: &ResourceKey, data_size: u64) -> ResourceHeader {
        ResourceHeader {
            mem_policy: self.mem_policy,
            alignment: self.alignment,
            type_id: key.type_id,
            ids: key.ids,
            data_size: data_size as u32,
        }
    }
}

/// A stream the workspace creates, with its entries in the tables of contents.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct NewStream {
    /// Stream name as in [`ResourceKey::stream`], e.g. `gf2/doctor/props`.
    pub name: String,
    /// 128-bit GUID as 32 hexadecimal digits; its fold is the table-of-contents hash.
    pub guid: String,
    /// [`crate::toc::guid_hash`] of the GUID.
    pub hash: u32,
    /// The stream it depends on: loaded before it, and, when `with_parent`
    /// is set, the stream that loads it.
    pub parent: String,
    /// A "parented stream" of `parent` (table-of-contents flags `0,0,5,0`,
    /// a child link in the parent's entry), as the game's mission streams.
    /// The game does not open such a stream with every load of the parent
    /// (stage 24, `docs/analysis/new-resources.md` §3.1). Otherwise the
    /// stream is loaded when game data asks for its hash (flags `0,0,1,0`).
    #[serde(default)]
    pub with_parent: bool,
    /// With `with_parent`: the stream is not disabled by default (flags
    /// `0,0,1,0` and a child link in the parent's entry), so the game opens
    /// it with every load of the parent (`0x00403C40`, `0x00404590`; stage
    /// 84, `docs/analysis/new-resources.md` §3.1). None of the game's own
    /// child streams is made this way.
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub auto_load: bool,
    /// Tables of contents that list the stream, relative paths.
    pub tocs: Vec<String>,
    /// A different parent in some tables of contents (relative path → stream
    /// name): text streams depend on `gf2/frontend` in `frontend.toc` and on
    /// `gf2/globals_global` in `globals_global.toc`.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub toc_parents: BTreeMap<String, String>,
    #[serde(default)]
    pub label: String,
}

impl NewStream {
    /// Path of the stream file relative to the game directory.
    pub fn rel_path(&self) -> String {
        format!("{}.str", self.name)
    }

    /// The parent in table of contents `toc` (a relative path).
    pub fn parent_in(&self, toc: &str) -> &str {
        self.toc_parents
            .iter()
            .find(|(t, _)| t.eq_ignore_ascii_case(toc))
            .map_or(&self.parent, |(_, p)| p)
    }

    /// The name as tables of contents spell it.
    pub fn toc_name(&self) -> String {
        self.name.replace('/', "\\")
    }
}

/// Sorts the resources of a new stream into the order of its file: in the
/// order they were added, SimGroups last. The game's streams hold the
/// targets of references (textures, materials, meshes, collision, models)
/// before the SimGroups that place them (`docs/analysis/new-resources.md`
/// §2), so an object added before its model was imported still comes after
/// it.
pub fn file_order(changes: &mut [&Change]) {
    changes.sort_by_key(|c| {
        (
            c.key.type_id == crate::level::TYPE_SIMGROUP,
            c.added.as_ref().map_or(0, |a| a.order),
        )
    });
}

/// The change of one new stream made by an operation.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct StreamEdit {
    pub name: String,
    pub before: Option<NewStream>,
    pub after: Option<NewStream>,
}

/// Identifies the game a workspace was made for.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct GameFingerprint {
    /// Profile name, e.g. `The Godfather II (PC)`.
    pub profile: String,
    /// File name of the game executable.
    pub executable: String,
    pub executable_size: u64,
    pub executable_sha256: String,
    /// SHA-256 of the database snapshot for an offline project.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub database_sha256: String,
}

impl GameFingerprint {
    /// Fingerprint of an installed game: its profile and executable.
    pub fn of(game: &GameInstance) -> Result<Self> {
        let profile = game.profile();
        if let Some(db) = game.database() {
            return Ok(Self {
                profile: profile.name.to_owned(),
                executable: profile.executable.to_owned(),
                executable_size: 0,
                executable_sha256: String::new(),
                database_sha256: db.snapshot_sha256().into(),
            });
        }
        let executable = fs::read_dir(game.root())
            .map_err(|e| Error::io(game.root(), e))?
            .filter_map(|e| e.ok())
            .map(|e| e.path())
            .find(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.eq_ignore_ascii_case(profile.executable))
            });
        let (executable_size, executable_sha256) = match &executable {
            Some(path) => {
                let stamp = FileStamp::of_file(path)?;
                (stamp.size, stamp.sha256)
            }
            None => (0, String::new()),
        };
        Ok(Self {
            profile: profile.name.to_owned(),
            executable: profile.executable.to_owned(),
            executable_size,
            executable_sha256,
            database_sha256: String::new(),
        })
    }
}

/// Whose workspace it is: who brings its changes into the game.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Owner {
    /// The game's own workspace, or one in a folder given to a command: it
    /// writes its changes into the game files itself ([`Workspace::apply`]).
    #[default]
    Game,
    /// The own workspace of a project (stage 107). It is never written
    /// into the game files by itself: the files of the game have one owner
    /// besides the game's own workspace, the mod manager, and a project
    /// reaches the game as a mod (installed, or staged for one launch by
    /// [`crate::play::overlay`]). So two projects never fight over the game
    /// files, and nothing has to be put back when another one is opened.
    Project,
}

impl Owner {
    pub fn is_default(&self) -> bool {
        *self == Self::Game
    }

    /// The owner of a workspace by where it is: a project's when a project
    /// in the folder above names the folder as its workspace.
    fn of_folder(dir: &Path) -> Self {
        match crate::project::project_of_workspace(dir) {
            Some(_) => Self::Project,
            None => Self::Game,
        }
    }
}

/// `manifest.json`: the current result of all edits.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    /// Left out for the game's own workspace. A program older than stage
    /// 107 does not know the field and drops it when it saves; it comes
    /// back when the workspace is opened in the folder a project names
    /// ([`crate::project::project_of_workspace`]) or through its project.
    #[serde(default, skip_serializing_if = "Owner::is_default")]
    pub owner: Owner,
    pub game: GameFingerprint,
    /// Incremented on every save; detects a second program editing the same workspace.
    pub revision: u64,
    /// Sequence number of the last operation in effect, 0 when none is.
    pub log_seq: u64,
    /// Replaced and added resources, sorted by key.
    pub resources: Vec<Change>,
    /// Streams the workspace creates, sorted by name.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub streams: Vec<NewStream>,
    /// Replaced files outside the streams (archive entries, movies), sorted by key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub files: Vec<FileChange>,
    /// The texts resources were compiled from ([`sources`]), sorted by key.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub sources: Vec<SourceText>,
}

/// One undoable step: one or more resources changed together.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Operation {
    /// Unique, increasing number.
    pub seq: u64,
    /// Seconds since the Unix epoch.
    pub time: u64,
    pub label: String,
    pub edits: Vec<Edit>,
    /// New streams created or removed by the operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub stream_edits: Vec<StreamEdit>,
    /// Files outside the streams changed by the operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub file_edits: Vec<FileEdit>,
    /// Texts of resources changed by the operation.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub source_edits: Vec<SourceEdit>,
}

/// The change of one resource made by an operation. `None` means the resource
/// is not replaced (it has its original data).
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Edit {
    pub key: ResourceKey,
    pub before: Option<Change>,
    pub after: Option<Change>,
}

/// What [`Workspace::forget_history`] did.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Forgotten {
    /// Operations that can no longer be undone.
    pub operations: usize,
    /// Pieces of data deleted, and the bytes they took.
    pub payloads: usize,
    pub bytes: u64,
}

/// `log.json`. `operations[..head]` are in effect; the rest can be redone.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
struct Log {
    head: usize,
    next_seq: u64,
    operations: Vec<Operation>,
}

/// A resource to add, for [`Workspace::add_resources`].
#[derive(Debug, Clone)]
pub struct NewResourceEdit {
    /// Stream name, as in [`ResourceKey::stream`].
    pub stream: String,
    /// Type, ids, memory policy and alignment; `data_size` is ignored.
    pub header: ResourceHeader,
    pub data: Vec<u8>,
    pub storage: StorageChoice,
    /// Place it before this resource of the original stream; at the end when `None`.
    pub before: Option<ResourceKey>,
}

/// A resource the workspace adds with the order it has among the resources
/// added at the same place, for [`Workspace::put_added_resources`].
#[derive(Debug, Clone)]
pub struct AddedResourceEdit {
    pub resource: NewResourceEdit,
    /// [`Added::order`]: lower first.
    pub order: u64,
}

/// New data for one resource of a stream, for [`Workspace::set_resources`].
#[derive(Debug, Clone)]
pub struct ResourceEdit {
    /// Index of the resource in the stream.
    pub index: usize,
    pub data: Vec<u8>,
    pub storage: StorageChoice,
}

/// State of a game stream relative to the workspace.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum StreamState {
    /// The file is the unmodified original.
    Original,
    /// The file is what the workspace wrote.
    Applied,
    /// The file was changed by something else since it was original or applied.
    ChangedExternally,
    /// The stream is not in the game.
    Missing,
}

/// State of one recorded change.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ChangeState {
    /// Only in the workspace; the game has other data.
    Pending,
    /// The game has this data.
    Applied,
    /// The stream was changed outside the workspace; applying needs `force`.
    Conflict,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StreamStatus {
    pub stream: String,
    pub state: StreamState,
    /// The game file matches the workspace: nothing to apply.
    pub up_to_date: bool,
}

/// Result of [`Workspace::status`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Status {
    /// Whether the workspace was made for this game.
    pub fingerprint_matches: bool,
    pub streams: Vec<StreamStatus>,
    pub changes: Vec<(ResourceKey, ChangeState)>,
    /// Resources the game still has edited although the workspace no longer replaces them.
    pub pending_reverts: Vec<ResourceKey>,
    /// Files outside the streams and whether the game has them.
    pub files: Vec<(FileKey, ChangeState)>,
    /// Game files (relative paths) still written although no change wants them.
    pub pending_file_reverts: Vec<String>,
}

impl Status {
    /// Changes of resources and files in this state.
    pub fn count(&self, state: ChangeState) -> usize {
        self.changes
            .iter()
            .map(|(_, s)| s)
            .chain(self.files.iter().map(|(_, s)| s))
            .filter(|s| **s == state)
            .count()
    }

    /// Whether the game matches the workspace.
    pub fn is_up_to_date(&self) -> bool {
        self.streams.iter().all(|s| s.up_to_date)
            && self.files.iter().all(|(_, s)| *s == ChangeState::Applied)
            && self.pending_file_reverts.is_empty()
    }

    /// Streams changed outside the workspace that hold edits.
    pub fn conflicts(&self) -> Vec<&str> {
        self.streams
            .iter()
            .filter(|s| s.state == StreamState::ChangedExternally && !s.up_to_date)
            .map(|s| s.stream.as_str())
            .collect()
    }

    pub fn state_of(&self, key: &ResourceKey) -> Option<ChangeState> {
        self.changes.iter().find(|(k, _)| k == key).map(|(_, s)| *s)
    }
}

/// Options for [`Workspace::apply`].
#[derive(Debug, Clone, Default)]
pub struct ApplyOptions {
    /// Overwrite streams and files changed outside the workspace; as they
    /// were, they are kept in [`crate::game::SET_ASIDE_DIR`].
    pub force: bool,
    /// Only these streams (names as in [`ResourceKey::stream`]); all when `None`.
    /// Files outside the streams ([`FileChange`]) are applied when this is
    /// `None` or names [`FILES`].
    pub streams: Option<Vec<String>>,
}

/// The owner in the marker of an overlay archive a workspace writes.
const WORKSPACE_OWNER: &str = "workspace";

/// Name for [`ApplyOptions::streams`] that selects the files outside the streams.
pub const FILES: &str = "files";

/// What happened to one stream during apply.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StreamAction {
    /// Rewritten with this many replaced resources.
    Rebuilt(usize),
    /// Put back to the original file.
    Restored,
}

/// Result of [`Workspace::apply`] and [`Workspace::unapply`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ApplyReport {
    pub streams: Vec<(String, StreamAction)>,
    /// Relative paths of the files written.
    pub written: Vec<String>,
    /// Relative paths of the files backed up.
    pub backed_up: Vec<String>,
    /// Problems that did not stop the operation.
    pub warnings: Vec<String>,
}

impl ApplyReport {
    /// Adds the actions of another report.
    pub fn merge(&mut self, other: ApplyReport) {
        self.streams.extend(other.streams);
        self.written.extend(other.written);
        self.backed_up.extend(other.backed_up);
        self.warnings.extend(other.warnings);
    }
}

/// One line of [`Workspace::diff`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DiffEntry {
    pub key: ResourceKey,
    pub label: String,
    pub original_size: u64,
    pub new_size: u64,
    /// The resource is new, not in the game.
    pub added: bool,
    /// The resource is taken out of the game.
    pub removed: bool,
}

/// Detailed comparison of one change, from [`Workspace::detail`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ChangeDetail {
    pub bytes: ByteDiff,
    pub semantic: Option<SemanticDiff>,
}

/// An open workspace.
#[derive(Debug, Clone)]
pub struct Workspace {
    dir: PathBuf,
    manifest: Manifest,
    state: BTreeMap<ResourceKey, Change>,
    new_streams: BTreeMap<String, NewStream>,
    files: BTreeMap<FileKey, FileChange>,
    sources: BTreeMap<ResourceKey, SourceText>,
    log: Log,
    applied: Deployment,
    store: PayloadStore,
    /// Whether the workspace is on disk. One made by [`Self::for_game`] is
    /// written by its first operation, so that a command that records
    /// nothing leaves no workspace behind.
    saved: bool,
    /// A batch is open ([`Self::begin_batch`]): operations stay in memory
    /// and the log and manifest are written once when it ends.
    batch: Option<Batch>,
    /// The operations that could be redone when a new one took their place,
    /// for [`Self::rollback`] of the new one. Their payloads are kept as
    /// long as they are.
    replaced: Option<Replaced>,
    /// The log on disk is newer than the manifest: the manifest could not
    /// be written, nor the log put back. Done before the next change.
    unsettled: bool,
}

/// What an operation changes in memory.
#[derive(Debug, Clone)]
struct Memory {
    state: BTreeMap<ResourceKey, Change>,
    new_streams: BTreeMap<String, NewStream>,
    files: BTreeMap<FileKey, FileChange>,
    sources: BTreeMap<ResourceKey, SourceText>,
    log: Log,
    replaced: Option<Replaced>,
}

/// An open batch.
#[derive(Debug, Clone)]
struct Batch {
    /// Large builds allocate ids once per model or graph. Reuse the game's
    /// immutable portion only for this batch, never the editable overlay.
    stock: std::sync::OnceLock<std::sync::Arc<StockIds>>,
    /// A material is referenced by the name in its data. Cache by immutable
    /// blob, not resource key, as an edit may replace the data in this batch.
    material_names: std::sync::Arc<std::sync::Mutex<HashMap<Blob, u32>>>,
    /// The workspace when it began, as it is on disk.
    before: Memory,
    /// Whether something was recorded in it.
    changed: bool,
    /// Whether the workspace was on disk when it began: the first operation
    /// of a new one makes its folder, the manifest comes with the batch.
    saved: bool,
}

#[derive(Debug)]
struct StockIds {
    entries: Vec<[u32; 4]>,
    used: crate::create::UsedIds,
}

impl Batch {
    fn stock_ids(&self, index: &crate::game::ResourceIndex) -> crate::create::UsedIds {
        let ids = || index.entries.iter().map(|e| e.header.ids);
        let stock = self.stock.get_or_init(|| {
            std::sync::Arc::new(StockIds {
                entries: ids().collect(),
                used: crate::create::UsedIds::from_index(index),
            })
        });
        // A staged index may replace the original during a batch. Compare the
        // actual keys even for equal-length indexes and in-place changes.
        if index.entries.len() == stock.entries.len() && ids().eq(stock.entries.iter().copied()) {
            stock.used.clone()
        } else {
            crate::create::UsedIds::from_index(index)
        }
    }
}

/// Undone operations a new operation replaced.
#[derive(Debug, Clone)]
struct Replaced {
    /// How many operations were in effect.
    head: usize,
    operations: Vec<Operation>,
}

impl Workspace {
    /// The default workspace directory of a game.
    pub fn default_dir(game_root: &Path) -> PathBuf {
        game_root.join(DEFAULT_DIR)
    }

    /// Whether `dir` holds a workspace.
    pub fn exists(dir: &Path) -> bool {
        dir.join(MANIFEST_FILE).is_file()
    }

    /// Tells the states of the workspace on disk apart without reading it
    /// (every edit writes the manifest anew); `None` without a workspace.
    pub fn stamp(dir: &Path) -> Option<(std::time::SystemTime, u64)> {
        let meta = fs::metadata(dir.join(MANIFEST_FILE)).ok()?;
        Some((meta.modified().ok()?, meta.len()))
    }

    /// Creates an empty workspace for `game` in `dir`.
    pub fn create(dir: impl Into<PathBuf>, game: &GameInstance) -> Result<Self> {
        let mut workspace = Self::unsaved(dir.into(), game)?;
        workspace.write_new()?;
        Ok(workspace)
    }

    /// An empty workspace for `game` in `dir` that is not written yet: the
    /// first recorded operation writes it.
    fn unsaved(dir: PathBuf, game: &GameInstance) -> Result<Self> {
        if let Some(db) = game.database() {
            db.check_output(&dir)?;
        }
        if Self::exists(&dir) {
            return Err(Error::InvalidArgument(format!(
                "{} already holds a workspace",
                dir.display()
            )));
        }
        Ok(Self {
            store: PayloadStore::staged(dir.join(PAYLOAD_DIR)),
            manifest: Manifest {
                format: FORMAT.to_owned(),
                version: VERSION,
                owner: Owner::of_folder(&dir),
                game: GameFingerprint::of(game)?,
                revision: 0,
                log_seq: 0,
                resources: Vec::new(),
                streams: Vec::new(),
                files: Vec::new(),
                sources: Vec::new(),
            },
            dir,
            state: BTreeMap::new(),
            new_streams: BTreeMap::new(),
            files: BTreeMap::new(),
            sources: BTreeMap::new(),
            log: Log {
                head: 0,
                next_seq: 1,
                operations: Vec::new(),
            },
            applied: Deployment::default(),
            saved: false,
            batch: None,
            replaced: None,
            unsettled: false,
        })
    }

    /// Writes a workspace made by [`Self::unsaved`].
    fn write_new(&mut self) -> Result<()> {
        if Self::exists(&self.dir) {
            return Err(Error::InvalidArgument(format!(
                "another program created a workspace in {}; reopen it",
                self.dir.display()
            )));
        }
        fs::create_dir_all(&self.dir).map_err(|e| Error::io(&self.dir, e))?;
        self.store.flush()?;
        self.save()?;
        self.save_applied()?;
        self.saved = true;
        Ok(())
    }

    /// Whether the workspace is on disk; see [`Self::for_game`].
    pub fn is_saved(&self) -> bool {
        self.saved
    }

    /// Opens the workspace in `dir`.
    pub fn open(dir: impl Into<PathBuf>) -> Result<Self> {
        let mut workspace = Self::read(dir.into())?;
        if workspace.reconcile() {
            workspace.save()?;
        }
        Ok(workspace)
    }

    /// Opens the workspace in `dir` for reading only: nothing is written,
    /// not even the repair of a save that was interrupted (the repaired
    /// state is kept in memory). Recording operations on it is a mistake;
    /// use [`Self::open`] for that.
    pub fn open_read_only(dir: impl Into<PathBuf>) -> Result<Self> {
        let mut workspace = Self::read(dir.into())?;
        workspace.reconcile();
        Ok(workspace)
    }

    fn read(dir: PathBuf) -> Result<Self> {
        let mut manifest: Manifest = read_json(&dir.join(MANIFEST_FILE))?;
        if manifest.format != FORMAT {
            return Err(Error::InvalidArgument(format!(
                "{} is not a workspace manifest",
                dir.join(MANIFEST_FILE).display()
            )));
        }
        if manifest.version > DATABASE_VERSION {
            return Err(Error::UnsupportedVersion {
                what: "workspace",
                version: manifest.version,
            });
        }
        let digest = &manifest.game.database_sha256;
        if (manifest.version == DATABASE_VERSION && !crate::mods::is_sha256(digest))
            || (manifest.version != DATABASE_VERSION && !digest.is_empty())
        {
            return Err(Error::InvalidArgument(
                "invalid workspace database snapshot fingerprint".into(),
            ));
        }
        let log_path = dir.join(LOG_FILE);
        let log: Log = if log_path.is_file() {
            read_json(&log_path)?
        } else {
            Log::default()
        };
        let applied = Deployment::load(&dir.join(APPLIED_FILE))?;
        let state = manifest
            .resources
            .iter()
            .map(|c| (c.key.clone(), c.clone()))
            .collect();
        let new_streams = manifest
            .streams
            .iter()
            .map(|s| (s.name.clone(), s.clone()))
            .collect();
        let files = manifest
            .files
            .iter()
            .map(|f| (f.key.clone(), f.clone()))
            .collect();
        let sources = manifest
            .sources
            .iter()
            .map(|s| (s.key.clone(), s.clone()))
            .collect();
        // Older versions are read as they are and saved in the current version.
        if manifest.version != DATABASE_VERSION {
            manifest.version = VERSION;
        }
        // A project's workspace written before stage 107, or by a program
        // that dropped the mark.
        if manifest.owner.is_default() {
            manifest.owner = Owner::of_folder(&dir);
        }
        let workspace = Self {
            store: PayloadStore::new(dir.join(PAYLOAD_DIR)),
            dir,
            manifest,
            state,
            new_streams,
            files,
            sources,
            log,
            applied,
            saved: true,
            batch: None,
            replaced: None,
            unsettled: false,
        };
        Ok(workspace)
    }

    /// Opens the workspace in `dir`, creating it for `game` if there is none.
    pub fn open_or_create(dir: impl Into<PathBuf>, game: &GameInstance) -> Result<Self> {
        let dir = dir.into();
        if Self::exists(&dir) {
            Self::for_game(game, Some(&dir))
        } else {
            Self::create(dir, game)
        }
    }

    /// Opens the workspace of `game` (in `dir`, or in the default location),
    /// or makes a new one there that is written to disk only by its first
    /// recorded operation ([`Self::is_saved`]): a command that fails or
    /// records nothing leaves no workspace behind.
    pub fn for_game(game: &GameInstance, dir: Option<&Path>) -> Result<Self> {
        if dir.is_none() && game.is_database() {
            return Err(Error::InvalidArgument(
                "a database snapshot needs a separate project workspace".into(),
            ));
        }
        let dir = dir.map_or_else(|| Self::default_dir(game.root()), Path::to_path_buf);
        if Self::exists(&dir) {
            if let Some(db) = game.database() {
                db.check_output(&dir)?;
            }
            let ws = Self::open(dir)?;
            ws.check_snapshot(game)?;
            Ok(ws)
        } else {
            Self::unsaved(dir, game)
        }
    }

    pub(crate) fn check_snapshot(&self, game: &GameInstance) -> Result<()> {
        if self.manifest.game.database_sha256
            != game.database().map_or("", |db| db.snapshot_sha256())
        {
            return Err(Error::InvalidArgument(
                "workspace belongs to a different database snapshot or game".into(),
            ));
        }
        Ok(())
    }

    /// [`Self::for_game`] for the own workspace of a project in `dir`: a new
    /// one is a project's ([`Owner::Project`]), and one that is there
    /// becomes it (in memory; the next recorded operation writes the mark).
    pub fn for_project(game: &GameInstance, dir: &Path) -> Result<Self> {
        let mut workspace = Self::for_game(game, Some(dir))?;
        workspace.manifest.owner = Owner::Project;
        Ok(workspace)
    }

    /// Whose workspace it is.
    pub fn owner(&self) -> Owner {
        self.manifest.owner
    }

    /// Makes the workspace a project's own ([`Owner::Project`]) and writes
    /// that down when the workspace is on disk (also when it was known to
    /// be one by its folder only). The caller holds its lock.
    pub fn make_project_owned(&mut self) -> Result<()> {
        let owner = std::mem::replace(&mut self.manifest.owner, Owner::Project);
        if !self.saved {
            return Ok(());
        }
        self.recording(Self::save)
            .inspect_err(|_| self.manifest.owner = owner)
    }

    /// Why this workspace is not written into the game files, when it is
    /// not: it is a project's own.
    fn refuse_project_write(&self) -> Result<()> {
        if self.manifest.owner != Owner::Project {
            return Ok(());
        }
        Err(Error::InvalidArgument(format!(
            "the workspace in {} is a project's own and is not written into the game files by \
             itself: install the project as a mod (`doctor-toolkit project install PROJECT`, \
             File → Install project into Mods in the editor) and write the mods \
             (`doctor-toolkit mods apply GAME`), or play it without writing (Play in the \
             editor, `doctor-toolkit play GAME --workspace-dir …`; on the edition the live \
             module knows)",
            self.dir.display()
        )))
    }

    /// Makes the manifest agree with the log after an interrupted save. The
    /// log is written first, so it is the newer of the two. Returns whether
    /// anything changed (and should be saved).
    fn reconcile(&mut self) -> bool {
        let head = self.log.head.min(self.log.operations.len());
        self.log.head = head;
        let seq_in_effect = head
            .checked_sub(1)
            .map_or(0, |i| self.log.operations[i].seq);
        if seq_in_effect == self.manifest.log_seq {
            return false;
        }
        // Number of operations the manifest's state includes.
        let position = if self.manifest.log_seq == 0 {
            Some(0)
        } else {
            self.log
                .operations
                .iter()
                .position(|op| op.seq == self.manifest.log_seq)
                .map(|i| i + 1)
        };
        match position {
            Some(position) if position < head => {
                for op in &self.log.operations[position..head] {
                    apply_edits(
                        &mut self.state,
                        &mut self.new_streams,
                        &mut self.files,
                        &mut self.sources,
                        op,
                        true,
                    );
                }
            }
            Some(position) => {
                for op in self.log.operations[head..position].iter().rev() {
                    apply_edits(
                        &mut self.state,
                        &mut self.new_streams,
                        &mut self.files,
                        &mut self.sources,
                        op,
                        false,
                    );
                }
            }
            // The log does not know the manifest's state: keep the state, drop the history.
            None => {
                self.log.operations.clear();
                self.log.head = 0;
            }
        }
        true
    }

    /// Re-reads the workspace from disk, e.g. after another program changed it.
    pub fn reload(&mut self) -> Result<()> {
        if !self.saved && !Self::exists(&self.dir) {
            return Ok(());
        }
        *self = Self::open(self.dir.clone())?;
        Ok(())
    }

    /// The workspace directory.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    pub fn manifest(&self) -> &Manifest {
        &self.manifest
    }

    /// The payload store.
    pub fn store(&self) -> &PayloadStore {
        &self.store
    }

    /// Current changes, sorted by key.
    pub fn changes(&self) -> impl Iterator<Item = &Change> {
        self.state.values()
    }

    pub fn change(&self, key: &ResourceKey) -> Option<&Change> {
        self.state.get(key)
    }

    /// Streams the workspace creates, sorted by name.
    pub fn new_streams(&self) -> impl Iterator<Item = &NewStream> {
        self.new_streams.values()
    }

    pub fn new_stream(&self, name: &str) -> Option<&NewStream> {
        self.new_streams.get(&key::normalize_stream(name))
    }

    /// Stream `name` and the streams loaded before it (its ancestors in the
    /// tables of contents; for a stream the workspace creates, its parents
    /// and their ancestors), given the parents of the game's streams
    /// ([`GameInstance::stream_parents`]).
    pub fn load_scope(
        &self,
        parents: &std::collections::HashMap<String, Vec<String>>,
        name: &str,
    ) -> Vec<String> {
        let name = key::normalize_stream(name);
        let mut out = vec![name.clone()];
        let roots: Vec<String> = match self.new_stream(&name) {
            Some(s) => std::iter::once(&s.parent)
                .chain(s.toc_parents.values())
                .cloned()
                .collect(),
            None => vec![name],
        };
        for root in roots {
            if !out.contains(&root) {
                out.push(root.clone());
            }
            for a in crate::game::ancestors(parents, &root) {
                if !out.contains(&a) {
                    out.push(a);
                }
            }
        }
        out
    }

    /// The resources of the new stream `name` in the order its file holds
    /// them ([`file_order`]); their positions are the resource indices of
    /// the stream once written.
    pub fn new_stream_resources(&self, name: &str) -> Vec<&Change> {
        let name = key::normalize_stream(name);
        let mut list: Vec<&Change> = self
            .state
            .values()
            .filter(|c| c.key.stream == name && c.is_added())
            .collect();
        file_order(&mut list);
        list
    }

    /// Number of changed resources.
    pub fn len(&self) -> usize {
        self.state.len()
    }

    pub fn is_empty(&self) -> bool {
        self.state.is_empty() && self.new_streams.is_empty() && self.files.is_empty()
    }

    /// All operations, including those that were undone.
    pub fn operations(&self) -> &[Operation] {
        &self.log.operations
    }

    /// Number of operations in effect; the rest can be redone.
    pub fn head(&self) -> usize {
        self.log.head
    }

    /// Label of the operation [`Self::undo`] would undo.
    pub fn undo_label(&self) -> Option<&str> {
        let i = self.log.head.checked_sub(1)?;
        Some(&self.log.operations[i].label)
    }

    /// Label of the operation [`Self::redo`] would redo.
    pub fn redo_label(&self) -> Option<&str> {
        self.log
            .operations
            .get(self.log.head)
            .map(|op| op.label.as_str())
    }

    /// The edited data of a resource; `None` when the workspace does not
    /// change it, or removes it.
    pub fn data(&self, key: &ResourceKey) -> Result<Option<Vec<u8>>> {
        self.state
            .get(key)
            .filter(|c| !c.removed)
            .map(|c| self.store.get(&c.payload))
            .transpose()
    }

    /// Avoid fetching and hashing every earlier material file on each
    /// material lookup. The live changes still determine which keys exist.
    pub(crate) fn material_name_hash(&self, change: &Change) -> Option<u32> {
        if change.removed || change.key.type_id != crate::create::TYPE_MATERIAL {
            return None;
        }
        let names = self.batch.as_ref().map(|b| &b.material_names);
        if let Some(cache) = names
            && let Some(&hash) = cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .get(&change.payload)
        {
            return Some(hash);
        }
        let data = self.store.get(&change.payload).ok()?;
        let hash = u32::from_le_bytes(data.get(8..12)?.try_into().ok()?);
        if let Some(cache) = names {
            cache
                .lock()
                .unwrap_or_else(|e| e.into_inner())
                .insert(change.payload.clone(), hash);
        }
        Some(hash)
    }

    /// The original data of a changed resource.
    pub fn original_data(&self, key: &ResourceKey) -> Result<Option<Vec<u8>>> {
        self.state
            .get(key)
            .map(|c| self.store.get(&c.original))
            .transpose()
    }

    /// Record of a stream the workspace has written into the game.
    pub fn applied_stream(&self, stream: &str) -> Option<&AppliedStream> {
        self.applied.streams.get(stream)
    }

    // ------------------------------------------------------------- recording

    /// Records new data for resources of stream `stream_index` as one
    /// undoable operation. Data equal to what the game gives without the
    /// change — the original, or the data of the mods in the game the
    /// change was made on ([`Change::made_on`]) — removes the change.
    /// Returns the sequence number of the operation, or `None` when nothing changed.
    pub fn set_resources(
        &mut self,
        game: &GameInstance,
        label: &str,
        stream_index: usize,
        edits: &[ResourceEdit],
    ) -> Result<Option<u64>> {
        let planned = self.plan_set(game, label, stream_index, edits)?;
        if planned.is_empty() {
            return Ok(None);
        }
        self.commit(label, planned, Vec::new()).map(Some)
    }

    /// Records changed and new resources of several streams as one undoable
    /// operation: `edits` as in [`Self::set_resources`] per stream index,
    /// `additions` as in [`Self::add_resources`]. Returns the sequence number
    /// of the operation, or `None` when nothing changed.
    pub fn change_resources(
        &mut self,
        game: &GameInstance,
        label: &str,
        edits: &[(usize, Vec<ResourceEdit>)],
        additions: &[NewResourceEdit],
    ) -> Result<Option<u64>> {
        let mut planned = Vec::new();
        for (stream_index, list) in edits {
            planned.extend(self.plan_set(game, label, *stream_index, list)?);
        }
        if !additions.is_empty() {
            planned.extend(self.plan_add(game, label, additions)?);
        }
        let mut keys = HashSet::new();
        if let Some(edit) = planned.iter().find(|e| !keys.insert(e.key.clone())) {
            return Err(Error::InvalidArgument(format!(
                "{} is edited twice",
                edit.key
            )));
        }
        if planned.is_empty() {
            return Ok(None);
        }
        self.commit(label, planned, Vec::new()).map(Some)
    }

    /// As [`Self::change_resources`], and also replaces (`Some`) or removes
    /// (`None`) resources this workspace added earlier, by key: all as one
    /// undoable operation. Used to update a resource made by the workspace
    /// whether or not it was applied (a visual script, `docs/scripts.md`).
    pub fn change_resources_and_added(
        &mut self,
        game: &GameInstance,
        label: &str,
        edits: &[(usize, Vec<ResourceEdit>)],
        additions: &[NewResourceEdit],
        added: &[(ResourceKey, Option<Vec<u8>>)],
    ) -> Result<Option<u64>> {
        let planned = self.plan_changes(game, label, edits, additions, added)?;
        if planned.is_empty() {
            return Ok(None);
        }
        self.commit(label, planned, Vec::new()).map(Some)
    }

    /// The edits of [`Self::change_resources_and_added`].
    fn plan_changes(
        &mut self,
        game: &GameInstance,
        label: &str,
        edits: &[(usize, Vec<ResourceEdit>)],
        additions: &[NewResourceEdit],
        added: &[(ResourceKey, Option<Vec<u8>>)],
    ) -> Result<Vec<Edit>> {
        let mut planned = Vec::new();
        for (stream_index, list) in edits {
            planned.extend(self.plan_set(game, label, *stream_index, list)?);
        }
        if !additions.is_empty() {
            planned.extend(self.plan_add(game, label, additions)?);
        }
        for (key, data) in added {
            let before = match self.state.get(key) {
                Some(c) if c.is_added() => c.clone(),
                _ => {
                    return Err(Error::InvalidArgument(format!(
                        "{key} is not a resource added by the workspace"
                    )));
                }
            };
            let after = match data {
                Some(d) => {
                    let payload = self.store.put(d)?;
                    if payload == before.payload {
                        continue;
                    }
                    Some(Change {
                        payload,
                        label: label.to_owned(),
                        ..before.clone()
                    })
                }
                None => None,
            };
            planned.push(Edit {
                key: key.clone(),
                before: Some(before),
                after,
            });
        }
        let mut keys = HashSet::new();
        if let Some(edit) = planned.iter().find(|e| !keys.insert(e.key.clone())) {
            return Err(Error::InvalidArgument(format!(
                "{} is edited twice",
                edit.key
            )));
        }
        Ok(planned)
    }

    fn plan_set(
        &mut self,
        game: &GameInstance,
        label: &str,
        stream_index: usize,
        edits: &[ResourceEdit],
    ) -> Result<Vec<Edit>> {
        let file = stream_file(game, stream_index)?;
        let name = file.stream_name();
        self.check_snapshot(game)?;
        let current = game.open_stream(stream_index)?;
        let original_path = game.original_path(file);
        let original = if original_path == file.path {
            None
        } else {
            Some(StreamFile::open(&original_path)?)
        };
        // The file of the game holds other data than the original only
        // when there is an original apart from it, and it is what an edit
        // starts from only when this workspace did not write it
        // ([`Self::current_data`]).
        let as_it_is = original.is_some() && !self.wrote_stream(&name);
        let original = original.as_ref().unwrap_or(&current);

        let mut planned = Vec::new();
        let mut seen = HashSet::new();
        for edit in edits {
            let resource = current.layout().resources.get(edit.index).ok_or_else(|| {
                Error::InvalidArgument(format!("{name} has no resource {}", edit.index))
            })?;
            let key = ResourceKey::new(&name, &resource.header);
            if !seen.insert(key.clone()) {
                return Err(Error::InvalidArgument(format!("{key} is edited twice")));
            }
            let before = self.state.get(&key).cloned();
            if before.as_ref().is_some_and(|c| c.removed) {
                return Err(Error::InvalidArgument(format!(
                    "{key} is removed in this workspace; revert that change to edit the resource"
                )));
            }
            let (original_blob, made_on) = match &before {
                Some(change) => (change.original.clone(), change.made_on.clone()),
                None => {
                    let index = key.find_in(original.layout()).ok_or_else(|| {
                        Error::InvalidArgument(format!("{key} is not in the original stream"))
                    })?;
                    let original_blob = self.store.put(&original.resource_data(index)?)?;
                    // What the first change of a resource is made on, when
                    // that is not the original: the data of the mods in
                    // the game.
                    let made_on = match as_it_is {
                        true => {
                            let data = current.resource_data(edit.index)?;
                            match Blob::of(&data) == original_blob {
                                true => None,
                                false => Some(self.store.put(&data)?),
                            }
                        }
                        false => None,
                    };
                    (original_blob, made_on)
                }
            };
            let payload = Blob::of(&edit.data);
            let added = before.as_ref().and_then(|c| c.added.clone());
            // Data the game gives without the change is no change: the
            // original, or what the change was made on.
            let given = made_on.as_ref().unwrap_or(&original_blob);
            let after =
                if added.is_none() && payload == *given && edit.storage == StorageChoice::Keep {
                    None
                } else {
                    self.store.put(&edit.data)?;
                    Some(Change {
                        key: key.clone(),
                        payload,
                        original: original_blob,
                        storage: edit.storage,
                        label: label.to_owned(),
                        added,
                        made_on,
                        removed: false,
                    })
                };
            let unchanged = match (&before, &after) {
                (None, None) => true,
                (Some(b), Some(a)) => b.payload == a.payload && b.storage == a.storage,
                _ => false,
            };
            if !unchanged {
                planned.push(Edit { key, before, after });
            }
        }
        Ok(planned)
    }

    /// Records new resources as one undoable operation. The resources are
    /// written into their streams by [`Self::apply`]. A stream is either a
    /// stream of the game or one created with [`Self::add_stream`].
    ///
    /// The GUID of each resource (its key) must not be in use: the game loads
    /// only one resource per GUID. Allocate ids with [`Self::used_ids`] and
    /// [`crate::create::UsedIds`]. Returns the sequence number of the operation.
    pub fn add_resources(
        &mut self,
        game: &GameInstance,
        label: &str,
        resources: &[NewResourceEdit],
    ) -> Result<u64> {
        let planned = self.plan_add(game, label, resources)?;
        self.commit(label, planned, Vec::new())
    }

    fn plan_add(
        &mut self,
        game: &GameInstance,
        label: &str,
        resources: &[NewResourceEdit],
    ) -> Result<Vec<Edit>> {
        let mut planned = Vec::new();
        let mut seen = HashSet::new();
        self.check_snapshot(game)?;
        let mut layouts: BTreeMap<String, Option<StreamLayout>> = BTreeMap::new();
        let base_order = self.log.next_seq.max(1) * 1_000_000;
        for (i, resource) in resources.iter().enumerate() {
            let stream = key::normalize_stream(&resource.stream);
            let key = ResourceKey {
                stream: stream.clone(),
                type_id: resource.header.type_id,
                ids: resource.header.ids,
            };
            if !seen.insert(key.clone()) || self.state.contains_key(&key) {
                return Err(Error::InvalidArgument(format!(
                    "{key} is already in the workspace"
                )));
            }
            self.check_addition(game, &mut layouts, &key, resource.before.as_ref())?;
            let payload = self.store.put(&resource.data)?;
            planned.push(Edit {
                key: key.clone(),
                before: None,
                after: Some(Change {
                    key,
                    payload,
                    original: Blob::of(&[]),
                    storage: resource.storage,
                    label: label.to_owned(),
                    added: Some(Added {
                        mem_policy: resource.header.mem_policy,
                        alignment: resource.header.alignment,
                        before: resource.before.clone(),
                        order: base_order + i as u64,
                    }),
                    made_on: None,
                    removed: false,
                }),
            });
        }
        if planned.is_empty() {
            return Err(Error::InvalidArgument("no resources to add".into()));
        }
        Ok(planned)
    }

    /// Whether a resource with key `key` can be added to its stream, before
    /// `before` when given: the stream is the game's or new, the original
    /// stream does not have the key, and the place is a resource of the
    /// original stream (a new stream has no places). `layouts` keeps the
    /// original layouts read so far (`None`: a new stream).
    fn check_addition(
        &self,
        game: &GameInstance,
        layouts: &mut BTreeMap<String, Option<StreamLayout>>,
        key: &ResourceKey,
        before: Option<&ResourceKey>,
    ) -> Result<()> {
        let stream = &key.stream;
        if !layouts.contains_key(stream) {
            let layout = if self.new_streams.contains_key(stream) {
                None
            } else {
                let index = game.find_stream(stream).ok_or_else(|| {
                    Error::InvalidArgument(format!(
                        "stream {stream} is neither in the game nor new"
                    ))
                })?;
                Some(original_stream(game, index)?.layout().clone())
            };
            layouts.insert(stream.clone(), layout);
        }
        if let Some(layout) = &layouts[stream] {
            if key.find_in(layout).is_some() {
                return Err(Error::InvalidArgument(format!(
                    "{key} is already in the stream"
                )));
            }
            if let Some(before) = before
                && (before.stream != *stream || before.find_in(layout).is_none())
            {
                return Err(Error::InvalidArgument(format!(
                    "{before} is not a resource of the original {stream}"
                )));
            }
        } else if before.is_some() {
            return Err(Error::InvalidArgument(format!(
                "{stream} is new: its resources are written in the order they were added \
                 (SimGroups last), so a place before a resource cannot be asked for; add it \
                 without a place"
            )));
        }
        Ok(())
    }

    /// Records resources the workspace adds as they are described: each is
    /// added, or — when the workspace added a resource of that key before —
    /// gets the data, the storage, the memory policy, the alignment, the
    /// place and the order given here. One undoable operation; `None` when
    /// the workspace has all of them like this already.
    ///
    /// This is how the sources of a project are built
    /// ([`crate::project`]): the same description gives the same change
    /// whatever the workspace held, so the order is given, not counted from
    /// the history as [`Self::add_resources`] does.
    pub fn put_added_resources(
        &mut self,
        game: &GameInstance,
        label: &str,
        resources: &[AddedResourceEdit],
    ) -> Result<Option<u64>> {
        let planned = self.plan_put(game, label, resources)?;
        if planned.is_empty() {
            return Ok(None);
        }
        self.commit(label, planned, Vec::new()).map(Some)
    }

    /// The edits of [`Self::put_added_resources`].
    fn plan_put(
        &mut self,
        game: &GameInstance,
        label: &str,
        resources: &[AddedResourceEdit],
    ) -> Result<Vec<Edit>> {
        let mut planned = Vec::new();
        let mut seen = HashSet::new();
        self.check_snapshot(game)?;
        let mut layouts: BTreeMap<String, Option<StreamLayout>> = BTreeMap::new();
        for AddedResourceEdit { resource, order } in resources {
            let key = ResourceKey {
                stream: key::normalize_stream(&resource.stream),
                type_id: resource.header.type_id,
                ids: resource.header.ids,
            };
            if !seen.insert(key.clone()) {
                return Err(Error::InvalidArgument(format!("{key} is edited twice")));
            }
            let before = self.state.get(&key).cloned();
            if before.as_ref().is_some_and(|c| !c.is_added()) {
                return Err(Error::InvalidArgument(format!(
                    "{key} is a resource of the game the workspace replaces, not one it adds"
                )));
            }
            self.check_addition(game, &mut layouts, &key, resource.before.as_ref())?;
            let after = Change {
                key: key.clone(),
                payload: self.store.put(&resource.data)?,
                original: Blob::of(&[]),
                storage: resource.storage,
                label: label.to_owned(),
                added: Some(Added {
                    mem_policy: resource.header.mem_policy,
                    alignment: resource.header.alignment,
                    before: resource.before.clone(),
                    order: *order,
                }),
                made_on: None,
                removed: false,
            };
            if before.as_ref().is_some_and(|b| {
                b.payload == after.payload && b.storage == after.storage && b.added == after.added
            }) {
                continue;
            }
            planned.push(Edit {
                key,
                before,
                after: Some(after),
            });
        }
        Ok(planned)
    }

    /// Records a new stream as [`Self::add_stream`] does, or gives a stream
    /// the workspace created the description `stream` (its resources stay).
    /// `None` when the workspace has the stream like this already (the
    /// label aside).
    pub fn put_stream(&mut self, game: &GameInstance, stream: NewStream) -> Result<Option<u64>> {
        let name = key::normalize_stream(&stream.name);
        let Some(current) = self.new_streams.get(&name).cloned() else {
            return self.add_stream(game, stream).map(Some);
        };
        let stream = self.checked_stream(game, stream, Some(&current))?;
        let same = NewStream {
            label: current.label.clone(),
            ..stream.clone()
        } == current;
        if same {
            return Ok(None);
        }
        let label = stream.label.clone();
        let edit = StreamEdit {
            name,
            before: Some(current),
            after: Some(stream),
        };
        self.commit(&label, Vec::new(), vec![edit]).map(Some)
    }

    /// Records a new stream as one undoable operation; [`Self::apply`]
    /// creates the file and adds it to the tables of contents `stream.tocs`.
    pub fn add_stream(&mut self, game: &GameInstance, stream: NewStream) -> Result<u64> {
        let stream = self.checked_stream(game, stream, None)?;
        let label = stream.label.clone();
        let edit = StreamEdit {
            name: stream.name.clone(),
            before: None,
            after: Some(stream),
        };
        self.commit(&label, Vec::new(), vec![edit])
    }

    /// `stream` with its names normalised and a label, after the checks of
    /// a new stream: a name no stream has, a hash no stream of its tables
    /// of contents has, tables that list its parents. `replaces` is the
    /// stream of that name the workspace created, when its description is
    /// only changed: its own name and hash are not taken then.
    fn checked_stream(
        &self,
        game: &GameInstance,
        stream: NewStream,
        replaces: Option<&NewStream>,
    ) -> Result<NewStream> {
        self.check_snapshot(game)?;
        let mut stream = stream;
        stream.name = key::normalize_stream(&stream.name);
        stream.parent = key::normalize_stream(&stream.parent);
        for parent in stream.toc_parents.values_mut() {
            *parent = key::normalize_stream(parent);
        }
        if stream.name.is_empty()
            || stream.name.contains("..")
            || stream.name.starts_with('/')
            || stream.name.contains(':')
        {
            return Err(Error::InvalidArgument(format!(
                "bad stream name {:?}",
                stream.name
            )));
        }
        if replaces.is_none()
            && (game.find_stream(&stream.name).is_some()
                || game.root().join(stream.rel_path()).exists()
                || self.new_streams.contains_key(&stream.name))
        {
            return Err(Error::InvalidArgument(format!(
                "stream {} already exists",
                stream.name
            )));
        }
        if stream.hash == 0 {
            return Err(Error::InvalidArgument(
                "a new stream needs a non-zero hash".into(),
            ));
        }
        if stream.tocs.is_empty() {
            return Err(Error::InvalidArgument(format!(
                "no table of contents lists {}",
                stream.parent
            )));
        }
        for rel in &stream.tocs {
            let index = game
                .tocs()
                .iter()
                .position(|t| t.rel_path.eq_ignore_ascii_case(rel))
                .ok_or_else(|| Error::InvalidArgument(format!("no table of contents {rel}")))?;
            let table = game.load_toc(index)?;
            let parent = stream.parent_in(rel);
            // A stream of the workspace may depend on another new one.
            let new_parent = parent != stream.name
                && self
                    .new_streams
                    .get(parent)
                    .is_some_and(|p| p.tocs.iter().any(|t| t.eq_ignore_ascii_case(rel)));
            if table.find_file(parent).is_none() && !new_parent {
                return Err(Error::InvalidArgument(format!(
                    "{rel} does not list {parent}"
                )));
            }
            // Its own entry is there once the workspace was applied.
            if replaces.is_none_or(|r| r.hash != stream.hash)
                && table.names.iter().any(|n| n.hash == stream.hash)
            {
                return Err(Error::InvalidArgument(format!(
                    "{rel} already has a stream with hash {:08x}",
                    stream.hash
                )));
            }
        }
        if stream.label.is_empty() {
            stream.label = format!("Add stream {}", stream.name);
        }
        Ok(stream)
    }

    /// Removes a new stream and every resource added to it, as one undoable operation.
    pub fn remove_stream(&mut self, name: &str) -> Result<bool> {
        let name = key::normalize_stream(name);
        let Some(stream) = self.new_streams.get(&name).cloned() else {
            return Ok(false);
        };
        if let Some(child) = self.new_streams.values().find(|s| {
            s.name != name
                && s.tocs
                    .iter()
                    .any(|toc| s.parent_in(toc).eq_ignore_ascii_case(&name))
        }) {
            return Err(Error::InvalidArgument(format!(
                "the new stream {} depends on {name}: remove it first",
                child.name
            )));
        }
        let edits = self
            .state
            .values()
            .filter(|c| c.key.stream == name)
            .map(|c| Edit {
                key: c.key.clone(),
                before: Some(c.clone()),
                after: None,
            })
            .collect();
        let label = format!("Remove stream {name}");
        self.commit(
            &label,
            edits,
            vec![StreamEdit {
                name,
                before: Some(stream),
                after: None,
            }],
        )?;
        Ok(true)
    }

    /// The identifiers in use by the game and by resources added in the
    /// workspace; new ids must avoid them.
    pub fn used_ids(&self, index: &crate::game::ResourceIndex) -> crate::create::UsedIds {
        let mut used = match &self.batch {
            Some(batch) => batch.stock_ids(index),
            None => crate::create::UsedIds::from_index(index),
        };
        for change in self.state.values().filter(|c| c.is_added()) {
            used.insert(&change.key.ids);
        }
        used
    }

    /// Records a texture imported from a picture file (its format is taken
    /// from its contents, [`crate::resource::picture`]); both resources of
    /// the texture change in one operation. Returns the new texture.
    pub fn import_texture(
        &mut self,
        game: &GameInstance,
        stream_index: usize,
        pair: TexturePair,
        image: &[u8],
        _is_png: bool,
    ) -> Result<Texture> {
        self.import_texture_as(game, stream_index, pair, image, None)
    }

    /// [`Self::import_texture`] for a texture that is used for something else
    /// than the old one: `purpose` gives it another pixel format.
    pub fn import_texture_as(
        &mut self,
        game: &GameInstance,
        stream_index: usize,
        pair: TexturePair,
        image: &[u8],
        purpose: Option<Purpose>,
    ) -> Result<Texture> {
        let stream = game.open_stream(stream_index)?;
        let original = Texture::load(stream.data(), stream.layout(), pair)?;
        drop(stream);
        let replacement = texture::from_file(&original.header, image, purpose)?;
        let label = format!("Import texture {}", replacement.header.name);
        self.set_resources(
            game,
            &label,
            stream_index,
            &[
                ResourceEdit {
                    index: pair.header,
                    data: replacement.header.to_bytes()?,
                    storage: StorageChoice::Keep,
                },
                ResourceEdit {
                    index: pair.data,
                    data: replacement.data.clone(),
                    storage: StorageChoice::Keep,
                },
            ],
        )?;
        Ok(replacement)
    }

    /// Data of resource `index` of stream `stream_index` as the workspace
    /// has it: the recorded change, or the data of the game without this
    /// workspace's changes. Edits should start from this so they build on
    /// earlier edits.
    ///
    /// The game without this workspace's changes is the game **as it is**,
    /// with the mods the mod manager has written into it: an edit is made on
    /// what the editor shows, so a mod made on top of another one adds to
    /// its objects and strings instead of putting the unmodified ones back
    /// (the mods it is made on become its dependencies, `mods::made_on`).
    /// Only a stream this workspace itself wrote is read from its original:
    /// its file may still hold a change that was removed since. The mods
    /// are not in the game then — a workspace and the mod manager do not
    /// hold the game files together.
    pub fn current_data(
        &self,
        game: &GameInstance,
        stream_index: usize,
        index: usize,
    ) -> Result<Vec<u8>> {
        let file = stream_file(game, stream_index)?;
        self.check_snapshot(game)?;
        let stream = game.open_stream(stream_index)?;
        let resource = stream.layout().resources.get(index).ok_or_else(|| {
            Error::InvalidArgument(format!("{} has no resource {index}", file.stream_name()))
        })?;
        let key = ResourceKey::new(&file.stream_name(), &resource.header);
        if let Some(data) = self.data(&key)? {
            return Ok(data);
        }
        if !self.wrote_stream(&key.stream) {
            return stream.resource_data(index);
        }
        let original = StreamFile::open(game.original_path(file))?;
        let index = key.find_in(original.layout()).ok_or_else(|| {
            Error::InvalidArgument(format!("{key} is not in the original stream"))
        })?;
        original.resource_data(index)
    }

    /// Whether the file of stream `name` in the game is one this workspace
    /// wrote (or was writing): its data is then not what the game gives
    /// without the workspace, which is read from the original.
    pub(crate) fn wrote_stream(&self, name: &str) -> bool {
        self.applied.streams.get(name).is_some_and(|record| {
            !record.resources.is_empty()
                || record.in_flight.is_some()
                || record.new_stream.is_some()
        })
    }

    /// The resources of the game files this workspace wrote, with whether it
    /// added them: the files hold its data, not the original.
    pub(crate) fn written_resources(&self) -> impl Iterator<Item = (&ResourceKey, bool)> {
        self.applied
            .streams
            .values()
            .flat_map(|record| record.resources.keys())
            .map(|key| {
                let recipe = self.applied.recipes.get(key);
                (key, recipe.is_some_and(|r| r.added.is_some()))
            })
    }

    /// The streams this workspace created in the game folder.
    pub(crate) fn written_new_streams(&self) -> impl Iterator<Item = &str> {
        self.applied
            .streams
            .iter()
            .filter(|(_, record)| record.new_stream.is_some())
            .map(|(name, _)| name.as_str())
    }

    /// Records new data for one resource as one undoable operation labelled
    /// `label`, keeping its storage. Returns whether anything changed.
    pub fn set_resource(
        &mut self,
        game: &GameInstance,
        stream_index: usize,
        index: usize,
        data: Vec<u8>,
        label: &str,
    ) -> Result<bool> {
        let edit = ResourceEdit {
            index,
            data,
            storage: StorageChoice::Keep,
        };
        Ok(self
            .set_resources(game, label, stream_index, &[edit])?
            .is_some())
    }

    /// Records an edited string table. Returns whether anything changed.
    pub fn set_string_table(
        &mut self,
        game: &GameInstance,
        stream_index: usize,
        index: usize,
        table: &StringTable,
    ) -> Result<bool> {
        let file = stream_file(game, stream_index)?;
        let label = format!("Edit strings in {}", file.stream_name());
        Ok(self
            .set_resources(
                game,
                &label,
                stream_index,
                &[ResourceEdit {
                    index,
                    data: table.to_bytes()?,
                    storage: StorageChoice::Keep,
                }],
            )?
            .is_some())
    }

    /// Removes the changes of `keys` and the texts kept for them from the
    /// workspace as one undoable operation. The game is not touched until [`Self::apply`].
    /// Returns whether anything changed.
    pub fn revert(&mut self, keys: &[ResourceKey], label: &str) -> Result<bool> {
        let mut edits = Vec::new();
        let mut texts = Vec::new();
        for key in keys.iter().collect::<BTreeSet<_>>() {
            texts.extend(self.sources.get(key).map(forgotten));
            if let Some(change) = self.state.get(key) {
                edits.push(Edit {
                    key: key.clone(),
                    before: Some(change.clone()),
                    after: None,
                });
            }
        }
        if edits.is_empty() && texts.is_empty() {
            return Ok(false);
        }
        self.commit_all(label, edits, Vec::new(), Vec::new(), texts)?;
        Ok(true)
    }

    /// Removes every change and every new stream from the workspace as one
    /// undoable operation.
    pub fn revert_all(&mut self) -> Result<bool> {
        let edits: Vec<Edit> = self
            .state
            .values()
            .map(|c| Edit {
                key: c.key.clone(),
                before: Some(c.clone()),
                after: None,
            })
            .collect();
        let stream_edits: Vec<StreamEdit> = self
            .new_streams
            .values()
            .map(|s| StreamEdit {
                name: s.name.clone(),
                before: Some(s.clone()),
                after: None,
            })
            .collect();
        let file_edits: Vec<FileEdit> = self
            .files
            .values()
            .map(|c| FileEdit {
                key: c.key.clone(),
                before: Some(c.clone()),
                after: None,
            })
            .collect();
        let texts: Vec<SourceEdit> = self.sources.values().map(forgotten).collect();
        if edits.is_empty() && stream_edits.is_empty() && file_edits.is_empty() && texts.is_empty()
        {
            return Ok(false);
        }
        self.commit_all("Revert all changes", edits, stream_edits, file_edits, texts)?;
        Ok(true)
    }

    /// Undoes the last operation. Returns its label, or `None` when there is nothing to undo.
    pub fn undo(&mut self) -> Result<Option<String>> {
        let Some(i) = self.log.head.checked_sub(1) else {
            return Ok(None);
        };
        self.move_to_head(i)?;
        Ok(Some(self.log.operations[i].label.clone()))
    }

    /// Takes the last operation in effect back, in memory.
    fn step_back(&mut self) {
        self.log.head -= 1;
        apply_edits(
            &mut self.state,
            &mut self.new_streams,
            &mut self.files,
            &mut self.sources,
            &self.log.operations[self.log.head],
            false,
        );
    }

    /// Redoes the next undone operation. Returns its label, or `None` when there is nothing to redo.
    pub fn redo(&mut self) -> Result<Option<String>> {
        let i = self.log.head;
        if i == self.log.operations.len() {
            return Ok(None);
        }
        self.move_to_head(i + 1)?;
        Ok(Some(self.log.operations[i].label.clone()))
    }

    /// Undoes or redoes whole groups until `head` operations are in effect.
    /// The entire move is saved once, preserving the redo branch. Returns the
    /// number of groups traversed. A failed save leaves the original position.
    pub fn move_to_head(&mut self, head: usize) -> Result<usize> {
        if head > self.log.operations.len() {
            return Err(Error::InvalidArgument(format!(
                "cannot move to {head}: only {} operations in history",
                self.log.operations.len()
            )));
        }
        let steps = self.log.head.abs_diff(head);
        if steps == 0 {
            return Ok(0);
        }
        self.check_not_changed_on_disk()?;
        self.recording(|ws| {
            while ws.log.head > head {
                ws.step_back();
            }
            while ws.log.head < head {
                apply_edits(
                    &mut ws.state,
                    &mut ws.new_streams,
                    &mut ws.files,
                    &mut ws.sources,
                    &ws.log.operations[ws.log.head],
                    true,
                );
                ws.log.head += 1;
            }
            ws.save()
        })?;
        Ok(steps)
    }

    /// Makes `change` with the workspace in memory and on disk, or, when it
    /// fails, leaves both as they were. In a batch the whole batch is the
    /// unit: [`Self::end_batch`] puts its operations back.
    fn recording<T>(&mut self, change: impl FnOnce(&mut Self) -> Result<T>) -> Result<T> {
        if self.batch.is_some() {
            return change(self);
        }
        self.settle()?;
        let before = self.memory();
        change(self).inspect_err(|_| self.take_back(before))
    }

    fn memory(&self) -> Memory {
        Memory {
            state: self.state.clone(),
            new_streams: self.new_streams.clone(),
            files: self.files.clone(),
            sources: self.sources.clone(),
            log: self.log.clone(),
            replaced: self.replaced.clone(),
        }
    }

    /// Goes back to `before` after a change that was not saved.
    fn take_back(&mut self, before: Memory) {
        self.state = before.state;
        self.new_streams = before.new_streams;
        self.files = before.files;
        self.sources = before.sources;
        self.log = before.log;
        self.replaced = before.replaced;
        // When this fails too, the next change does it.
        let _ = self.settle();
    }

    /// Writes the log as it is in memory when the one on disk is of an
    /// operation that was not made ([`Self::unsettled`]).
    fn settle(&mut self) -> Result<()> {
        if self.unsettled {
            write_json(&self.dir.join(LOG_FILE), &self.log)?;
            self.unsettled = false;
        }
        Ok(())
    }

    /// Joins the operations made since the history had `since` operations in
    /// effect ([`Self::head`]) into one undoable operation named `label`, as
    /// if they had been recorded together; operations undone since then are
    /// dropped. A task made of several recording steps (a wizard) ends with
    /// this. Returns the sequence number of the joined operation, or `None`
    /// when the operations cancel out (they are then removed).
    pub fn squash(&mut self, since: usize, label: &str) -> Result<Option<u64>> {
        let head = self.log.head;
        if since > head {
            return Err(Error::InvalidArgument(format!(
                "cannot join operations since {since}: only {head} are in effect"
            )));
        }
        if since == head {
            return Ok(None);
        }
        self.check_not_changed_on_disk()?;
        let seq = self.recording(|ws| ws.join_since(since, label))?;
        self.tidy();
        Ok(seq)
    }

    fn join_since(&mut self, since: usize, label: &str) -> Result<Option<u64>> {
        let head = self.log.head;
        let ops = &self.log.operations[since..head];
        let seq = ops.last().map_or(0, |op| op.seq);
        let relabel = |change: &mut Option<Change>| {
            if let Some(c) = change {
                c.label = label.to_owned();
            }
        };
        let mut edits: Vec<Edit> = Vec::new();
        let mut stream_edits: Vec<StreamEdit> = Vec::new();
        let mut file_edits: Vec<FileEdit> = Vec::new();
        let mut source_edits: Vec<SourceEdit> = Vec::new();
        // Where each key's edit is, so that thousands of operations join in
        // linear time.
        let mut at: HashMap<&ResourceKey, usize> = HashMap::new();
        let mut stream_at: HashMap<&str, usize> = HashMap::new();
        let mut file_at: HashMap<&FileKey, usize> = HashMap::new();
        let mut source_at: HashMap<&ResourceKey, usize> = HashMap::new();
        for op in ops {
            for edit in &op.edits {
                match at.get(&edit.key) {
                    Some(&i) => edits[i].after = edit.after.clone(),
                    None => {
                        at.insert(&edit.key, edits.len());
                        edits.push(edit.clone());
                    }
                }
            }
            for edit in &op.stream_edits {
                match stream_at.get(edit.name.as_str()) {
                    Some(&i) => stream_edits[i].after = edit.after.clone(),
                    None => {
                        stream_at.insert(&edit.name, stream_edits.len());
                        stream_edits.push(edit.clone());
                    }
                }
            }
            for edit in &op.file_edits {
                match file_at.get(&edit.key) {
                    Some(&i) => file_edits[i].after = edit.after.clone(),
                    None => {
                        file_at.insert(&edit.key, file_edits.len());
                        file_edits.push(edit.clone());
                    }
                }
            }
        }
        for edit in ops.iter().flat_map(|op| &op.source_edits) {
            match source_at.get(&edit.key) {
                Some(&i) => source_edits[i].after = edit.after.clone(),
                None => {
                    source_at.insert(&edit.key, source_edits.len());
                    source_edits.push(edit.clone());
                }
            }
        }
        source_edits.retain(|e| e.before != e.after);
        // What ends where it started is no edit.
        let same_change = |a: &Option<Change>, b: &Option<Change>| match (a, b) {
            (None, None) => true,
            (Some(a), Some(b)) => {
                a.payload == b.payload
                    && a.storage == b.storage
                    && a.added == b.added
                    && a.made_on == b.made_on
                    && a.removed == b.removed
            }
            _ => false,
        };
        for edit in edits.iter().filter(|e| same_change(&e.before, &e.after)) {
            // Back to how it was, with the label it had.
            if let Some(before) = &edit.before {
                self.state.insert(edit.key.clone(), before.clone());
            }
        }
        edits.retain(|e| !same_change(&e.before, &e.after));
        stream_edits.retain(|e| {
            let strip = |s: &Option<NewStream>| {
                s.clone().map(|mut s| {
                    s.label.clear();
                    s
                })
            };
            strip(&e.before) != strip(&e.after)
        });
        file_edits.retain(|e| match (&e.before, &e.after) {
            (None, None) => false,
            (Some(a), Some(b)) => a.payload != b.payload,
            _ => true,
        });
        for edit in &mut edits {
            relabel(&mut edit.after);
            if let Some(after) = &edit.after {
                self.state.insert(edit.key.clone(), after.clone());
            }
        }
        for edit in &mut stream_edits {
            if let Some(after) = &mut edit.after {
                after.label = label.to_owned();
                self.new_streams.insert(edit.name.clone(), after.clone());
            }
        }
        for edit in &mut file_edits {
            if let Some(after) = &mut edit.after {
                after.label = label.to_owned();
                self.files.insert(edit.key.clone(), after.clone());
            }
        }
        self.log.operations.truncate(since);
        let result = if edits.is_empty()
            && stream_edits.is_empty()
            && file_edits.is_empty()
            && source_edits.is_empty()
        {
            // Nothing was done: what could be redone before can be again.
            self.log.head = since;
            let redo = self.replaced_at(since);
            self.log.operations.extend(redo);
            None
        } else {
            self.log.operations.push(Operation {
                seq,
                time: std::time::SystemTime::now()
                    .duration_since(std::time::UNIX_EPOCH)
                    .map_or(0, |d| d.as_secs()),
                label: label.to_owned(),
                edits,
                stream_edits,
                file_edits,
                source_edits,
            });
            self.log.head = self.log.operations.len();
            Some(seq)
        };
        self.save()?;
        Ok(result)
    }

    /// The operations that could be redone before the one at `head` was made.
    fn replaced_at(&mut self, head: usize) -> Vec<Operation> {
        match self.replaced.take_if(|r| r.head >= head) {
            Some(replaced) if replaced.head == head => replaced.operations,
            _ => Vec::new(),
        }
    }

    /// Undoes and forgets every operation made since the history had `since`
    /// operations in effect: a task that was given up leaves nothing to
    /// redo. What could be redone before the task can be again. When no
    /// operation is in effect since, nothing changes. Returns whether
    /// anything was undone.
    pub fn rollback(&mut self, since: usize) -> Result<bool> {
        if since > self.log.head {
            return Err(Error::InvalidArgument(format!(
                "cannot roll back to {since}: only {} operations are in effect",
                self.log.head
            )));
        }
        if since == self.log.head {
            return Ok(false);
        }
        self.check_not_changed_on_disk()?;
        self.recording(|ws| {
            while ws.log.head > since {
                ws.step_back();
            }
            ws.log.operations.truncate(since);
            let redo = ws.replaced_at(since);
            ws.log.operations.extend(redo);
            ws.save()
        })?;
        self.tidy();
        Ok(true)
    }

    fn history_cut(&self, keep: usize) -> Result<usize> {
        if self.batch.is_some() {
            return Err(Error::InvalidArgument(
                "the history cannot be shortened while a batch is recorded".into(),
            ));
        }
        if crate::project::variants::is_open_in(&self.dir) {
            return Err(Error::InvalidArgument(
                "a variant of the project is open for editing, and the history holds the mod \
                 without it; save or close the variant first"
                    .into(),
            ));
        }
        Ok(self.log.head.saturating_sub(keep))
    }

    /// Estimate the consequences of shortening undo history. Includes
    /// orphaned payloads. Redo, original data, and the current state remain
    /// live. No files are changed, even for an in-memory workspace.
    pub fn preview_forget_history(&self, keep: usize) -> Result<Forgotten> {
        let operations = self.history_cut(keep)?;
        if self.saved {
            self.check_not_changed_on_disk()?;
        }
        let retained = self
            .blobs_after(operations)
            .into_iter()
            .map(|b| b.sha256.as_str())
            .collect();
        let (payloads, bytes) = self.store.unused(&retained, false)?;
        Ok(Forgotten {
            operations,
            payloads,
            bytes,
        })
    }

    /// Forgets the operations in effect but the last `keep`: their changes
    /// stay, they can no longer be undone, and the data only they referred
    /// to is deleted. What can be redone stays. Refused in a batch.
    pub fn forget_history(&mut self, keep: usize) -> Result<Forgotten> {
        let operations = self.history_cut(keep)?;
        let size = self.store.size();
        if self.saved {
            self.check_not_changed_on_disk()?;
            self.recording(|ws| {
                ws.log.operations.drain(..operations);
                ws.log.head -= operations;
                ws.replaced = None;
                ws.save()
            })?;
        }
        Ok(Forgotten {
            operations,
            payloads: self.collect_garbage()?,
            bytes: size.saturating_sub(self.store.size()),
        })
    }

    /// Avoid stealing the caller's batch when grouping a large edit.
    pub(crate) fn batching(&self) -> bool {
        self.batch.is_some()
    }

    /// Opens a batch: the operations recorded until [`Self::end_batch`]
    /// are kept in memory and written with one write of the log and the
    /// manifest instead of one per operation (a build of a project of
    /// thousands of files). Payloads are written as usual; when the batch
    /// never ends (an error, a crash), the workspace on disk stays as it was
    /// before the batch, with everything it could undo and redo, and the
    /// payloads the batch wrote are collected as garbage later.
    pub fn begin_batch(&mut self) -> Result<()> {
        if self.saved {
            self.check_not_changed_on_disk()?;
        }
        self.settle()?;
        self.batch = Some(Batch {
            stock: Default::default(),
            material_names: Default::default(),
            before: self.memory(),
            changed: false,
            saved: self.saved,
        });
        Ok(())
    }

    /// Ends the batch of [`Self::begin_batch`] and writes what it recorded.
    /// When that fails, or the task was cancelled ([`crate::work`]), none of
    /// its operations is made.
    pub fn end_batch(&mut self) -> Result<()> {
        let Some(batch) = self.batch.take().filter(|b| b.changed) else {
            return Ok(());
        };
        if let Err(error) = crate::work::check().and_then(|()| self.save()) {
            self.drop_batch(batch);
            return Err(error);
        }
        self.tidy();
        Ok(())
    }

    /// Drops the batch of [`Self::begin_batch`]: the workspace is as it was
    /// before it, in memory and on disk.
    pub fn cancel_batch(&mut self) {
        if let Some(batch) = self.batch.take() {
            self.drop_batch(batch);
        }
    }

    fn drop_batch(&mut self, batch: Batch) {
        self.take_back(batch.before);
        if batch.saved {
            self.tidy();
        } else if self.saved {
            // The folder its first operation made, before the manifest.
            let _ = fs::remove_dir_all(self.dir.join(PAYLOAD_DIR));
            let _ = fs::remove_file(self.applied_path());
            let _ = fs::remove_dir(&self.dir);
            self.store = PayloadStore::staged(self.dir.join(PAYLOAD_DIR));
            self.saved = false;
        }
    }

    /// A copy to read while a task works on the workspace itself (the
    /// editor shows the edits as they were meanwhile). It is not for
    /// recording: what it would write replaces what the task wrote.
    pub fn reader(&self) -> Self {
        self.clone()
    }

    fn commit(
        &mut self,
        label: &str,
        edits: Vec<Edit>,
        stream_edits: Vec<StreamEdit>,
    ) -> Result<u64> {
        self.commit_all(label, edits, stream_edits, Vec::new(), Vec::new())
    }

    fn commit_all(
        &mut self,
        label: &str,
        edits: Vec<Edit>,
        stream_edits: Vec<StreamEdit>,
        file_edits: Vec<FileEdit>,
        source_edits: Vec<SourceEdit>,
    ) -> Result<u64> {
        crate::work::check()?;
        if self.saved {
            self.check_not_changed_on_disk()?;
        } else {
            self.write_new()?;
        }
        let replaced = |ws: &Self| Some(ws.replaced.as_ref()?.operations.first()?.seq);
        let before = replaced(self);
        let seq =
            self.recording(|ws| ws.record(label, edits, stream_edits, file_edits, source_edits))?;
        if before.is_some() && before != replaced(self) {
            self.tidy();
        }
        Ok(seq)
    }

    fn record(
        &mut self,
        label: &str,
        edits: Vec<Edit>,
        stream_edits: Vec<StreamEdit>,
        file_edits: Vec<FileEdit>,
        mut source_edits: Vec<SourceEdit>,
    ) -> Result<u64> {
        // The text of a resource that is no more goes with it.
        for edit in &edits {
            let gone = match (&edit.before, &edit.after) {
                (_, Some(after)) => after.removed,
                (before, None) => before.as_ref().is_some_and(Change::is_added),
            };
            if gone
                && let Some(text) = self.sources.get(&edit.key)
                && !source_edits.iter().any(|e| e.key == edit.key)
            {
                source_edits.push(forgotten(text));
            }
        }
        let head = self.log.head;
        let undone = self.log.operations.split_off(head);
        if !undone.is_empty() {
            self.replaced = Some(Replaced {
                head,
                operations: undone,
            });
        } else if self.replaced.as_ref().is_some_and(|r| r.head > head) {
            self.replaced = None;
        }
        let seq = self.log.next_seq.max(1);
        self.log.next_seq = seq + 1;
        let op = Operation {
            seq,
            time: std::time::SystemTime::now()
                .duration_since(std::time::UNIX_EPOCH)
                .map_or(0, |d| d.as_secs()),
            label: label.to_owned(),
            edits,
            stream_edits,
            file_edits,
            source_edits,
        };
        apply_edits(
            &mut self.state,
            &mut self.new_streams,
            &mut self.files,
            &mut self.sources,
            &op,
            true,
        );
        self.log.operations.push(op);
        self.log.head = self.log.operations.len();
        self.save()?;
        Ok(seq)
    }

    /// [`Self::collect_garbage`] after a change that is saved: that is done
    /// whether or not the data nobody needs could be deleted.
    fn tidy(&self) {
        let _ = self.collect_garbage();
    }

    /// Removes payloads that nothing refers to any more. Returns how many
    /// were removed. While the log and the manifest on disk are not those in
    /// memory (in a batch), nothing is removed: they may name them.
    pub fn collect_garbage(&self) -> Result<usize> {
        if self.batch.is_some() || self.unsettled {
            return Ok(0);
        }
        crate::atomic::remove_leftovers(&self.dir, store::LEFTOVER_AGE);
        let mut keep: HashSet<&str> = self.blobs().iter().map(|b| b.sha256.as_str()).collect();
        // What a rollback can bring back, with the data it was made from.
        for op in self.replaced.iter().flat_map(|r| &r.operations) {
            for change in op
                .edits
                .iter()
                .flat_map(|e| e.before.iter().chain(&e.after))
            {
                keep.insert(&change.payload.sha256);
                keep.insert(&change.original.sha256);
                keep.extend(change.made_on.iter().map(|b| b.sha256.as_str()));
            }
            for edit in &op.file_edits {
                let changes = edit.before.iter().chain(&edit.after);
                keep.extend(changes.map(|c| c.payload.sha256.as_str()));
            }
            for edit in &op.source_edits {
                let texts = edit.before.iter().chain(&edit.after);
                keep.extend(texts.map(|s| s.text.sha256.as_str()));
            }
        }
        self.store.retain(&keep)
    }

    /// Every payload the changes and the history name, each once.
    pub(crate) fn blobs(&self) -> Vec<&Blob> {
        self.blobs_after(0)
    }

    fn blobs_after(&self, skipped: usize) -> Vec<&Blob> {
        let retained = &self.log.operations[skipped..];
        let edits = retained.iter().flat_map(|op| &op.edits);
        let logged = edits.flat_map(|edit| edit.before.iter().chain(&edit.after));
        let changes = self.state.values().chain(logged).flat_map(|change| {
            [&change.payload, &change.original]
                .into_iter()
                .chain(&change.made_on)
        });
        let file_edits = retained.iter().flat_map(|op| &op.file_edits);
        let logged_files = file_edits.flat_map(|edit| edit.before.iter().chain(&edit.after));
        let files = self.files.values().chain(logged_files).map(|c| &c.payload);
        let source_edits = retained.iter().flat_map(|op| &op.source_edits);
        let logged_texts = source_edits.flat_map(|edit| edit.before.iter().chain(&edit.after));
        let texts = self.sources.values().chain(logged_texts).map(|s| &s.text);
        let mut seen = HashSet::new();
        changes
            .chain(files)
            .chain(texts)
            .filter(|blob| seen.insert(blob.sha256.as_str()))
            .collect()
    }

    pub(crate) fn check_not_changed_on_disk(&self) -> Result<()> {
        // Checked when the batch began; the batch holds the workspace.
        if self.batch.is_some() {
            return Ok(());
        }
        let path = self.dir.join(MANIFEST_FILE);
        let on_disk: Manifest = read_json(&path)?;
        if on_disk.revision != self.manifest.revision {
            return Err(Error::InvalidArgument(format!(
                "the workspace in {} was changed by another program; reopen it",
                self.dir.display()
            )));
        }
        Ok(())
    }

    /// Writes the log, then the manifest (once a batch ends, when one is
    /// open). Both are on disk under temporary names before the first one is
    /// put in place. The caller puts the memory back when it fails
    /// ([`Self::recording`]).
    fn save(&mut self) -> Result<()> {
        if let Some(batch) = &mut self.batch {
            batch.changed = true;
            return Ok(());
        }
        let logged = self.log.operations.iter().flat_map(|op| &op.edits);
        let removes = self
            .state
            .values()
            .chain(logged.flat_map(|e| e.before.iter().chain(&e.after)))
            .any(|c| c.removed);
        let texts = !self.sources.is_empty()
            || self
                .log
                .operations
                .iter()
                .any(|op| !op.source_edits.is_empty());
        let manifest = Manifest {
            version: match (
                self.manifest.game.database_sha256.is_empty(),
                texts,
                removes,
            ) {
                (false, _, _) => DATABASE_VERSION,
                (_, true, _) => SOURCES_VERSION,
                (_, false, true) => REMOVING_VERSION,
                (_, false, false) => VERSION,
            },
            revision: self.manifest.revision + 1,
            log_seq: self
                .log
                .head
                .checked_sub(1)
                .map_or(0, |i| self.log.operations[i].seq),
            resources: self.state.values().cloned().collect(),
            streams: self.new_streams.values().cloned().collect(),
            files: self.files.values().cloned().collect(),
            sources: self.sources.values().cloned().collect(),
            ..self.manifest.clone()
        };
        let log = stage_json(&self.dir.join(LOG_FILE), &self.log)?;
        let staged = stage_json(&self.dir.join(MANIFEST_FILE), &manifest)?;
        log.commit()?;
        #[cfg(test)]
        let staged = match tests::FAIL_MANIFEST.take() {
            false => staged,
            true => {
                self.unsettled = true;
                let error = std::io::Error::other("simulated failure");
                return Err(Error::io(self.dir.join(MANIFEST_FILE), error));
            }
        };
        self.unsettled = true;
        staged.commit()?;
        self.unsettled = false;
        self.manifest = manifest;
        Ok(())
    }

    fn save_applied(&self) -> Result<()> {
        self.applied.save(&self.applied_path())
    }

    fn applied_path(&self) -> PathBuf {
        self.dir.join(APPLIED_FILE)
    }

    // ------------------------------------------------------------------ diff

    /// Every change with its sizes.
    pub fn diff(&self) -> Vec<DiffEntry> {
        self.state
            .values()
            .map(|c| DiffEntry {
                key: c.key.clone(),
                label: c.label.clone(),
                original_size: c.original.size,
                new_size: c.new_size(),
                added: c.is_added(),
                removed: c.removed,
            })
            .collect()
    }

    /// Byte-level and type-aware comparison of one change.
    pub fn detail(&self, key: &ResourceKey) -> Result<Option<ChangeDetail>> {
        let Some(change) = self.state.get(key) else {
            return Ok(None);
        };
        let old = self.store.get(&change.original)?;
        if change.removed {
            return Ok(Some(ChangeDetail {
                bytes: diff::byte_diff(&old, &[]),
                semantic: None,
            }));
        }
        let new = self.store.get(&change.payload)?;
        Ok(Some(ChangeDetail {
            bytes: diff::byte_diff(&old, &new),
            semantic: diff::semantic_diff(key.type_id, &old, &new),
        }))
    }

    // ------------------------------------------------------------ game state

    /// Changes grouped by stream name. New streams are present even when
    /// nothing is added to them.
    fn desired(&self) -> BTreeMap<String, Vec<&Change>> {
        let mut by_stream: BTreeMap<String, Vec<&Change>> = BTreeMap::new();
        for name in self.new_streams.keys() {
            by_stream.entry(name.clone()).or_default();
        }
        for change in self.state.values() {
            by_stream
                .entry(change.key.stream.clone())
                .or_default()
                .push(change);
        }
        by_stream
    }

    /// Compares the workspace with the game files.
    pub fn status(&self, game: &GameInstance) -> Result<Status> {
        let on_disk;
        let game = if game.has_staged() {
            on_disk = game.on_disk();
            &on_disk
        } else {
            game
        };
        let applied = self.applied_now()?;
        let deploy = applied.status_with(game, &self.desired(), &self.new_streams)?;
        let files = files::status(game, &applied, &self.files)?;
        let wanted: BTreeSet<String> = self
            .files
            .keys()
            .map(|k| match k {
                FileKey::Loose(path) => path.clone(),
                FileKey::Archive(_) => String::new(),
            })
            .collect();
        let mut pending_file_reverts = Vec::new();
        for (path, record) in &applied.files {
            let unwanted = match record.original.is_none() {
                true => !self.files.keys().any(|k| matches!(k, FileKey::Archive(_))),
                false => !wanted.contains(path),
            };
            if unwanted && files::is_held(game.root(), path, record)? {
                pending_file_reverts.push(path.clone());
            }
        }
        Ok(Status {
            fingerprint_matches: GameFingerprint::of(game)? == self.manifest.game,
            streams: deploy.streams,
            changes: deploy.changes,
            pending_reverts: deploy.pending_reverts,
            files,
            pending_file_reverts,
        })
    }

    // ----------------------------------------------------------------- files

    /// Changed files outside the streams.
    pub fn file_changes(&self) -> impl Iterator<Item = &FileChange> {
        self.files.values()
    }

    /// The change of one file, if any.
    pub fn file_change(&self, key: &FileKey) -> Option<&FileChange> {
        self.files.get(key)
    }

    /// The workspace version of a file: the changed data, or the original.
    pub fn current_file(&self, game: &GameInstance, key: &FileKey) -> Result<Vec<u8>> {
        match self.files.get(key) {
            Some(change) => self.store.get(&change.payload),
            None => files::original_data(game.root(), key),
        }
    }

    /// Replaces a file outside the streams (one undoable operation). Data
    /// equal to the original removes the change; data the workspace has
    /// already is no operation, and what can be redone stays. Returns the
    /// sequence number of the operation, or of the last one in effect.
    pub fn set_file(
        &mut self,
        game: &GameInstance,
        key: &FileKey,
        data: Vec<u8>,
        label: &str,
    ) -> Result<u64> {
        self.set_files(game, [Ok((key.clone(), data))], label)
    }

    /// [`Self::set_file`] for many files as one undoable operation. They are
    /// taken one after another, so that not all of them have to be in memory;
    /// an error records nothing.
    pub fn set_files(
        &mut self,
        game: &GameInstance,
        files: impl IntoIterator<Item = Result<(FileKey, Vec<u8>)>>,
        label: &str,
    ) -> Result<u64> {
        let mut edits: Vec<FileEdit> = Vec::new();
        let mut keys = HashSet::new();
        for file in files {
            let (key, data) = file?;
            if !keys.insert(key.clone()) {
                return Err(Error::InvalidArgument(format!("{key} is given twice")));
            }
            let original = match self.files.get(&key) {
                Some(change) => change.original.clone(),
                None => Blob::of(&files::original_data(game.root(), &key)?),
            };
            let after = if Blob::of(&data) == original {
                None
            } else {
                Some(FileChange {
                    key: key.clone(),
                    payload: self.store.put(&data)?,
                    original,
                    label: label.to_owned(),
                })
            };
            let edit = FileEdit {
                before: self.files.get(&key).cloned(),
                key,
                after,
            };
            if !edit.is_same_data() {
                edits.push(edit);
            }
        }
        if edits.is_empty() {
            let last = self.log.head.checked_sub(1);
            return Ok(last.map_or(0, |i| self.log.operations[i].seq));
        }
        self.commit_all(label, Vec::new(), Vec::new(), edits, Vec::new())
    }

    /// Records changed resources of several streams and **new** entries of
    /// the `.viv` archives as one undoable operation (a new voice line: its
    /// sound file and the tables that name it). `edits` as in
    /// [`Self::change_resources`]. A new entry must not exist in the game's
    /// archives; it goes into the overlay archive like a replaced one, and
    /// reverting it takes it out again.
    pub fn change_resources_and_new_files(
        &mut self,
        game: &GameInstance,
        label: &str,
        edits: &[(usize, Vec<ResourceEdit>)],
        new_files: Vec<(FileKey, Vec<u8>)>,
    ) -> Result<Option<u64>> {
        let mut planned = Vec::new();
        for (stream_index, list) in edits {
            planned.extend(self.plan_set(game, label, *stream_index, list)?);
        }
        let mut keys = HashSet::new();
        if let Some(edit) = planned.iter().find(|e| !keys.insert(e.key.clone())) {
            return Err(Error::InvalidArgument(format!(
                "{} is edited twice",
                edit.key
            )));
        }
        let mut file_edits = Vec::with_capacity(new_files.len());
        for (key, data) in new_files {
            if !matches!(key, FileKey::Archive(_)) {
                return Err(Error::InvalidArgument(format!(
                    "{key}: only archive entries can be added"
                )));
            }
            let before = self.files.get(&key).cloned();
            let original = match &before {
                Some(change) => change.original.clone(),
                None if files::original_data(game.root(), &key).is_ok() => {
                    return Err(Error::InvalidArgument(format!(
                        "{key} already exists in the game"
                    )));
                }
                // A new entry has no original: the empty blob stands for it.
                None => Blob::of(&[]),
            };
            let after = Some(FileChange {
                key: key.clone(),
                payload: self.store.put(&data)?,
                original,
                label: label.to_owned(),
            });
            file_edits.push(FileEdit { key, before, after });
        }
        file_edits.retain(|edit| !edit.is_same_data());
        if planned.is_empty() && file_edits.is_empty() {
            return Ok(None);
        }
        self.commit_all(label, planned, Vec::new(), file_edits, Vec::new())
            .map(Some)
    }

    /// Removes the changes of these files (one undoable operation). Returns
    /// whether anything changed.
    pub fn revert_files(&mut self, keys: &[FileKey], label: &str) -> Result<bool> {
        let edits: Vec<FileEdit> = keys
            .iter()
            .filter_map(|k| {
                self.files.get(k).map(|c| FileEdit {
                    key: k.clone(),
                    before: Some(c.clone()),
                    after: None,
                })
            })
            .collect();
        if edits.is_empty() {
            return Ok(false);
        }
        self.commit_all(label, Vec::new(), Vec::new(), edits, Vec::new())?;
        Ok(true)
    }

    /// Streams whose game files hold changes this workspace wrote, and the
    /// files outside the streams that are not put back.
    pub fn held_streams(&self, game: &GameInstance) -> Result<Vec<String>> {
        self.applied_now()?.held_streams(game)
    }

    /// What this workspace has in the game now: the record as it is on
    /// disk. Another program may have applied it or restored the originals
    /// since it was opened.
    fn applied_now(&self) -> Result<Deployment> {
        match self.saved {
            true => Deployment::load(&self.applied_path()),
            false => Ok(self.applied.clone()),
        }
    }

    /// Writes the changes into the game: every stream that differs from the
    /// workspace is rebuilt from its original with all of its changes, and its
    /// size is updated in the tables of contents. A stream without changes is
    /// put back to its original. Files are backed up before the first write
    /// and replaced atomically.
    ///
    /// Streams changed outside the workspace are refused unless `options.force`.
    /// While the mod manager has mods in the game, the workspace does not write
    /// into it at all (see [`crate::mods`]). The own workspace of a project
    /// ([`Owner::Project`]) is always refused: it goes into the game as a mod.
    pub fn apply(&mut self, game: &GameInstance, options: ApplyOptions) -> Result<ApplyReport> {
        if game.is_database() || !self.manifest.game.database_sha256.is_empty() {
            return Err(Error::InvalidArgument(
                "the asset database is read-only".into(),
            ));
        }
        self.refuse_project_write()?;
        if !self.saved {
            // Nothing recorded and nothing in the game.
            return Ok(ApplyReport::default());
        }
        // Writing is about the game folder, not about staged streams.
        let on_disk;
        let game = if game.has_staged() {
            on_disk = game.on_disk();
            &on_disk
        } else {
            game
        };
        // From here nobody else writes these files, and what is recorded of
        // them is read again: another program may have put originals back.
        let _lock = GameLock::acquire(game.root())?;
        self.check_not_changed_on_disk()?;
        // The list of what is written into the game knows the workspace by
        // its identity, wherever its folder goes.
        crate::identity::of(self);
        self.applied = self.applied_now()?;
        let desired: BTreeMap<String, Vec<Change>> = self
            .desired()
            .into_iter()
            .map(|(name, changes)| (name, changes.into_iter().cloned().collect()))
            .collect();
        let mut names: BTreeSet<String> = desired
            .keys()
            .chain(self.applied.streams.keys())
            .cloned()
            .collect();
        if let Some(only) = &options.streams {
            let only: HashSet<String> = only.iter().map(|s| key::normalize_stream(s)).collect();
            names.retain(|n| only.contains(n));
        }
        let wants_changes = names.iter().any(|n| {
            desired.get(n).is_some_and(|c| !c.is_empty()) || self.new_streams.contains_key(n)
        });
        if wants_changes {
            crate::mods::ensure_mods_not_in_game(game)?;
        }
        let with_files = options
            .streams
            .as_ref()
            .is_none_or(|only| only.iter().any(|s| s == FILES));
        let path = self.applied_path();
        let store = &self.store;
        let read = |change: &FileChange| store.get(&change.payload);
        self.applied.sync_all(
            &path,
            game,
            &names,
            options.force,
            &self.new_streams,
            |name| desired.get(name).cloned().unwrap_or_default(),
            |change| store.get(&change.payload),
            with_files.then_some(FileSet {
                changes: &self.files,
                read: &read,
                owner: WORKSPACE_OWNER,
            }),
            &mut |_| {},
        )
    }

    /// Puts the original files back into the game. The changes stay in the
    /// workspace, pending.
    pub fn unapply(&mut self, game: &GameInstance, force: bool) -> Result<ApplyReport> {
        if game.is_database() || !self.manifest.game.database_sha256.is_empty() {
            return Err(Error::InvalidArgument(
                "the asset database is read-only".into(),
            ));
        }
        if !self.saved {
            return Ok(ApplyReport::default());
        }
        let on_disk;
        let game = if game.has_staged() {
            on_disk = game.on_disk();
            &on_disk
        } else {
            game
        };
        let _lock = GameLock::acquire(game.root())?;
        self.applied = self.applied_now()?;
        let names: BTreeSet<String> = self.applied.streams.keys().cloned().collect();
        let path = self.applied_path();
        let store = &self.store;
        self.applied.sync_all(
            &path,
            game,
            &names,
            force,
            &BTreeMap::new(),
            |_| Vec::new(),
            |change| store.get(&change.payload),
            Some(FileSet {
                changes: &BTreeMap::new(),
                read: &|change| store.get(&change.payload),
                owner: WORKSPACE_OWNER,
            }),
            &mut |_| {},
        )
    }
}

/// The edit that drops a text.
fn forgotten(text: &SourceText) -> SourceEdit {
    SourceEdit {
        key: text.key.clone(),
        before: Some(text.clone()),
        after: None,
    }
}

/// Applies the edits of `op` to `state`: forward (redo) or backward (undo).
fn apply_edits(
    state: &mut BTreeMap<ResourceKey, Change>,
    streams: &mut BTreeMap<String, NewStream>,
    files: &mut BTreeMap<FileKey, FileChange>,
    sources: &mut BTreeMap<ResourceKey, SourceText>,
    op: &Operation,
    forward: bool,
) {
    for edit in &op.source_edits {
        let value = if forward { &edit.after } else { &edit.before };
        match value {
            Some(text) => sources.insert(edit.key.clone(), text.clone()),
            None => sources.remove(&edit.key),
        };
    }
    for edit in &op.file_edits {
        let value = if forward { &edit.after } else { &edit.before };
        match value {
            Some(change) => files.insert(edit.key.clone(), change.clone()),
            None => files.remove(&edit.key),
        };
    }
    for edit in &op.stream_edits {
        let value = if forward { &edit.after } else { &edit.before };
        match value {
            Some(stream) => streams.insert(edit.name.clone(), stream.clone()),
            None => streams.remove(&edit.name),
        };
    }
    let edits: Box<dyn Iterator<Item = &Edit>> = if forward {
        Box::new(op.edits.iter())
    } else {
        Box::new(op.edits.iter().rev())
    };
    for edit in edits {
        let value = if forward { &edit.after } else { &edit.before };
        match value {
            Some(change) => state.insert(edit.key.clone(), change.clone()),
            None => state.remove(&edit.key),
        };
    }
}

fn original_stream(game: &GameInstance, index: usize) -> Result<StreamFile> {
    let file = stream_file(game, index)?;
    match game.original_path(file) {
        path if path == file.path => game.open_stream(index),
        path => StreamFile::open(path),
    }
}

fn stream_file(game: &GameInstance, index: usize) -> Result<&GameFile> {
    game.streams()
        .get(index)
        .ok_or_else(|| Error::InvalidArgument(format!("stream index {index} out of range")))
}

fn read_json<T: serde::de::DeserializeOwned>(path: &Path) -> Result<T> {
    let text = fs::read(path).map_err(|e| Error::io(path, e))?;
    serde_json::from_slice(&text)
        .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))
}

fn write_json<T: Serialize>(path: &Path, value: &T) -> Result<()> {
    stage_json(path, value)?.commit()
}

fn stage_json<T: Serialize>(path: &Path, value: &T) -> Result<crate::atomic::Staged> {
    crate::atomic::stage(path, &json_text(path, value)?)
}

/// The text of a JSON file; `path` is for the error.
fn json_text<T: Serialize>(path: &Path, value: &T) -> Result<Vec<u8>> {
    let mut text = serde_json::to_vec_pretty(value)
        .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))?;
    text.push(b'\n');
    Ok(text)
}

#[cfg(test)]
pub(crate) mod game_tests;
#[cfg(test)]
mod history_tests;
#[cfg(test)]
pub(crate) mod tests;
