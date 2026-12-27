//! Playing a workspace or the enabled mods without writing into the game
//! folder (stage 46).
//!
//! [`Overlay::build`] makes a **staged copy** of the game in a folder of the
//! toolkit: real directories, and for every file a link to the game's file —
//! symbolic, or a hard link where symbolic ones cannot be made
//! ([`super::links`]). The workspace (or the mod manager) is applied to that copy
//! with the same code that writes into the game ([`crate::workspace`]): its
//! writes replace links by files of their own (`atomic::write` renames over
//! the link, never writing through it), and the overlay archive of `.viv`
//! entries renames the links of the archives one number up. What differs
//! from the game afterwards — files that are no longer links, links that
//! point at another file of the game — becomes the module's list of
//! redirects ([`doctor_toolkit_live::files`]): when the game opens one of
//! those paths of its folder, the module gives it the staged file. The
//! game's own files are never written, so there is nothing to put back; the
//! staged copy is removed after the game exits.
//!
//! Stage 100 ([`Streams::Patched`]): a changed stream of the game is staged
//! as a **resource patch** — only its replaced and added resources
//! ([`doctor_toolkit_live::resources`]) — and listed apart
//! ([`Overlay::resources`]): the module composes the stream in memory from
//! the game's own file and the patch, so no rebuilt copy of the stream is
//! written. Tables of contents, created streams, archives and the launch
//! options stay redirects.
//!
//! Stage 107 ([`Source::Project`]): a project is staged **as a mod**. The
//! mod manager of the staged copy — the mods of the game, as they are
//! installed and enabled — installs the project's workspace as its last mod
//! and writes the mods into the copy. The game shows "the enabled mods and
//! the project on top", also when the mods are written in the game files
//! (the workspace alone would refuse there), and neither the game folder
//! nor the mod manager of the game changes: the registry, the record of
//! what is written and the folder of the project's mod are files of the
//! staged copy.
//!
//! The module and its configuration still go into `scripts/` of the game
//! for the launch (as with `play --live`) and are taken away afterwards.

use std::collections::BTreeSet;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use doctor_toolkit_live::files::{Redirect, line_safe};
use doctor_toolkit_live::resources::PatchLine;

use super::links::{self, LinkKind};
use crate::game::GameInstance;
use crate::mods::manager::{ModApplyOptions, Payloads};
use crate::mods::{ModManager, RegistryLock};
use crate::project::Project;
use crate::workspace::{ApplyOptions, ApplyReport, FileChange, FileKey, Workspace};
use crate::{Error, Result};

/// Whether "Play" writes into the game or lets the live module redirect the
/// files ([`Overlay`]).
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum OverlayMode {
    /// Through the module when it can be used ([`availability`]), else
    /// written into the game and put back afterwards.
    #[default]
    Auto,
    /// Only through the module: refused when it cannot be used.
    On,
    /// Written into the game, as before stage 46.
    Off,
}

impl OverlayMode {
    pub fn is_default(&self) -> bool {
        *self == Self::Auto
    }

    /// `auto`, `on`, `off`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Auto => "auto",
            Self::On => "on",
            Self::Off => "off",
        }
    }
}

/// How the changed streams of the game reach it.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum Streams {
    /// Rebuilt whole in the toolkit's folder and opened from there (stage
    /// 46).
    #[default]
    Rebuilt,
    /// Only the changed resources are staged; the live module composes
    /// each stream in memory when the game opens it (stage 100).
    Patched,
}

impl Streams {
    pub fn is_default(&self) -> bool {
        *self == Self::Rebuilt
    }

    /// `rebuilt`, `patched`.
    pub fn name(self) -> &'static str {
        match self {
            Self::Rebuilt => "rebuilt",
            Self::Patched => "patched",
        }
    }

    /// From a switch: resources in memory or rebuilt streams.
    pub fn in_memory(on: bool) -> Self {
        if on { Self::Patched } else { Self::Rebuilt }
    }
}

