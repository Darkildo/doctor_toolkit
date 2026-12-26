//! A mod as a project: the resources it changes kept as files in common
//! formats, built into the workspace when they change.
//!
//! ```text
//! my_mod/
//! ├── project.toml                    name, mod id, game, edition, language, dependencies
//! ├── src/
//! │   └── gf2/frontend.str/           one folder per stream
//! │       ├── stream.toml             its resources: files, type, ids, policy, keys
//! │       ├── tg4h/buttons.png        texture
//! │       ├── lh2/9e583c54.json       string table
//! │       ├── mesh/car.glb            model
//! │       └── simgroup/props.json     game logic
//! ├── shared/                         resources equal in several streams, once
//! │   └── shared.toml
//! ├── patches/                        the author's object edits and new objects
//! │   └── gf2/frontend.str/simgroup/props.toml
//! └── .doctor/
//!     ├── base/                       data strings and logic are applied to
//!     ├── build.json                  build cache (may be deleted)
//!     └── editor.json                 what the editor showed last (`document`)
//! ```
//!
//! The sources also hold what the mod makes that the game does not have
//! (stage 112): resources it **adds** to streams of the game and streams it
//! **creates**, with their ids and places in the manifests ([`manifest`]).
//! So a workspace can be made again from the sources alone:
//! [`Project::export_workspace`] writes sources for everything the
//! project's own workspace holds, and a build into an empty workspace
//! records the same changes.
//!
//! [`Project::build`] builds only what changed since the last build: the
//! SHA-256 of every source file (read again only when its size or time
//! changed) against the cache, and the state of the workspace against what
//! the last build left there. The result goes **into the workspace**, as
//! one undoable operation, never straight into the game; `apply`, "Play"
//! and mods take it from there. A file that fails is reported with its path;
//! the others are built. See `docs/project.md`.

pub mod assemble;
pub mod base;
pub mod cache;
pub mod camera_run;
pub mod config;
pub mod convert;
pub mod cook;
pub mod create;
pub mod document;
pub mod guid;
pub mod logic;
pub mod manifest;
pub mod patch;
pub(crate) mod paths;
pub mod pull;
pub mod rebase;
mod removed;
pub mod snapshot;
pub mod variants;
mod watch;

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};
use std::str::FromStr;

use crate::game::GameInstance;
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result, work};

pub use base::{Base, BaseDifference, BaseMod, Brought, Recorded};
pub use cache::BuildCache;
pub use config::{PROJECT_FILE, ProjectConfig};
pub use convert::{ConvertReport, SourceForm};
pub use create::{
    Additions, CreateOptions, CreateReport, NewProject, create, create_from, create_with,
    workspace_additions, workspace_selection,
};
pub use document::{
    Adopted, EditorCamera, EditorState, LocalSettings, NewDocument, adopt_workspace,
    create_document, project_of_workspace,
};
pub use manifest::{AddedSource, Entry, Kind, NewStreamSource, SourceManifest};
pub use patch::SimGroupPatch;
pub use pull::{PullOptions, PullReport, SourcesReport};
pub use rebase::stale_warning;
pub use removed::{RemovalState, RemovalStatus};
pub use watch::StatusWatch;

/// Folder of the stream folders.
pub const SOURCE_DIR: &str = "src";
/// Folder of resources shared by several streams.
pub const SHARED_DIR: &str = "shared";
/// Folder of the author's patches.
pub const PATCH_DIR: &str = "patches";

/// A folder of sources and its manifest.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Folder {
    /// Path from the project root (`src/gf2/frontend.str`, `shared`).
    pub dir: String,
    pub manifest: SourceManifest,
}

/// An open project.
#[derive(Debug, Clone)]
pub struct Project {
    root: PathBuf,
    pub config: ProjectConfig,
    pub folders: Vec<Folder>,
}

/// Where an entry stands.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum EntryState {
    /// The files are as the project made them, and so is the workspace.
    Unchanged,
    /// The files changed and were built; the workspace has the result.
    Built,
    /// The files (or the patch) changed since the last build, or were never
    /// built into this workspace: a checkout of the sources whose workspace
    /// does not hold what they describe yet.
    Modified,
    /// The files did not change since they were built, but the workspace has
    /// other data for the resources now. What was undone or reverted, a
    /// build writes again; what was edited elsewhere
    /// ([`EntryStatus::workspace_edited`]) it leaves alone:
    /// [`Project::pull`] takes it into the files.
    OutOfSync,
    /// Both changed since the last build: the files, and the resources in
    /// the workspace. Neither a build nor a pull chooses by itself which
    /// one to drop: [`BuildOptions::take_files`],
    /// [`PullOptions::take_workspace`].
    Conflict,
    /// A file is missing.
    Missing(String),
    /// A view (for reading only) was changed; it is not built.
    ViewChanged,
    /// The file of a resource the project adds is gone: a build takes the
    /// resource out of the workspace and the entry out of its manifest.
    /// (The game cannot lose a resource of its own: there a missing file is
    /// [`Self::Missing`], an error.)
    Removed,
    /// The resource is removed from the game's stream (`removed` of its
    /// manifest, or in the workspace): the files are kept and not built.
    Withheld,
}

impl EntryState {
    pub fn label(&self) -> &'static str {
        match self {
            Self::Unchanged => "unchanged",
            Self::Built => "built",
            Self::Modified => "modified",
            Self::OutOfSync => "out of sync",
            Self::Conflict => "conflict",
            Self::Missing(_) => "missing",
            Self::ViewChanged => "view changed",
            Self::Removed => "removed",
            Self::Withheld => "not built",
        }
    }
}

/// The state of one entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EntryStatus {
    /// Path of the main file from the project root; the entry's id.
    pub id: String,
    /// Folder of the entry.
    pub dir: String,
    pub kind: Kind,
    pub name: String,
    pub type_tag: String,
    pub state: EntryState,
    /// Path of its patch from the root, when there is one.
    pub patch: Option<String>,
    /// Digest of its files and patch now.
    pub inputs: Option<String>,
    /// The workspace holds data for its resources that no build of the
    /// project made: somebody's edit.
    pub workspace_edited: bool,
}