/// What the staged copy gets.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Source {
    /// The workspace in this folder.
    Workspace(PathBuf),
    /// The enabled mods of the game's mod manager.
    Mods,
    /// The enabled mods of the game's mod manager and, as the last mod, the
    /// project in this folder: its own workspace installed under the
    /// project's id ([`Project::install_into`]). A mod of that id the
    /// manager has — an earlier state of the project — is replaced in the
    /// staged copy.
    Project(PathBuf),
}

impl Source {
    /// What shows the workspace in `dir`: the own workspace of a project
    /// goes as the project ([`Self::Project`]; it is not written by
    /// itself, [`crate::workspace::Owner::Project`]), any other as it is.
    pub fn of_workspace(dir: PathBuf) -> Self {
        match crate::project::project_of_workspace(&dir) {
            Some(project) => Self::Project(project),
            None => Self::Workspace(dir),
        }
    }

    /// Whether the mods of the game's mod manager are staged.
    fn has_mods(&self) -> bool {
        matches!(self, Self::Mods | Self::Project(_))
    }
}

/// Folders of the toolkit in the game folder: mirrored for the workspace
/// and the mod manager, never redirected (the game does not read them).
pub(crate) const TOOLKIT_DIRS: &[&str] = &["_doctor_toolkit", "_toolkit"];
/// What is not mirrored: the state of the live module's installation, and
/// the locks of the mod manager and of the game files — a write into the
/// staged copy locks files of its own, not the game's through a link. Nor
/// what is told about the game folder itself: the list of who wrote into it
/// and the journal of a write that was broken off, which would be undone in
/// the copy.
const NOT_MIRRORED: &[&str] = &[
    "_doctor_toolkit/live",
    "_doctor_toolkit/mods/lock",
    "_doctor_toolkit/mods/lock.holder",
    crate::workspace::lock::GAME_LOCK_FILE,
    crate::workspace::lock::GAME_HOLDER_FILE,
    crate::workspace::ledger::LEDGER_FILE,
    crate::game::UNDO_DIR,
];

/// Why the module cannot redirect the files of this game, if it cannot: it
/// is not built, the game has no ASI loader, the executable is not the
/// build the module knows (it would install nothing and the game would run
/// without the mod), or no links to the game's files can be made for the
/// staged copy ([`links_problem`]).
pub fn availability(root: &Path) -> std::result::Result<(), String> {
    if crate::live::module_binary().is_none() {
        return Err("doctor_live.asi is not next to the program".into());
    }
    if !crate::live::loader::available(root) {
        return Err(
            "no ASI loader: neither dinput8.dll in the game folder nor doctor_loader.dll next to \
             the program"
                .into(),
        );
    }
    let exe = crate::play::find_executable(root)
        .ok_or_else(|| "no godfather2.exe in the game folder".to_owned())?;
    let data = std::fs::read(&exe).map_err(|e| format!("{}: {e}", exe.display()))?;
    doctor_toolkit_live::edition::check_file(&data).map_err(|e| e.to_string())?;
    if !cfg!(windows) && !wine_sees_root() {
        return Err("Wine's drive Z: is not the root of the file system".into());
    }
    match links_problem(root) {
        Some(why) => Err(why),
        None => Ok(()),
    }
}

/// Why the staged copy of the game in `root` cannot be made of links to its
/// files, if it cannot: tried in the folder of the staged copies.
pub fn links_problem(root: &Path) -> Option<String> {
    let Some(dir) = default_dir(root) else {
        return Some("no folder for the staged files (no HOME or LOCALAPPDATA)".into());
    };
    let sample = crate::play::find_executable(root)?;
    links::usable(&sample, dir.parent()?).err()
}

/// Under Wine the module opens the staged files as `Z:\…`: the default
/// prefix maps `Z:` to `/`. Checked when `WINEPREFIX` names a prefix (the
/// launch methods without one use a prefix of their own, where it is the
/// default too).
fn wine_sees_root() -> bool {
    let Some(prefix) = std::env::var_os("WINEPREFIX") else {
        return true;
    };
    match std::fs::read_link(Path::new(&prefix).join("dosdevices/z:")) {
        Ok(target) => target == Path::new("/"),
        // No such link: Wine makes it when the prefix is first used.
        Err(_) => true,
    }
}

/// How a launch brings the changes into the game.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Choice {
    /// Through the live module ([`Overlay`]).
    Overlay,
    /// Written into the game (and put back afterwards); with `Auto`, why
    /// the module could not be used.
    Write(Option<String>),
}

/// Chooses for the game in `root`: [`OverlayMode::On`] fails when the
/// module cannot be used, [`OverlayMode::Auto`] falls back to writing.
pub fn choose(root: &Path, mode: OverlayMode) -> Result<Choice> {
    match mode {
        OverlayMode::Off => Ok(Choice::Write(None)),
        OverlayMode::On => match availability(root) {
            Ok(()) => Ok(Choice::Overlay),
            Err(why) => Err(Error::InvalidArgument(format!(
                "cannot play without writing into the game: {why}"
            ))),
        },
        OverlayMode::Auto => Ok(match availability(root) {
            Ok(()) => Choice::Overlay,
            Err(why) => Choice::Write(Some(why)),
        }),
    }
}

/// Removes the staged copy of an earlier launch of the game in `root`
/// ([`default_dir`]) that was not removed (the toolkit stopped, or `live
/// install` made it). Returns whether there was one.
pub fn remove_stale(root: &Path) -> Result<bool> {
    let Some(dir) = default_dir(root) else {
        return Ok(false);
    };
    let found = std::fs::symlink_metadata(&dir).is_ok();
    remove_dir(&dir)?;
    Ok(found)
}

/// What to say of the game folder after a launch that staged the changes
/// outside it: its own files were not written, but the code of the mods the
/// player agreed to is in it, and stays.
pub fn folder_line(game: &GameInstance) -> String {
    const OWN: &str = "the files of the game were not written";
    let written = crate::mods::ModManager::open(game)
        .and_then(|manager| crate::mods::native::written(&manager))
        .unwrap_or_default();
    if written.is_empty() {
        return OWN.into();
    }
    let files: Vec<String> = written.into_iter().map(|(file, _)| file).collect();
    format!(
        "{OWN}; the code of the mods stays in the game folder: {}",
        files.join(", ")
    )
}

/// The folder of the staged copy of the game in `root`:
/// `<cache dir>/doctor-toolkit/overlay-<crc32 of the path>` (the cache dir
/// as for the navigation index: `$DOCTOR_TOOLKIT_CACHE_DIR`,
/// `$XDG_CACHE_HOME`, `~/.cache` or `%LOCALAPPDATA%`), outside the game.
pub fn default_dir(root: &Path) -> Option<PathBuf> {
    let index = crate::navigation::index::default_cache_file(root)?;
    let name = index
        .file_name()?
        .to_string_lossy()
        .replace("index-", "overlay-");
    Some(index.with_file_name(name.trim_end_matches(".bin")))
}

/// An external file as the game sees it: an absolute Windows path, or
/// a Unix host path mapped to Wine's `Z:\` drive.
pub fn game_path(path: &Path) -> Option<String> {
    let text = path.to_str()?;
    if cfg!(windows) {
        if path.is_absolute() {
            return Some(text.to_owned());
        }
        // Under Wine a Windows launcher can inherit a drive-less XDG path.
        // Resolve it on the launcher's drive before the game changes directory.
        let full = std::path::absolute(path).ok()?;
        return full
            .to_str()
            .filter(|s| doctor_toolkit_live::files::is_absolute(s))
            .map(str::to_owned);
    }
    text.starts_with('/')
        .then(|| format!("Z:{}", text.replace('/', "\\")))
}

/// The staged copy of a game for one launch, and the redirects that give
/// the game its changed files.
#[derive(Debug)]
pub struct Overlay {
    dir: PathBuf,
    redirects: Vec<Redirect>,
    resources: Vec<PatchLine>,
    report: ApplyReport,
    copies: Vec<Copied>,
    removed: bool,
}

/// A file of the game that was copied into the staged copy, not linked
/// ([`links::written_in_place`]).
#[derive(Debug, Clone)]
pub(crate) struct Copied {
    pub rel: String,
    /// When the game's file was changed last, as of the copy.
    modified: Option<std::time::SystemTime>,
}