impl EntryStatus {
    /// Whether a build writes the entry.
    pub fn needs_build(&self) -> bool {
        match self.state {
            EntryState::Modified | EntryState::Removed => true,
            EntryState::OutOfSync => !self.workspace_edited,
            _ => false,
        }
    }
}

/// A stream the project creates, against the workspace.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewStreamStatus {
    /// Its folder from the project root (`src/gf2/doctor/yard.str`).
    pub dir: String,
    pub stream: String,
    /// The workspace creates the stream as `stream.toml` describes it; a
    /// build records it otherwise.
    pub built: bool,
}

/// [`Project::status`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ProjectStatus {
    pub entries: Vec<EntryStatus>,
    /// The streams the project creates.
    pub new_streams: Vec<NewStreamStatus>,
    /// Streams of folders that are gone since the last build (folder,
    /// stream) which the workspace still creates: a build removes them with
    /// their resources.
    pub removed_streams: Vec<(String, String)>,
    /// Resources of the game that the manifests or the workspace remove.
    pub removals: Vec<RemovalStatus>,
    /// Files in the source folders that no entry has (they are not built).
    pub unknown_files: Vec<String>,
    /// Another game version, missing dependencies, patches without a source.
    pub warnings: Vec<String>,
}

impl ProjectStatus {
    pub fn count(&self, state: &EntryState) -> usize {
        self.entries
            .iter()
            .filter(|e| std::mem::discriminant(&e.state) == std::mem::discriminant(state))
            .count()
    }

    /// What a build would write: entries, and streams to create or remove.
    pub fn to_build(&self) -> usize {
        self.entries.iter().filter(|e| e.needs_build()).count()
            + self.new_streams.iter().filter(|s| !s.built).count()
            + self.removed_streams.len()
            + self
                .removals
                .iter()
                .filter(|r| r.state.needs_build())
                .count()
    }
}

/// Options of [`Project::build`].
#[derive(Debug, Clone, Default)]
pub struct BuildOptions {
    /// Only tell what would be built.
    pub dry_run: bool,
    /// Build every entry, changed or not. Textures and models of the game
    /// are encoded again, so their data may differ from the game's even
    /// when the file did not change (those the workspace made build the
    /// data they were written from, [`Entry::template`]).
    pub force: bool,
    /// Only entries whose id (path from the root) starts with one of these.
    pub only: Vec<String>,
    /// Build also what was edited in the workspace meanwhile: the files
    /// replace those edits (an undo brings them back). Otherwise a conflict
    /// is an error, and an edit of files that did not change stays.
    pub take_files: bool,
    /// Read every file again instead of trusting its size and times.
    pub verify: bool,
}

/// One built entry.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BuiltEntry {
    pub id: String,
    /// Resources whose data in the workspace changed.
    pub changed: Vec<ResourceKey>,
    /// Warnings of the importer, new objects of patches.
    pub notes: Vec<String>,
}

/// What [`Project::build`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct BuildReport {
    pub built: Vec<BuiltEntry>,
    /// Entries that were up to date.
    pub up_to_date: usize,
    /// `path: error` of each entry that failed.
    pub errors: Vec<String>,
    /// Entries that were changed both in their files and in the workspace
    /// ([`EntryState::Conflict`]), with what to do; they are not built.
    pub conflicts: Vec<String>,
    pub warnings: Vec<String>,
    /// Workspace operation of the build; `None` when nothing changed.
    pub seq: Option<u64>,
    pub workspace: Option<PathBuf>,
}

impl Project {
    /// Opens the project in `root`.
    pub fn open(root: impl Into<PathBuf>) -> Result<Self> {
        Self::open_prioritized(root, &[], |_| Ok(()))
    }

    /// Read preferred manifest folders first, publishing read-only prefixes
    /// for the browser. Only discovered paths can be promoted. The returned
    /// project keeps the canonical order used for builds and status reports.
    /// A prefix can be incomplete or superseded by a later read error.
    pub fn open_prioritized(
        root: impl Into<PathBuf>,
        preferred: &[String],
        mut visit: impl FnMut(&Self) -> Result<()>,
    ) -> Result<Self> {
        let mut project = Self::open_outline(root)?;
        let mut manifests = Vec::new();
        let src = project.root.join(SOURCE_DIR);
        if src.is_dir() {
            find_stream_folders(&src, SOURCE_DIR, &mut manifests)?;
        }
        let shared = project
            .root
            .join(SHARED_DIR)
            .join(manifest::SHARED_MANIFEST);
        if shared.is_file() {
            manifests.push((SHARED_DIR.into(), shared));
        }
        let mut order = std::collections::HashMap::new();
        for (i, key) in preferred.iter().enumerate() {
            order.entry(key).or_insert(i);
        }
        manifests.sort_by(|(a, _), (b, _)| {
            let priority = |k: &String| order.get(k).copied().unwrap_or(usize::MAX);
            priority(a).cmp(&priority(b)).then_with(|| a.cmp(b))
        });
        for (dir, path) in manifests {
            project.folders.push(Folder {
                dir,
                manifest: SourceManifest::read(&path)?,
            });
            visit(&project)?;
        }
        if !preferred.is_empty() {
            project.folders.sort_by(|a, b| a.dir.cmp(&b.dir));
        }
        Ok(project)
    }

    /// The project without its entries (`folders` is empty): its name, game
    /// and workspace, for a program that shows them while [`Self::open`]
    /// reads the manifests of a big project elsewhere.
    pub fn open_outline(root: impl Into<PathBuf>) -> Result<Self> {
        let root = root.into();
        Ok(Self {
            config: ProjectConfig::read(&root)?,
            root,
            folders: Vec::new(),
        })
    }

    /// Whether `dir` holds a project.
    pub fn exists(dir: &Path) -> bool {
        dir.join(PROJECT_FILE).is_file()
    }

    pub fn root(&self) -> &Path {
        &self.root
    }