impl Overlay {
    /// Stages `source` for the game in `game` into `dir` (made anew) and
    /// adds `cmd_txt` (the game's launch options) as the game's `cmd.txt`.
    pub fn build(
        game: &GameInstance,
        source: Option<&Source>,
        cmd_txt: Option<&str>,
        dir: &Path,
    ) -> Result<Self> {
        Self::build_with(game, source, cmd_txt, dir, Streams::Rebuilt)
    }

    /// [`Self::build`] with the way the changed streams are staged.
    pub fn build_with(
        game: &GameInstance,
        source: Option<&Source>,
        cmd_txt: Option<&str>,
        dir: &Path,
        streams: Streams,
    ) -> Result<Self> {
        let sample = crate::play::find_executable(game.root());
        std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        let first = sample.and_then(|s| links::usable(&s, dir).ok());
        let kinds = match first {
            Some(LinkKind::Hard) => vec![LinkKind::Hard, LinkKind::Symbolic],
            _ => links::KINDS.to_vec(),
        };
        Self::build_linked(game, source, cmd_txt, dir, streams, &kinds)
    }

    /// [`Self::build_with`] with the kinds of links to use, the first that
    /// works for a file.
    pub(crate) fn build_linked(
        game: &GameInstance,
        source: Option<&Source>,
        cmd_txt: Option<&str>,
        dir: &Path,
        streams: Streams,
        kinds: &[LinkKind],
    ) -> Result<Self> {
        let root = std::path::absolute(game.root()).map_err(|e| Error::io(game.root(), e))?;
        remove_dir(dir)?;
        let staged_root = dir.join("game");
        std::fs::create_dir_all(&staged_root).map_err(|e| Error::io(&staged_root, e))?;
        let mut overlay = Self {
            dir: dir.to_path_buf(),
            redirects: Vec::new(),
            resources: Vec::new(),
            report: ApplyReport::default(),
            copies: Vec::new(),
            removed: false,
        };
        let mut links = Mirror {
            kinds,
            copies: Vec::new(),
        };
        // The mods are mirrored and read as they are now: no other program
        // installs, removes or writes one meanwhile.
        let mods_dir = crate::mods::mods_dir(&root);
        let _mods = match source {
            Some(source) if source.has_mods() && mods_dir.is_dir() => Some(RegistryLock::acquire(
                &mods_dir,
                &crate::mods::lock::program_name(),
            )?),
            _ => None,
        };
        links.folder(&root, &staged_root, "")?;
        overlay.copies = std::mem::take(&mut links.copies);
        if let Some(source) = source {
            let mut staged = GameInstance::open(&staged_root)?;
            if streams == Streams::Patched {
                staged.stage_resource_patches();
            }
            overlay.report = match source {
                Source::Workspace(ws_dir) => {
                    let ws_dir = std::path::absolute(ws_dir).map_err(|e| Error::io(ws_dir, e))?;
                    let staged_ws = match ws_dir.strip_prefix(&root) {
                        Ok(rel) => staged_root.join(rel),
                        Err(_) => {
                            let to = dir.join("workspace");
                            std::fs::create_dir_all(&to).map_err(|e| Error::io(&to, e))?;
                            links.folder(&ws_dir, &to, "")?;
                            to
                        }
                    };
                    if Workspace::exists(&staged_ws) {
                        Workspace::open_read_only(&staged_ws)?
                            .apply(&staged, ApplyOptions::default())?
                    } else {
                        ApplyReport::default()
                    }
                }
                Source::Mods => {
                    ModManager::open(&staged)?.apply(&staged, ModApplyOptions::default())?
                }
                Source::Project(project) => {
                    let mut mods = ModManager::open(&staged)?;
                    stage_project(&Project::open(project)?, &staged, &mut mods)?;
                    mods.apply(&staged, ModApplyOptions::default())?
                }
            };
        }
        let mut redirects = Vec::new();
        collect(&root, &staged_root, "", &mut redirects)?;
        // A staged stream that is a resource patch is composed by the
        // module, not opened in place of the game's.
        let mut resources = Vec::new();
        let mut kept = Vec::with_capacity(redirects.len());
        for r in redirects {
            let patch = (streams == Streams::Patched)
                .then(|| patch_of(&root, &staged_root, &r))
                .transpose()?
                .flatten();
            match patch {
                Some(line) => resources.push(line),
                None => kept.push(r),
            }
        }
        let mut redirects = kept;
        if let Some(text) = cmd_txt {
            let path = dir.join(crate::play::start::CMD_FILE);
            crate::atomic::write(&path, text.as_bytes())?;
            redirects.push(redirect_to(crate::play::start::CMD_FILE, &path)?);
        }
        overlay.redirects = redirects;
        overlay.resources = resources;
        Ok(overlay)
    }