    /// Every entry: id (main file from the root), entry, folder.
    pub fn entries(&self) -> impl Iterator<Item = (String, &Entry, &str)> {
        self.folders.iter().flat_map(|f| {
            f.manifest
                .resources
                .iter()
                .map(move |e| (format!("{}/{}", f.dir, e.files[0]), e, f.dir.as_str()))
        })
    }

    /// The entry with id `id`.
    pub fn entry(&self, id: &str) -> Option<(&Entry, &str)> {
        self.entries()
            .find(|(i, _, _)| i == id)
            .map(|(_, e, d)| (e, d))
    }

    /// The game of the project: `path`, or the one in `project.toml`.
    pub fn game(&self, path: Option<&Path>) -> Result<GameInstance> {
        let path = path
            .map(Path::to_path_buf)
            .or_else(|| self.game_path())
            .ok_or_else(|| {
                Error::InvalidArgument(
                    "the project does not say where the game is; give the game folder".into(),
                )
            })?;
        if self.config.game.database_sha256.is_empty() {
            return GameInstance::open(path);
        }
        let dir = if path
            .file_name()
            .is_some_and(|p| p == crate::asset_db::INDEX_FILE)
            && !path.is_dir()
        {
            path.parent()
                .filter(|p| !p.as_os_str().is_empty())
                .unwrap_or(Path::new("."))
        } else {
            &path
        };
        let game = GameInstance::open_database(dir)?;
        self.check_snapshot(&game)?;
        Ok(game)
    }

    fn check_snapshot(&self, game: &GameInstance) -> Result<()> {
        if self.config.game.database_sha256 != game.database().map_or("", |db| db.snapshot_sha256())
        {
            return Err(Error::InvalidArgument(
                "the project and the supplied game or database snapshot do not match".into(),
            ));
        }
        if let Some(db) = game.database() {
            db.check_output(self.root())?;
            if self.config.build.workspace.as_deref() != Some(Path::new(document::WORKSPACE_DIR)) {
                return Err(Error::InvalidArgument(
                    "database projects use a private workspace in the project folder".into(),
                ));
            }
        }
        Ok(())
    }

    /// The workspace builds go to: the project's own (never written into
    /// the game files by itself, [`crate::workspace::Owner::Project`]), or
    /// the game's.
    pub fn workspace(&self, game: &GameInstance) -> Result<Workspace> {
        self.check_snapshot(game)?;
        match self.config.workspace_dir(&self.root) {
            Some(dir) => Workspace::for_project(game, &dir),
            None => Workspace::for_game(game, None),
        }
    }

    /// Path of the patch of an entry from the root:
    /// `patches/<folder below src>/<main file>.toml`.
    pub fn patch_path(dir: &str, entry: &Entry) -> Option<String> {
        if entry.kind != Kind::Logic || entry.type_tag != "simgroup" {
            return None;
        }
        let below = dir.strip_prefix(&format!("{SOURCE_DIR}/")).unwrap_or(dir);
        let file = &entry.files[0];
        let stem = file.strip_suffix(".json").unwrap_or(file);
        Some(format!("{PATCH_DIR}/{below}/{stem}.toml"))
    }

    /// The patch of an entry when its file exists.
    fn existing_patch(&self, dir: &str, entry: &Entry) -> Option<String> {
        Self::patch_path(dir, entry).filter(|p| self.root.join(p).is_file())
    }

    /// Where each entry stands, against the build cache and `ws`.
    pub fn status(&self, ws: &Workspace) -> Result<ProjectStatus> {
        let mut cache = BuildCache::read(&self.root);
        let status = self.status_with(ws, &mut cache)?;
        // The hashes of unchanged files spare reading them next time.
        let _ = cache.write(&self.root);
        Ok(status)
    }

    /// [`Self::status`] with every file read again, whatever its size and
    /// times say: before something is published.
    pub fn status_verified(&self, ws: &Workspace) -> Result<ProjectStatus> {
        let mut cache = BuildCache::read(&self.root);
        cache.forget_files();
        let status = self.status_with(ws, &mut cache)?;
        let _ = cache.write(&self.root);
        Ok(status)
    }

    /// What of the project a mod made of `ws` now would lack or have in an
    /// older version: files that are not built (every file is read again),
    /// each with what is wrong. Empty when the workspace is what the sources
    /// describe. Edits of the workspace the files do not have are no reason
    /// to stop: the mod has them.
    pub fn unbuilt(&self, ws: &Workspace) -> Result<Vec<String>> {
        Ok(Self::unbuilt_from(self.status_verified(ws)?))
    }

    /// As in [`Self::unbuilt`], verify every file but keep the workspace
    /// and project untouched, including the build cache.
    pub fn unbuilt_read_only(&self, ws: &Workspace) -> Result<Vec<String>> {
        let mut cache = BuildCache::read(&self.root);
        cache.forget_files();
        Ok(Self::unbuilt_from(self.status_with(ws, &mut cache)?))
    }

    fn unbuilt_from(status: ProjectStatus) -> Vec<String> {
        let entries = status.entries.iter().filter_map(|e| {
            let why = match &e.state {
                EntryState::Modified => "changed and not built",
                EntryState::Removed => "its file is gone, the workspace still adds the resource",
                EntryState::Conflict => "changed both in the file and in the workspace",
                EntryState::Missing(file) => return Some(format!("{}: {file} is missing", e.id)),
                EntryState::OutOfSync if !e.workspace_edited => {
                    "the workspace does not hold what was built (undone?)"
                }
                _ => return None,
            };
            Some(format!("{}: {why}", e.id))
        });
        let streams = status
            .new_streams
            .iter()
            .filter(|s| !s.built)
            .map(|s| format!("{}: the stream is not built", s.dir));
        let gone = status.removed_streams.iter().map(|(dir, _)| {
            format!("{dir}: the folder is gone, the workspace still has the stream")
        });
        let removals = status.removals.iter().filter_map(|r| {
            let why = match r.state {
                RemovalState::ToRemove => "the removal is not built",
                RemovalState::ToRestore => "it is no longer removed, and that is not built",
                _ => return None,
            };
            Some(format!("{}: {}: {why}", r.manifest(), r.key))
        });
        entries.chain(streams).chain(gone).chain(removals).collect()
    }

    /// [`Self::status`] without writing anything: the build cache that
    /// spares reading unchanged files next time is read but not updated.
    pub fn status_read_only(&self, ws: &Workspace) -> Result<ProjectStatus> {
        let mut cache = BuildCache::read(&self.root);
        self.status_with(ws, &mut cache)
    }

    fn status_with(&self, ws: &Workspace, cache: &mut BuildCache) -> Result<ProjectStatus> {
        let mut status = ProjectStatus::default();
        let mut known: BTreeSet<String> = BTreeSet::new();
        let mut patches: BTreeSet<String> = BTreeSet::new();
        let gone = self.gone(ws);
        status.removals = self.removals(ws, cache);
        let count = self.folders.iter().map(|f| f.manifest.resources.len());
        work::stage(work::Stage::Reading, count.sum());
        for folder in &self.folders {
            let manifest_name = if folder.dir == SHARED_DIR {
                manifest::SHARED_MANIFEST
            } else {
                manifest::STREAM_MANIFEST
            };
            known.insert(format!("{}/{manifest_name}", folder.dir));
            let entries = &folder.manifest.resources;
            let sources = cache.source_files(&self.root, &folder.dir, entries)?;
            for (entry, files) in entries.iter().zip(sources) {
                work::check()?;
                let id = format!("{}/{}", folder.dir, entry.files[0]);
                let mut shas = Vec::new();
                let mut missing = None;
                for (rel, sha) in files {
                    known.insert(rel.clone());
                    match sha {
                        Some(sha) => shas.push(sha),
                        None => {
                            missing.get_or_insert(rel);
                        }
                    }
                }
                let whole = entry;
                let left = entry.without(&gone);
                let withheld = left.is_none();
                let entry = left.as_ref().unwrap_or(whole);
                let patch = self.existing_patch(&folder.dir, entry);
                if let Some(p) = Self::patch_path(&folder.dir, entry) {
                    patches.insert(p);
                }
                let patch_sha = match &patch {
                    Some(p) => cache.file_sha(&self.root, p)?,
                    None => None,
                };
                let inputs = missing.is_none().then(|| {
                    let pairs: Vec<(&str, &str)> = entry
                        .files
                        .iter()
                        .zip(&shas)
                        .map(|(f, s)| (f.as_str(), s.as_str()))
                        .collect();
                    cache::digest(&pairs, patch_sha.as_deref())
                });
                // Removed, not lost: the file of a resource the project
                // adds is gone as a whole (not one picture of a model).
                let removed = missing.is_some()
                    && entry.is_added()
                    && !self.root.join(&folder.dir).join(&entry.files[0]).exists();
                let mut built = cache.entries.get(&id).cloned();
                let project = &self.config.project.id;
                let mut matched_before_removal = false;
                if let Some(built) = &mut built
                    && entry.keys.len() < whole.keys.len()
                {
                    // Built before the resource was removed: the rest is as
                    // it was.
                    built
                        .outputs
                        .retain(|k, _| k.parse().map_or(true, |k| !gone.contains(&k)));
                    matched_before_removal =
                        cache::matches_params(&built.params, whole, patch.is_some(), project);
                }
                let built = built.as_ref();
                let edited = entry.kind != Kind::View
                    && match built {
                        Some(built) => built.edited_in(ws),
                        None => edited_since_export(ws, entry),
                    };
                let state = match (&missing, &inputs) {
                    _ if withheld => EntryState::Withheld,
                    (Some(_), _) if removed && edited => EntryState::Conflict,
                    (Some(_), _) if removed => EntryState::Removed,
                    (Some(file), _) => EntryState::Missing(file.clone()),
                    (None, Some(inputs)) if entry.kind == Kind::View => {
                        if *inputs == entry.exported {
                            EntryState::Unchanged
                        } else {
                            EntryState::ViewChanged
                        }
                    }
                    // The workspace has what the files were written from,
                    // whatever the cache says (it is written last).
                    (None, Some(inputs))
                        if *inputs == entry.exported
                            && !entry.outputs.is_empty()
                            && recorded_outputs_match(ws, entry) =>
                    {
                        EntryState::Unchanged
                    }
                    (None, Some(inputs)) => match built {
                        Some(built)
                            if built.inputs == *inputs
                                && (built.params.is_empty()
                                    || matched_before_removal
                                    || cache::matches_params(
                                        &built.params,
                                        entry,
                                        patch.is_some(),
                                        project,
                                    )) =>
                        {
                            if !built.changed_in(ws).is_empty() {
                                EntryState::OutOfSync
                            } else if *inputs == entry.exported {
                                EntryState::Unchanged
                            } else {
                                EntryState::Built
                            }
                        }
                        // No record of a build: files of the unmodified
                        // game are what the game has; files written from a
                        // changed workspace are built when this workspace
                        // changes nothing.
                        None if *inputs == entry.exported && edited => EntryState::OutOfSync,
                        None if *inputs == entry.exported
                            && entry.outputs.is_empty()
                            && entry.added.is_empty()
                            && entry.keys.iter().all(|k| ws.change(k).is_none()) =>
                        {
                            EntryState::Unchanged
                        }
                        _ if edited => EntryState::Conflict,
                        _ => EntryState::Modified,
                    },
                    (None, None) => unreachable!("inputs exist when no file is missing"),
                };
                status.entries.push(EntryStatus {
                    id,
                    dir: folder.dir.clone(),
                    kind: entry.kind,
                    name: entry.name.clone(),
                    type_tag: entry.type_tag.clone(),
                    state,
                    patch,
                    inputs,
                    workspace_edited: edited,
                });
            }
        }
        // The streams the project creates, and those whose folder is gone.
        for folder in &self.folders {
            if let (Some(stream), Some(new)) = (&folder.manifest.stream, &folder.manifest.new) {
                let built = new.to_stream(stream).is_ok_and(|wanted| {
                    ws.new_stream(stream)
                        .is_some_and(|s| same_stream(s, &wanted))
                });
                status.new_streams.push(NewStreamStatus {
                    dir: folder.dir.clone(),
                    stream: stream.clone(),
                    built,
                });
            }
        }
        for (dir, built) in &cache.streams {
            let stream = &built.stream;
            if !status
                .new_streams
                .iter()
                .any(|s| s.dir == *dir || s.stream == *stream)
                && ws.new_stream(stream).is_some()
            {
                status.removed_streams.push((dir.clone(), stream.clone()));
            }
        }
        // Files nobody builds.
        for top in [SOURCE_DIR, SHARED_DIR] {
            let dir = self.root.join(top);
            if dir.is_dir() {
                let mut files = Vec::new();
                collect_files(&dir, top, &mut files)?;
                status
                    .unknown_files
                    .extend(files.into_iter().filter(|f| !known.contains(f)));
            }
        }
        let patch_dir = self.root.join(PATCH_DIR);
        if patch_dir.is_dir() {
            let mut files = Vec::new();
            collect_files(&patch_dir, PATCH_DIR, &mut files)?;
            for file in files {
                // A patch a pull folded into its source is kept, not used.
                let merged = file.contains(".toml.merged");
                if !patches.contains(&file) && !merged {
                    status.warnings.push(format!(
                        "{file}: no SimGroup source of this name; the patch is not used"
                    ));
                }
            }
        }
        Ok(status)
    }