    /// The redirects for the module's configuration.
    pub fn redirects(&self) -> &[Redirect] {
        &self.redirects
    }

    /// The streams the module composes in memory and their resource
    /// patches (`resources=` lines of its configuration); empty unless
    /// built with [`Streams::Patched`].
    pub fn resources(&self) -> &[PatchLine] {
        &self.resources
    }

    /// Puts the redirects and the resource patches into the configuration
    /// of the module.
    pub fn configure(&self, config: &mut doctor_toolkit_live::config::Config) {
        config.redirects = self.redirects.clone();
        config.resources = self.resources.clone();
    }

    /// What the workspace or the mod manager wrote into the staged copy.
    pub fn report(&self) -> &ApplyReport {
        &self.report
    }

    /// Files of the game folder that were copied for the launch and are not
    /// what they were: the game wrote them (its settings, a cache). Put into
    /// the game folder, where the game writes them without a mirror; a file
    /// changed there meanwhile stays. Returns how many.
    pub(crate) fn return_written(&self, game_root: &Path) -> usize {
        let staged_root = self.dir.join("game");
        self.copies
            .iter()
            .filter(|c| {
                let (from, to) = (staged_root.join(&c.rel), game_root.join(&c.rel));
                let toolkit = c.rel.split('/').next().unwrap_or_default();
                !TOOLKIT_DIRS.contains(&toolkit)
                    && modified(&to) == c.modified
                    && from.is_file()
                    && !links::same_contents(&from, &to)
                    && crate::atomic::copy(&from, &to).is_ok()
            })
            .count()
    }

    /// The folder of the staged copy.
    pub fn dir(&self) -> &Path {
        &self.dir
    }

    /// Keeps the staged copy after this value is gone (`live install`:
    /// `live uninstall` removes it, [`remove_stale`]).
    pub fn keep(mut self) {
        self.removed = true;
    }

    /// Removes the staged copy (after the game exited).
    pub fn remove(mut self) -> Result<()> {
        self.removed = true;
        remove_dir(&self.dir)
    }
}

impl Drop for Overlay {
    fn drop(&mut self) {
        if !self.removed {
            let _ = remove_dir(&self.dir);
        }
    }
}

/// Makes `project` the last mod of `mods`, the mod manager of the staged
/// game: its workspace as it is on disk. A project without changes a mod
/// holds is no mod — and a mod of its id that is installed (the project as
/// it was installed into the game earlier) is switched off, so that the
/// launch shows the project as it is now. Replaced loose files (movies),
/// which no mod carries, are put into the staged game as they are.
fn stage_project(project: &Project, staged: &GameInstance, mods: &mut ModManager) -> Result<()> {
    let dir = project.workspace_dir().ok_or_else(|| {
        Error::InvalidArgument(format!(
            "the project in {} has no workspace of its own: it is built into the workspace of \
             the game, which is played as it is",
            project.root().display()
        ))
    })?;
    let ws = Workspace::exists(&dir)
        .then(|| Workspace::open_read_only(&dir))
        .transpose()?;
    let loose = |c: &&FileChange| matches!(c.key, FileKey::Loose(_));
    let for_a_mod = ws.as_ref().is_some_and(|ws| {
        ws.changes().next().is_some()
            || ws.new_streams().next().is_some()
            || ws.file_changes().any(|c| !loose(&c))
    });
    match &ws {
        Some(ws) if for_a_mod => {
            // Links to the project's payloads: nothing is copied.
            project.install_into(staged, mods, ws, Payloads::Linked)?;
        }
        _ => {
            let id = &project.config.project.id;
            if mods.get(id).is_some_and(|m| m.enabled) {
                mods.set_enabled(id, false)?;
            }
        }
    }
    for change in ws.iter().flat_map(|ws| ws.file_changes()).filter(loose) {
        let path = staged.root().join(change.key.name());
        // A link to the game's file; the write replaces the link.
        if std::fs::symlink_metadata(&path).is_err() {
            return Err(Error::InvalidArgument(format!(
                "{} is not a file of the game",
                change.key.name()
            )));
        }
        let ws = ws.as_ref().expect("a change is of a workspace");
        crate::atomic::write(&path, &ws.store().get(&change.payload)?)?;
    }
    Ok(())
}