    /// Warnings about the game: another executable, and what differs
    /// between the mods the project is made on and the mods of the game
    /// ([`ProjectConfig::check_base`]).
    pub fn game_warnings(&self, game: &GameInstance) -> Vec<String> {
        let mut warnings = Vec::new();
        let edition = crate::edition::Edition::identify(game.root());
        if let Some(exe) = &edition.executable
            && !self.config.game.executable_sha256.is_empty()
            && exe.sha256 != self.config.game.executable_sha256
        {
            warnings.push(format!(
                "the game is {}, the project was made for {}",
                edition.name(),
                if self.config.game.edition.is_empty() {
                    "another executable"
                } else {
                    &self.config.game.edition
                }
            ));
        }
        match self.config.check_base(game) {
            Ok(differences) => {
                warnings.extend(differences.iter().map(BaseDifference::describe));
            }
            Err(error) => warnings.push(format!(
                "the mods of the game cannot be compared with the base of the project: {}",
                plain(&error)
            )),
        }
        warnings
    }

    /// Builds the entries whose files changed (or whose resources the
    /// workspace no longer has as built) into `ws`, as one operation.
    pub fn build(
        &self,
        game: &GameInstance,
        ws: &mut Workspace,
        options: &BuildOptions,
    ) -> Result<BuildReport> {
        self.check_snapshot(game)?;
        ws.check_snapshot(game)?;
        if let Some(open) = self.open_variant_of(ws) {
            // What the sources say belongs to the mod, not to the variant.
            return Ok(BuildReport {
                warnings: vec![format!(
                    "{} is open for editing: the sources are not built until it is saved or \
                     closed",
                    open.describe()
                )],
                ..BuildReport::default()
            });
        }
        if options.dry_run {
            return self.build_entries(game, ws, options, None);
        }
        // One write of the workspace's log and manifest for the whole build,
        // not one per entry: a project of the whole game has a hundred
        // thousand entries (`docs/project.md` §7).
        ws.begin_batch()?;
        match self.build_entries(game, ws, options, None) {
            Ok(report) => {
                ws.end_batch()?;
                Ok(report)
            }
            // A build that is given up, or that cannot write its records,
            // leaves nothing half done in the workspace.
            Err(error) => {
                ws.cancel_batch();
                Err(error)
            }
        }
    }

    fn build_entries(
        &self,
        game: &GameInstance,
        ws: &mut Workspace,
        options: &BuildOptions,
        review: Option<&logic::Review>,
    ) -> Result<BuildReport> {
        let mut cache = BuildCache::read(&self.root);
        if options.verify {
            cache.forget_files();
        }
        let mut report = BuildReport::default();
        let wanted = |id: &str| {
            if let Some(review) = review {
                return review.includes(id);
            }
            options.only.is_empty()
                || options
                    .only
                    .iter()
                    .any(|o| id.starts_with(o.trim_end_matches('/')))
        };
        if !options.dry_run {
            // Nothing is recorded when the cache could not be written.
            paths::inside(
                &self.root,
                &format!("{}/{}", cache::TOOL_DIR, cache::CACHE_FILE),
            )?;
        }
        let since = ws.head();
        // First: an entry of a resource that is back is built again.
        let returned = self.build_removals(game, ws, &mut cache, options, wanted, &mut report)?;
        let status = self.status_with(ws, &mut cache)?;
        if let Some(review) = review {
            review.validate(&status)?;
        }
        report.warnings.extend(status.warnings.iter().cloned());
        report.warnings.extend(self.game_warnings(game));
        let streams: Vec<&NewStreamStatus> = status
            .new_streams
            .iter()
            .filter(|s| !s.built && wanted(&format!("{}/{}", s.dir, manifest::STREAM_MANIFEST)))
            .collect();
        let removed_streams: Vec<&(String, String)> = status
            .removed_streams
            .iter()
            .filter(|(dir, _)| wanted(dir))
            .collect();
        let mut work = Vec::new();
        for entry in &status.entries {
            if !wanted(&entry.id) {
                continue;
            }
            match &entry.state {
                EntryState::Missing(file) => report.errors.push(format!(
                    "{}: {file} is missing; restore it (removing resources is not supported)",
                    entry.id
                )),
                EntryState::Withheld => {}
                EntryState::ViewChanged => report.warnings.push(format!(
                    "{}: changed, but it is a view for reading only; edit the raw file of the resource",
                    entry.id
                )),
                EntryState::Conflict if !options.take_files => report.conflicts.push(format!(
                    "{}: conflict: {}, and the resource was edited in the workspace; take the \
                     workspace's version into the file (`project pull --take-workspace`) or \
                     build the file over it (`project build --take-files`, an undo brings the \
                     edit back)",
                    entry.id,
                    if entry.inputs.is_some() {
                        "the file changed"
                    } else {
                        "the file is gone"
                    }
                )),
                EntryState::OutOfSync if entry.workspace_edited && !options.take_files => {
                    report.warnings.push(format!(
                        "{}: edited in the workspace since it was built; the edit stays (`project \
                         pull` takes it into the file, `project build --take-files` replaces it)",
                        entry.id
                    ));
                }
                EntryState::Conflict | EntryState::OutOfSync => work.push(entry),
                _ if entry.needs_build() => work.push(entry),
                _ if options.force && entry.kind.is_built() => work.push(entry),
                _ => report.up_to_date += 1,
            }
        }
        // A model is built after the materials it names: an added set has
        // them as entries of their own.
        work.sort_by_key(|e| e.kind == Kind::Model);
        if options.dry_run {
            let stream = |id: String, note: &str| BuiltEntry {
                id,
                changed: Vec::new(),
                notes: vec![note.to_owned()],
            };
            let entries = streams
                .iter()
                .map(|s| {
                    stream(
                        format!("{}/{}", s.dir, manifest::STREAM_MANIFEST),
                        "new stream",
                    )
                })
                .chain(
                    removed_streams
                        .iter()
                        .map(|(dir, _)| stream(dir.clone(), "removed stream")),
                )
                .chain(work.iter().map(|e| BuiltEntry {
                    id: e.id.clone(),
                    changed: Vec::new(),
                    notes: vec![e.state.label().to_owned()],
                }))
                .collect::<Vec<_>>();
            report.built.extend(entries);
            let _ = cache.write(&self.root);
            return Ok(report);
        }
        // The rules for Git, also in a project made before they were written.
        if let Err(error) = document::ensure_gitattributes(&self.root) {
            report
                .warnings
                .push(format!(".gitattributes is not written: {error}"));
        }
        let mut touched: BTreeSet<ResourceKey> = returned.into_iter().collect();
        // Streams first: their resources are added to them.
        for (dir, stream) in removed_streams {
            let gone: Vec<ResourceKey> = ws
                .new_stream_resources(stream)
                .iter()
                .map(|c| c.key.clone())
                .collect();
            match ws.remove_stream(stream) {
                Ok(_) => {
                    cache.streams.remove(dir);
                    cache
                        .entries
                        .retain(|id, _| !id.starts_with(&format!("{dir}/")));
                    touched.extend(gone.iter().cloned());
                    report.built.push(BuiltEntry {
                        id: dir.clone(),
                        changed: gone,
                        notes: vec![format!(
                            "the folder is gone: stream {stream} is removed with what was added to it"
                        )],
                    });
                }
                Err(error) => report.errors.push(format!("{dir}: {}", plain(&error))),
            }
        }
        for status_stream in &status.new_streams {
            let (dir, stream) = (&status_stream.dir, &status_stream.stream);
            let new = self
                .folders
                .iter()
                .find(|f| f.dir == *dir)
                .and_then(|f| f.manifest.new.as_ref())
                .expect("the status lists folders of the project");
            let recorded = cache::BuiltStream {
                stream: stream.clone(),
                described: new.digest(),
            };
            if status_stream.built {
                cache.streams.insert(dir.clone(), recorded.clone());
            }
            if !streams.iter().any(|s| s.dir == *dir) {
                continue;
            }
            let id = format!("{dir}/{}", manifest::STREAM_MANIFEST);
            match new.to_stream(stream).and_then(|s| ws.put_stream(game, s)) {
                Ok(_) => {
                    cache.streams.insert(dir.clone(), recorded);
                    report.built.push(BuiltEntry {
                        id,
                        changed: Vec::new(),
                        notes: vec![format!("stream {stream} is created by the project")],
                    });
                }
                Err(error) => report.errors.push(format!("{id}: {}", plain(&error))),
            }
        }
        // Folders that are gone and whose stream the workspace does not
        // create (any more) are forgotten.
        cache.streams.retain(|dir, _| {
            self.folders
                .iter()
                .any(|f| f.dir == *dir && f.manifest.new.is_some())
                || status.removed_streams.iter().any(|(d, _)| d == dir)
        });
        let mut cook = cook::Cook::new(
            game,
            &self.root,
            &self.config.project.id,
            self.entries().flat_map(|(_, e, _)| e.keys.iter()),
            self.picture_files("", Some(game)),
        );
        let owned: BTreeSet<&ResourceKey> = self
            .entries()
            .filter(|(_, e, _)| e.kind != Kind::View)
            .flat_map(|(_, e, _)| e.keys.iter())
            .collect();
        let mut removed: Vec<String> = Vec::new();
        let gone = self.gone(ws);
        work::stage(work::Stage::Building, work.len());
        for status_entry in work {
            work::check()?;
            work::advance();
            work::item(&status_entry.id);
            let (entry, dir) = self
                .entry(&status_entry.id)
                .expect("the status lists entries of the project");
            let entry = &entry
                .without(&gone)
                .expect("an entry without resources is not built");
            let before = ws.head();
            let Some(inputs) = status_entry.inputs.clone() else {
                // Its file is gone.
                let gone: Vec<ResourceKey> = entry
                    .keys
                    .iter()
                    .filter(|k| ws.change(k).is_some_and(|c| c.is_added()))
                    .cloned()
                    .collect();
                match ws.revert(&gone, &format!("Build {}", status_entry.id)) {
                    Ok(_) => {
                        cache.entries.remove(&status_entry.id);
                        removed.push(status_entry.id.clone());
                        touched.extend(gone.iter().cloned());
                        report.built.push(BuiltEntry {
                            id: status_entry.id.clone(),
                            changed: gone,
                            notes: vec![
                                "its file is gone: the resource is no longer added".to_owned(),
                            ],
                        });
                    }
                    Err(error) => {
                        report
                            .errors
                            .push(format!("{}: {}", status_entry.id, plain(&error)))
                    }
                }
                continue;
            };
            let before_built = cache.entries.get(&status_entry.id);
            // The files are what was written from the unmodified game (put
            // back by the author, say), or what the last build found equal
            // to it: the original data comes back exactly, an image or a
            // model is not encoded again. With it goes what an earlier build
            // of the files made of other resources (the textures of a model),
            // unless another entry has them.
            let original = inputs == entry.exported
                && entry.outputs.is_empty()
                && entry.template.is_empty()
                && entry.added.is_empty();
            let restore = !options.force
                && (original
                    || before_built.is_some_and(|b| {
                        b.inputs == inputs && b.outputs.values().all(Option::is_none)
                    }));
            let result = if restore {
                let mut gone = entry.keys.clone();
                if let Some(built) = before_built {
                    let changed = built.changed_in(ws);
                    gone.extend(
                        built
                            .outputs
                            .keys()
                            .filter(|text| !changed.contains(&text.as_str()))
                            .filter_map(|text| ResourceKey::from_str(text).ok())
                            .filter(|key| !owned.contains(key)),
                    );
                }
                ws.revert(&gone, &format!("Build {}", status_entry.id))
                    .and_then(|_| cook.storage(ws, dir, entry))
                    .map(|()| Vec::new())
            } else {
                cook.entry(
                    ws,
                    dir,
                    entry,
                    status_entry.patch.as_deref(),
                    inputs == entry.exported,
                )
            };
            match result {
                Ok(notes) => {
                    let mut keys: BTreeSet<ResourceKey> = entry.keys.iter().cloned().collect();
                    let mut changed = Vec::new();
                    for op in &ws.operations()[before..ws.head()] {
                        for edit in &op.edits {
                            keys.insert(edit.key.clone());
                            changed.push(edit.key.clone());
                        }
                    }
                    changed.sort();
                    changed.dedup();
                    touched.extend(changed.iter().cloned());
                    let params =
                        cache::params(entry, status_entry.patch.is_some(), &self.config.project.id);
                    let built = cache::Built::now(
                        ws,
                        inputs,
                        params,
                        keys.iter(),
                        cache.entries.get(&status_entry.id),
                    );
                    cache.entries.insert(status_entry.id.clone(), built);
                    report.built.push(BuiltEntry {
                        id: status_entry.id.clone(),
                        changed,
                        notes,
                    });
                }
                Err(error) => report
                    .errors
                    .push(format!("{}: {}", status_entry.id, plain(&error))),
            }
        }
        if let Some(review) = review {
            if let Some(error) = report.errors.first().or_else(|| report.conflicts.first()) {
                return Err(Error::InvalidArgument(error.clone()));
            }
            review.verify_inputs()?;
        }
        // The manifests, the build cache and the workspace change together.
        work::no_return()?;
        work::stage(work::Stage::Writing, 0);
        if ws.head() > since {
            let built = report
                .built
                .iter()
                .filter(|b| !b.changed.is_empty())
                .count();
            let label = format!(
                "Build project {} ({built} file(s))",
                self.config.project.name
            );
            report.seq = ws.squash(since, &label)?;
            report.workspace = Some(ws.dir().to_owned());
        }
        // What this build wrote is what other entries with the same
        // resources have now, too.
        if !touched.is_empty() {
            for built in cache.entries.values_mut() {
                built.refresh(ws, &touched);
            }
        }
        // The entries whose files are gone leave their manifests.
        for folder in &self.folders {
            let id_of = |e: &Entry| format!("{}/{}", folder.dir, e.files[0]);
            if folder
                .manifest
                .resources
                .iter()
                .any(|e| removed.contains(&id_of(e)))
            {
                let mut manifest = folder.manifest.clone();
                manifest.resources.retain(|e| !removed.contains(&id_of(e)));
                manifest.write(&paths::inside(&self.root, &manifest_path(&folder.dir))?)?;
            }
        }
        cache.write(&self.root)?;
        Ok(report)
    }