/// The line of the module's configuration for the staged file of
/// `redirect` when that file is a resource patch (`None`: it is a file the
/// game opens as it is). A patch made for another file than the game's
/// own stream (a backup) names it: a file of the game folder by its path
/// there, any other by its absolute path.
fn patch_of(root: &Path, staged_root: &Path, redirect: &Redirect) -> Result<Option<PatchLine>> {
    use doctor_toolkit_live::resources::Patch;
    if !redirect.from.ends_with(".str") {
        return Ok(None);
    }
    // The key is lower case; the staged file has the game's spelling.
    let Some(path) = find_ignoring_case(staged_root, &redirect.from) else {
        return Ok(None);
    };
    let Ok(bytes) = std::fs::read(&path) else {
        return Ok(None);
    };
    if !Patch::is_patch(&bytes) {
        return Ok(None);
    }
    let patch = Patch::read(&mut &bytes[..])
        .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))?;
    let base = match patch.base {
        None => None,
        Some(base) => {
            let base = PathBuf::from(base);
            let text = match base.strip_prefix(root) {
                Ok(inside) => inside.to_string_lossy().replace('\\', "/"),
                Err(_) => game_path(&base).ok_or_else(|| {
                    Error::InvalidArgument(format!(
                        "{}: not a path the game can open",
                        base.display()
                    ))
                })?,
            };
            if !line_safe(&text) {
                return Err(Error::InvalidArgument(format!(
                    "{text}: the module's configuration cannot hold `#`, `|` or control characters"
                )));
            }
            Some(text)
        }
    };
    Ok(Some(PatchLine {
        from: redirect.from.clone(),
        to: redirect.to.clone(),
        base,
    }))
}

/// The file under `root` whose path is `rel` when case is ignored.
fn find_ignoring_case(root: &Path, rel: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in rel.split('/') {
        let direct = path.join(part);
        if std::fs::symlink_metadata(&direct).is_ok() {
            path = direct;
            continue;
        }
        let entry = std::fs::read_dir(&path).ok()?.flatten().find(|e| {
            e.file_name()
                .to_str()
                .is_some_and(|n| n.eq_ignore_ascii_case(part))
        })?;
        path = entry.path();
    }
    Some(path)
}

/// Removes a staged copy: its links, never what they point to.
fn remove_dir(dir: &Path) -> Result<()> {
    match std::fs::symlink_metadata(dir) {
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(Error::io(dir, e)),
        // `remove_dir_all` removes symbolic links themselves.
        Ok(_) => std::fs::remove_dir_all(dir).map_err(|e| Error::io(dir, e)),
    }
}

fn modified(path: &Path) -> Option<std::time::SystemTime> {
    std::fs::metadata(path).and_then(|m| m.modified()).ok()
}

/// Mirrors folders: real directories, a link for every file.
struct Mirror<'a> {
    kinds: &'a [LinkKind],
    copies: Vec<Copied>,
}