    /// Resources the project's builds changed that the workspace still
    /// changes: what a mod of the project holds. Of a project with its own
    /// workspace — every change of that workspace: all of it is the
    /// project's, built from files or edited in the editor.
    pub fn changed_keys(&self, ws: &Workspace) -> Vec<ResourceKey> {
        if self.has_own_workspace() {
            return ws.changes().map(|c| c.key.clone()).collect();
        }
        let cache = BuildCache::read(&self.root);
        let mut keys: BTreeSet<ResourceKey> = BTreeSet::new();
        for (_, entry, _) in self.entries() {
            keys.extend(entry.keys.iter().cloned());
        }
        for built in cache.entries.values() {
            keys.extend(
                built
                    .outputs
                    .keys()
                    .filter_map(|k| ResourceKey::from_str(k).ok()),
            );
        }
        for folder in &self.folders {
            keys.extend(folder.manifest.removed.iter().cloned());
        }
        keys.into_iter()
            .filter(|k| ws.change(k).is_some())
            .collect()
    }

    /// The mod metadata of the project. The mods of its base become
    /// dependencies with the conditions the base has for them — whether
    /// they are written into the game now or not; the mods of
    /// `[dependencies] mods`, dependencies of any version
    /// ([`ProjectConfig::mod_dependencies`]).
    pub fn mod_info(&self) -> crate::mods::ModInfo {
        let p = &self.config.project;
        crate::mods::ModInfo {
            id: p.id.clone(),
            name: p.name.clone(),
            version: p.version.clone(),
            author: p.author.clone(),
            description: p.description.clone(),
            changes: p.changes.clone(),
            saves: p.saves.clone(),
            url: (!p.url.is_empty()).then(|| p.url.clone()),
            relations: crate::mods::Relations {
                depends: self.config.mod_dependencies(),
                ..Default::default()
            },
            whole_resources: !self.config.build.deltas,
            script_texts: self.config.build.script_texts,
            variants: self.variant_sources(),
        }
    }

    /// Writes a mod of the project's changes in `ws` to `out`, as it is
    /// installed ([`Self::install_into`]): with the dependencies of the
    /// project and, for the resources of those mods it replaces, their data
    /// as the original, so that the mod is checked against them as a patch
    /// (`docs/mods.md` §3.3).
    pub fn build_mod_on(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        out: &Path,
        preview: Option<&crate::mods::Preview>,
    ) -> Result<crate::mods::BuildReport> {
        self.check_snapshot(game)?;
        ws.check_snapshot(game)?;
        if let Some(db) = game.database() {
            db.check_output(out)?;
        }
        self.no_open_variant(ws)?;
        let (info, keys) = self.mod_of(game, ws)?;
        crate::mods::build_from_workspace(ws, &info, keys.as_deref(), preview, out)
    }

    /// [`Self::build_mod_on`] without looking at the mods of the game: the
    /// dependencies are those `project.toml` names, and every original is
    /// the game's.
    /// The mod is written in the lowest format version that holds it.
    /// Build first: only what the workspace has is in the mod.
    pub fn build_mod(
        &self,
        ws: &Workspace,
        out: &Path,
        preview: Option<&crate::mods::Preview>,
    ) -> Result<crate::mods::BuildReport> {
        self.no_open_variant(ws)?;
        let keys = self.changed_keys(ws);
        if keys.is_empty() {
            return Err(Error::mod_error(
                "the workspace has no changes of this project; build it first",
            ));
        }
        crate::mods::build_from_workspace(ws, &self.mod_info(), Some(&keys), preview, out)
    }

    fn locate_entry(&self, id: &str) -> Option<(usize, usize)> {
        self.folders.iter().enumerate().find_map(|(f, folder)| {
            folder
                .manifest
                .resources
                .iter()
                .position(|e| format!("{}/{}", folder.dir, e.files[0]) == id)
                .map(|e| (f, e))
        })
    }
}

/// The message of an error without the `invalid argument:` prefix, for
/// errors that are put after a path.
pub(crate) fn plain(error: &Error) -> String {
    match error {
        Error::InvalidArgument(message) => message.clone(),
        other => other.to_string(),
    }
}

/// The lines of a list for a message, not more than a screen of them.
pub fn listed(lines: &[String]) -> String {
    const SHOWN: usize = 20;
    let mut text = lines[..lines.len().min(SHOWN)].join("\n");
    if lines.len() > SHOWN {
        text += &format!("\n… {} more", lines.len() - SHOWN);
    }
    text
}

/// `error` with `at: ` before its message.
pub(crate) fn at(at: &str, error: Error) -> Error {
    Error::InvalidArgument(format!("{at}: {}", plain(&error)))
}

/// The path of the manifest of folder `dir` from the root.
fn manifest_path(dir: &str) -> String {
    format!("{dir}/{}", manifest_name(dir))
}

/// `stream.toml`, or `shared.toml` in the shared folder.
fn manifest_name(dir: &str) -> &'static str {
    if dir == SHARED_DIR {
        manifest::SHARED_MANIFEST
    } else {
        manifest::STREAM_MANIFEST
    }
}

/// Whether the workspace creates stream `current` as `wanted` describes it
/// (the label aside, the names as tables of contents spell them).
fn same_stream(
    current: &crate::workspace::NewStream,
    wanted: &crate::workspace::NewStream,
) -> bool {
    use crate::workspace::key::normalize_stream;
    let normal = |s: &crate::workspace::NewStream| crate::workspace::NewStream {
        name: normalize_stream(&s.name),
        parent: normalize_stream(&s.parent),
        toc_parents: s
            .toc_parents
            .iter()
            .map(|(toc, parent)| (toc.clone(), normalize_stream(parent)))
            .collect(),
        guid: s.guid.to_ascii_lowercase(),
        label: String::new(),
        ..s.clone()
    };
    normal(current) == normal(wanted)
}

/// Whether the workspace has for each key of `entry` what its manifest
/// recorded when its files were written ([`Entry::outputs`]).
fn recorded_outputs_match(ws: &Workspace, entry: &Entry) -> bool {
    entry.outputs.len() == entry.keys.len()
        && entry.keys.iter().zip(&entry.outputs).all(|(key, sha)| {
            let change = ws.change(key);
            change.map(|c| c.payload.sha256.as_str()) == (!sha.is_empty()).then_some(sha.as_str())
                && change.is_none_or(|c| c.is_added() || c.storage == entry.storage_of(key))
        })
}

/// Whether the workspace holds data for the keys of `entry` that is neither
/// what its files were written from nor a build of the project: told for an
/// entry the build cache does not know (the cache may be deleted).
fn edited_since_export(ws: &Workspace, entry: &Entry) -> bool {
    entry.keys.iter().any(|key| {
        ws.change(key).is_some_and(|change| {
            !entry.outputs.contains(&change.payload.sha256) && !cache::is_build_label(&change.label)
        })
    })
}

/// Stream folders below `dir` (`rel` from the root): every folder with a
/// `stream.toml`.
fn find_stream_folders(dir: &Path, rel: &str, out: &mut Vec<(String, PathBuf)>) -> Result<()> {
    work::check()?;
    let manifest = dir.join(manifest::STREAM_MANIFEST);
    if manifest.is_file() {
        out.push((rel.to_owned(), manifest));
        // Its subfolders are types; streams below it are next to it (`x.str`).
        return Ok(());
    }
    for entry in std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') {
            continue;
        }
        if entry.file_type().map_err(|e| Error::io(dir, e))?.is_dir() {
            find_stream_folders(&entry.path(), &format!("{rel}/{name}"), out)?;
        }
    }
    Ok(())
}

/// Relative paths of every file below `dir`, with forward slashes; hidden
/// files and editor backups (`name~`) are left out.
fn collect_files(dir: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        if name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        let path = format!("{rel}/{name}");
        if entry.path().is_dir() {
            collect_files(&entry.path(), &path, out)?;
        } else {
            out.push(path);
        }
    }
    Ok(())
}

#[cfg(test)]
mod added_tests;
#[cfg(test)]
mod documents_tests;
#[cfg(test)]
mod removed_tests;
#[cfg(test)]
mod sync_tests;
#[cfg(test)]
pub(crate) mod tests;