impl Mirror<'_> {
    fn folder(&mut self, from: &Path, to: &Path, rel: &str) -> Result<()> {
        let entries = std::fs::read_dir(from).map_err(|e| Error::io(from, e))?;
        for entry in entries {
            let entry = entry.map_err(|e| Error::io(from, e))?;
            let name = entry.file_name();
            let Some(name_str) = name.to_str() else {
                continue;
            };
            let rel_path = if rel.is_empty() {
                name_str.to_owned()
            } else {
                format!("{rel}/{name_str}")
            };
            if NOT_MIRRORED.contains(&rel_path.as_str()) {
                continue;
            }
            let path = entry.path();
            let target = to.join(&name);
            // Follows links: a linked folder of the game is a folder here.
            let Ok(meta) = std::fs::metadata(&path) else {
                continue;
            };
            if meta.is_dir() {
                std::fs::create_dir_all(&target).map_err(|e| Error::io(&target, e))?;
                self.folder(&path, &target, &rel_path)?;
            } else {
                self.file(&path, &target, rel_path, meta.len())?;
            }
        }
        Ok(())
    }

    fn file(&mut self, path: &Path, target: &Path, rel: String, size: u64) -> Result<()> {
        let mut failed = None;
        for &kind in self.kinds {
            let made = if kind == LinkKind::Hard && links::written_in_place(&rel, size) {
                let modified = modified(path);
                std::fs::copy(path, target).map(|_| {
                    self.copies.push(Copied {
                        rel: rel.clone(),
                        modified,
                    });
                })
            } else {
                links::make(kind, path, target)
            };
            match made {
                Ok(()) => return Ok(()),
                Err(e) => failed = Some(e),
            }
        }
        let e = failed.unwrap_or_else(|| std::io::Error::other("no way to link files"));
        Err(Error::io(
            target,
            std::io::Error::new(
                e.kind(),
                format!(
                    "cannot link {} here ({e}); the changes can be written into the game instead",
                    path.display()
                ),
            ),
        ))
    }
}

/// A redirect of the game path `rel` to a file outside the game.
fn redirect_to(rel: &str, file: &Path) -> Result<Redirect> {
    let to = game_path(file).ok_or_else(|| {
        Error::InvalidArgument(format!("{}: not a path the game can open", file.display()))
    })?;
    redirect(rel, to)
}

fn redirect(rel: &str, to: String) -> Result<Redirect> {
    let from = doctor_toolkit_live::files::key(rel)
        .ok_or_else(|| Error::InvalidArgument(format!("{rel}: not a path in the game folder")))?;
    if !line_safe(&from) || !line_safe(&to) {
        return Err(Error::InvalidArgument(format!(
            "{rel} -> {to}: the module's configuration cannot hold `#`, `|` or control characters"
        )));
    }
    Ok(Redirect { from, to })
}

/// The redirects of the staged copy `staged` of the game `root`: files that
/// are no longer links to the same file of the game (or unchanged copies).
fn collect(root: &Path, staged: &Path, rel: &str, out: &mut Vec<Redirect>) -> Result<()> {
    let entries = std::fs::read_dir(staged).map_err(|e| Error::io(staged, e))?;
    let mut names: BTreeSet<String> = BTreeSet::new();
    for entry in entries {
        let entry = entry.map_err(|e| Error::io(staged, e))?;
        if let Some(name) = entry.file_name().to_str() {
            names.insert(name.to_owned());
        }
    }
    for name in names {
        let rel_path = if rel.is_empty() {
            name.clone()
        } else {
            format!("{rel}/{name}")
        };
        if rel.is_empty() && TOOLKIT_DIRS.contains(&name.as_str()) {
            continue;
        }
        let path = staged.join(&name);
        let meta = std::fs::symlink_metadata(&path).map_err(|e| Error::io(&path, e))?;
        if meta.is_dir() {
            collect(root, &path, &rel_path, out)?;
        } else if meta.file_type().is_symlink() {
            let target = std::fs::read_link(&path).map_err(|e| Error::io(&path, e))?;
            if target == root.join(&rel_path) {
                continue;
            }
            // Another file of the game under this name (the archives one
            // number up), or something outside it.
            match target.strip_prefix(root) {
                Ok(other) => {
                    let other = other.to_string_lossy().replace('\\', "/");
                    out.push(redirect(&rel_path, other)?);
                }
                Err(_) => out.push(redirect_to(&rel_path, &target)?),
            }
        } else {
            let own = root.join(&rel_path);
            let unchanged = links::same_file(&path, &own)
                || (links::written_in_place(&rel_path, meta.len())
                    && links::same_contents(&path, &own));
            // A hard link to another file of the game (the archives one
            // number up) is that file under this name.
            if !unchanged {
                out.push(redirect_to(&rel_path, &path)?);
            }
        }
    }
    Ok(())
}

#[cfg(test)]
mod tests;
