//! The trial installation: the mod file goes into a temporary copy of the
//! game, is read back and removed, and the copy must be what it was.
//!
//! The copy is made of links to the files of the game ([`links`]), so only
//! the files the mod writes take room. Everything that writes replaces a
//! file as a whole ([`crate::atomic`]) and never writes through a link; the
//! game folder stays as it is. What the toolkit wrote into the game before —
//! other mods, a workspace — is taken back **in the copy**
//! ([`restore_originals`]); then the mods the checked mod names as its
//! dependencies are installed there from the game's mod manager, and
//! nothing else, so a missing dependency shows.
//!
//! Executable code of a mod is put into the copy like its data. The game of
//! the copy is never started, so the code never runs, and the player's
//! answer about it (`mods/native.json` of the game) is neither read nor
//! changed.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::time::Duration;

use super::{Code, Issue, Place, Trial};
use crate::container::ustream::ResourceHeader;
use crate::game::{BACKUP_DIR, GameInstance};
use crate::mods::manager::{ModApplyOptions, Problem, Subject};
use crate::mods::{Choice, ModManager, ModManifest, native};
use crate::play::links::{self, LinkKind};
use crate::play::overlay::{self, TOOLKIT_DIRS};
use crate::workspace::ledger::{LEDGER_FILE, Ledger};
use crate::workspace::restore::restore_originals;
use crate::workspace::store::sha256_hex;
use crate::workspace::{
    AddedResourceEdit, Change, FileKey, NewResourceEdit, NewStream, ResourceEdit, Workspace, files,
};
use crate::{Error, Result};

/// A folder of an earlier check that was stopped is removed after this time.
const STALE: Duration = Duration::from_secs(6 * 3600);

/// The folder of one check, removed with it.
pub(super) struct Work(PathBuf);

impl Work {
    /// `<cache dir>/doctor-toolkit/release-<crc32 of the game path>-<process>-<number>`.
    /// `parent`: another folder than the cache dir.
    pub fn new(root: &Path, parent: Option<&Path>) -> Result<Self> {
        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT: AtomicU32 = AtomicU32::new(0);
        let near = overlay::default_dir(root).ok_or_else(|| {
            Error::InvalidArgument("no folder for temporary files (no HOME or LOCALAPPDATA)".into())
        })?;
        let name = near
            .file_name()
            .map(|n| n.to_string_lossy().replace("overlay-", "release-"))
            .unwrap_or_default();
        let parent = parent
            .or(near.parent())
            .map_or_else(|| near.clone(), Path::to_path_buf);
        for entry in std::fs::read_dir(&parent).into_iter().flatten().flatten() {
            let old = |m: std::fs::Metadata| {
                m.modified()
                    .is_ok_and(|t| t.elapsed().is_ok_and(|e| e > STALE))
            };
            if entry.file_name().to_string_lossy().starts_with("release-")
                && entry.metadata().is_ok_and(old)
            {
                let _ = std::fs::remove_dir_all(entry.path());
            }
        }
        let number = NEXT.fetch_add(1, Ordering::Relaxed);
        let dir = parent.join(format!("{name}-{}-{number}", std::process::id()));
        std::fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
        Ok(Self(dir))
    }

    pub fn dir(&self) -> &Path {
        &self.0
    }
}

impl Drop for Work {
    fn drop(&mut self) {
        // Removes links themselves, never what they point to.
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Checks the content of the mod: on the copy — the original game with the
/// dependencies of the mod — and a workspace on it with what the mod with
/// the chosen variants changes.
pub(super) type Content<'a> =
    &'a mut dyn FnMut(&GameInstance, &Workspace, &ModManifest, &mut Vec<Issue>) -> Result<()>;

/// A file of the game the copy has a link to, as it was when it was linked.
#[derive(Debug, Clone, PartialEq, Eq)]
struct Linked {
    path: PathBuf,
    size: u64,
    modified: Option<std::time::SystemTime>,
}

impl Linked {
    fn of(path: PathBuf, meta: &std::fs::Metadata) -> Self {
        Self {
            path,
            size: meta.len(),
            modified: meta.modified().ok(),
        }
    }

    /// Whether the game still has the file as it was. A write through a link
    /// would change the game itself; nothing does that, and this would tell.
    fn untouched(&self) -> bool {
        std::fs::metadata(&self.path).is_ok_and(|m| Self::of(self.path.clone(), &m) == *self)
    }
}

/// Links every file under `from` into `to`, except what `skip` names.
fn mirror(
    from: &Path,
    to: &Path,
    rel: &str,
    kinds: &[LinkKind],
    skip: &dyn Fn(&str) -> bool,
    linked: &mut BTreeMap<String, Linked>,
) -> Result<()> {
    std::fs::create_dir_all(to).map_err(|e| Error::io(to, e))?;
    for entry in std::fs::read_dir(from).map_err(|e| Error::io(from, e))? {
        let entry = entry.map_err(|e| Error::io(from, e))?;
        let name = entry.file_name();
        let Some(text) = name.to_str() else { continue };
        let rel = match rel {
            "" => text.to_owned(),
            _ => format!("{rel}/{text}"),
        };
        let (path, target) = (entry.path(), to.join(&name));
        // Follows links; a link to nothing is nothing the game reads.
        let Ok(meta) = std::fs::metadata(&path) else {
            continue;
        };
        if skip(&rel) {
            continue;
        }
        if meta.is_dir() {
            mirror(&path, &target, &rel, kinds, skip, linked)?;
        } else {
            let mut made = Err(std::io::Error::other("no way to link files"));
            for &kind in kinds {
                made = links::make(kind, &path, &target);
                if made.is_ok() {
                    break;
                }
            }
            made.map_err(|e| Error::io(&target, e))?;
            linked.insert(rel, Linked::of(path, &meta));
        }
    }
    Ok(())
}

/// What is not needed of the toolkit's own folders: only the backups and the
/// records of what is written, for [`restore_originals`]. The list of who
/// wrote is made anew ([`Ledger::for_copy`]): the game's names folders
/// outside the copy.
fn not_mirrored(rel: &str) -> bool {
    let ours = TOOLKIT_DIRS
        .iter()
        .any(|d| rel == *d || rel.starts_with(&format!("{d}/")));
    let wanted = [
        BACKUP_DIR,
        "_doctor_toolkit/mods/applied.json",
        "_doctor_toolkit/workspace/applied.json",
    ];
    ours && !wanted.iter().any(|w| {
        *w == rel || w.starts_with(&format!("{rel}/")) || rel.starts_with(&format!("{w}/"))
    })
}

/// What a file of the copy was before the mod was installed.
enum Was {
    /// The file of the game at this path.
    Linked(Linked),
    /// A file of its own (a restored original, data of a dependency).
    Hash(String),
}

/// The files of the copy, without the toolkit's folders.
fn files_of(dir: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let rel = match rel {
            "" => name,
            _ => format!("{rel}/{name}"),
        };
        if TOOLKIT_DIRS.contains(&rel.as_str()) {
            continue;
        }
        let kind = entry.file_type().map_err(|e| Error::io(dir, e))?;
        if kind.is_dir() {
            files_of(&entry.path(), &rel, out)?;
        } else {
            out.push(rel);
        }
    }
    Ok(())
}

fn state(copy: &Path, linked: &BTreeMap<String, Linked>) -> Result<BTreeMap<String, Was>> {
    let mut files = Vec::new();
    files_of(copy, "", &mut files)?;
    files
        .into_iter()
        .map(|rel| {
            let path = copy.join(&rel);
            let was = match linked.get(&rel) {
                Some(of) if links::same_file(&path, &of.path) => Was::Linked(of.clone()),
                _ => Was::Hash(hash(&path)?),
            };
            Ok((rel, was))
        })
        .collect()
}

fn hash(path: &Path) -> Result<String> {
    let data = std::fs::read(path).map_err(|e| Error::io(path, e))?;
    Ok(sha256_hex(&data))
}

/// Files of the copy that are not what they were: `(path, what)`.
fn differences(copy: &Path, before: &BTreeMap<String, Was>) -> Result<Vec<(String, &'static str)>> {
    let mut files = Vec::new();
    files_of(copy, "", &mut files)?;
    let mut out: Vec<(String, &'static str)> = files
        .iter()
        .filter(|f| !before.contains_key(*f))
        .map(|f| (f.clone(), "left in the game folder"))
        .collect();
    for (rel, was) in before {
        let path = copy.join(rel);
        if std::fs::symlink_metadata(&path).is_err() {
            out.push((rel.clone(), "gone"));
            continue;
        }
        if let Was::Linked(of) = was
            && !of.untouched()
        {
            out.push((rel.clone(), "the file of the game itself was changed"));
            continue;
        }
        let same = match was {
            Was::Linked(of) => {
                links::same_file(&path, &of.path) || links::same_contents(&path, &of.path)
            }
            Was::Hash(sha256) => hash(&path)? == *sha256,
        };
        if !same {
            out.push((rel.clone(), "other bytes than before"));
        }
    }
    Ok(out)
}

/// Installs, reads back and removes the mod in `package`; see the module.
/// A mod with variants is tried with each of them
/// ([`ModManifest::choices_to_try`]): what only some of them have is said
/// with their names. `None`: the game cannot be copied, which is said in
/// `issues`; without a trial inside, the mod could not be installed.
pub(super) fn run(
    game: &GameInstance,
    work: &Work,
    package: &Path,
    manifest: &ModManifest,
    progress: &mut dyn FnMut(&str),
    issues: &mut Vec<Issue>,
    content: Content<'_>,
) -> Result<Option<Option<Trial>>> {
    progress("copying the game (links)");
    let root = std::path::absolute(game.root()).map_err(|e| Error::io(game.root(), e))?;
    let copy = work.dir().join("game");
    if let Some(files) = crate::game::write::unfinished(&root) {
        issues.push(Issue::warning(
            Code::NotTried,
            Place::Mod,
            format!(
                "a write into the game files stopped half way ({}); the next write into the \
                 game or Restore originals undoes it, then check the mod again",
                crate::mods::list_some(&files)
            ),
        ));
        return Ok(None);
    }
    let sample = crate::play::find_executable(&root)
        .or_else(|| game.streams().first().map(|s| s.path.clone()));
    let kinds = match sample.map(|s| links::usable(&s, work.dir())) {
        Some(Ok(LinkKind::Hard)) => vec![LinkKind::Hard, LinkKind::Symbolic],
        Some(Err(why)) => {
            issues.push(Issue::warning(Code::NotTried, Place::Mod, why));
            return Ok(None);
        }
        _ => links::KINDS.to_vec(),
    };
    let mut linked = BTreeMap::new();
    mirror(&root, &copy, "", &kinds, &not_mirrored, &mut linked)?;
    if let Some(list) = Ledger::for_copy(&root)? {
        crate::atomic::write(&copy.join(LEDGER_FILE), &list)?;
    }
    let staged = GameInstance::open(&copy)?;
    for warning in restore_originals(&staged)?.warnings {
        issues.push(Issue::warning(
            Code::NotTried,
            Place::Mod,
            format!("the copy of the game may not be the original: {warning}"),
        ));
    }
    let ours = copy.join(TOOLKIT_DIRS[0]);
    if ours.exists() {
        std::fs::remove_dir_all(&ours).map_err(|e| Error::io(&ours, e))?;
    }

    // The mods it needs, and theirs, as the player would have them.
    let staged = GameInstance::open(&copy)?;
    let mut manager = ModManager::open(&staged)?;
    let with = install_dependencies(&root, work, &staged, &mut manager, manifest, issues)?;
    if !with.is_empty() {
        let options = ModApplyOptions {
            ignore_compatibility: true,
            ..Default::default()
        };
        if let Err(error) = manager.apply(&staged, options) {
            issues.push(Issue::warning(
                Code::NotTried,
                Place::Mod,
                format!("the mods it needs could not be written: {error}"),
            ));
            return Ok(None);
        }
    }
    let before = state(&copy, &linked)?;
    let staged = GameInstance::open(&copy)?;
    let unreadable = staged.build_index(|_| {}).1.len();
    drop(manager);

    let copied = Copied {
        game,
        work,
        copy: &copy,
        ours: &ours,
        before: &before,
        unreadable,
        with: &with,
        package,
    };
    let choices = manifest.choices_to_try();
    let count = choices.len();
    let mut trial = None;
    let mut told: Vec<Issue> = Vec::new();
    for (n, (choice, words)) in choices.into_iter().enumerate() {
        let mut say = |what: &str| match count {
            1 => progress(what),
            _ => progress(&format!("{what} ({} of {count})", n + 1)),
        };
        let mut found = Vec::new();
        let done = copied.try_choice(manifest, &choice, &mut say, &mut found, content)?;
        // What the mod has with its default variants is said once.
        found.retain(|issue| !told.contains(issue));
        told.extend(found.iter().cloned());
        for mut issue in found {
            if !words.is_empty() {
                issue.what = format!("\u{201c}{words}\u{201d}: {}", issue.what);
            }
            issues.push(issue);
        }
        match (n, done) {
            (0, done) => trial = done,
            (_, None) => {
                if let Some(all) = &mut trial {
                    all.restored = false;
                }
            }
            (_, Some(one)) => {
                if let Some(all) = &mut trial {
                    all.variants.push(words);
                    all.resources_read += one.resources_read;
                    all.restored &= one.restored;
                }
            }
        }
        if n == 0 && trial.is_none() {
            break;
        }
    }
    Ok(Some(trial))
}

/// The copy of the game with the mods the checked one needs.
struct Copied<'a> {
    game: &'a GameInstance,
    work: &'a Work,
    copy: &'a Path,
    /// The toolkit's folder in the copy.
    ours: &'a Path,
    before: &'a BTreeMap<String, Was>,
    unreadable: usize,
    with: &'a [String],
    package: &'a Path,
}

impl Copied<'_> {
    /// Tries the mod with one choice of its variants. `None`: it could not
    /// be installed.
    fn try_choice(
        &self,
        package_manifest: &ModManifest,
        choice: &Choice,
        progress: &mut dyn FnMut(&str),
        issues: &mut Vec<Issue>,
        content: Content<'_>,
    ) -> Result<Option<Trial>> {
        let Self {
            game,
            work,
            copy,
            ours,
            before,
            unreadable,
            with,
            package,
        } = *self;
        let manifest = &package_manifest.chosen(choice);
        let staged = GameInstance::open(copy)?;
        let mut manager = ModManager::open(&staged)?;
        crate::work::check()?;
        progress("installing the mod into the copy");
        let id = manifest.id.clone();
        if let Err(error) = manager.install_file_with(&staged, package, true, choice) {
            issues.push(Issue::error(
                Code::NotInstalled,
                Place::Mod,
                error.to_string(),
            ));
            return Ok(None);
        }
        if manifest.native.is_some() {
            native::set_consent(&manager, &id, Some(native::Answer::Code))?;
        }
        let contents = manager.contents_of(&staged, &id)?;
        let fits = compatibility(game, &staged, &manager, &id, issues)?;
        let mut trial = None;
        if fits {
            let options = ModApplyOptions {
                ignore_compatibility: true,
                ..Default::default()
            };
            match manager.apply(&staged, options) {
                Ok(report) => {
                    for warning in &report.warnings {
                        issues.push(Issue::warning(Code::FitNote, Place::Mod, warning.clone()));
                    }
                    let mut done = Trial {
                        with: with.to_vec(),
                        files_written: differences(copy, before)?.len(),
                        ..Trial::default()
                    };
                    crate::work::check()?;
                    progress("reading the mod back");
                    done.resources_read = read_back(copy, unreadable, manifest, &contents, issues)?;
                    crate::work::check()?;
                    progress("removing the mod from the copy");
                    remove(&staged, &mut manager, &id, !with.is_empty())?;
                    let left = differences(copy, before)?;
                    done.files_compared = before.len();
                    done.restored = left.is_empty();
                    for (file, what) in left {
                        issues.push(Issue::error(Code::NotRestored, Place::File { file }, what));
                    }
                    trial = Some(done);
                }
                Err(error) => issues.push(Issue::error(
                    Code::NotInstalled,
                    Place::Mod,
                    error.to_string(),
                )),
            }
        }

        // The copy as the original for the check of the content: what the
        // dependencies changed is the game the mod was made for. The records of
        // the mod manager come back for the next variant.
        if trial.is_none() && manager.get(&id).is_some() {
            let _ = manager.uninstall(&id);
        }
        drop(manager);
        if trial.as_ref().is_some_and(|t| t.restored) || !fits {
            let aside = work.dir().join("toolkit");
            let had = ours.exists();
            if had {
                std::fs::rename(ours, &aside).map_err(|e| Error::io(ours, e))?;
            }
            let checked = (|| {
                let copy_game = GameInstance::open(copy)?;
                progress("checking the content");
                match workspace_of(&copy_game, work, package, manifest, contents) {
                    Ok(ws) => content(&copy_game, &ws, manifest, issues),
                    Err(error) => {
                        issues.push(Issue::warning(
                            Code::NotTried,
                            Place::Mod,
                            format!("the content of the mod could not be checked: {error}"),
                        ));
                        Ok(())
                    }
                }
            })();
            if ours.exists() {
                std::fs::remove_dir_all(ours).map_err(|e| Error::io(ours, e))?;
            }
            if had {
                std::fs::rename(&aside, ours).map_err(|e| Error::io(ours, e))?;
            }
            checked?;
        }
        Ok(trial)
    }
}

/// Takes the mod out as a player does: uninstalled, then the other mods
/// written again, or everything put back when there are none.
fn remove(staged: &GameInstance, manager: &mut ModManager, id: &str, others: bool) -> Result<()> {
    manager.uninstall(id)?;
    if others {
        let options = ModApplyOptions {
            ignore_compatibility: true,
            ..Default::default()
        };
        manager.apply(staged, options)?;
    } else {
        manager.unapply(staged, false)?;
    }
    Ok(())
}

/// Installs the mods `manifest` needs into the copy, from the mod manager of
/// the game in `root`: enabled there or not. Returns their ids in load order.
fn install_dependencies(
    root: &Path,
    work: &Work,
    staged: &GameInstance,
    manager: &mut ModManager,
    manifest: &ModManifest,
    issues: &mut Vec<Issue>,
) -> Result<Vec<String>> {
    if manifest.depends.is_empty() {
        return Ok(Vec::new());
    }
    let here = match crate::mods::mods_dir(root).is_dir() {
        true => Some(ModManager::open(&GameInstance::open(root)?)?),
        false => None,
    };
    let mut needed = std::collections::BTreeSet::new();
    for id in manifest.depends.keys() {
        match here
            .as_ref()
            .and_then(|m| m.get(id))
            .filter(|m| m.problem.is_none())
        {
            Some(_) => {
                needed.insert(id.clone());
                needed.extend(here.iter().flat_map(|m| m.dependencies(id)));
            }
            None => issues.push(Issue::warning(
                Code::DependencyNotHere,
                Place::Dependency { id: id.clone() },
                "the mod is not installed in the mod manager of this game",
            )),
        }
    }
    needed.remove(&manifest.id);
    let Some(here) = here else {
        return Ok(Vec::new());
    };
    let mut out = Vec::new();
    for m in here
        .mods()
        .iter()
        .filter(|m| needed.contains(&m.id) && m.problem.is_none())
    {
        let file = work.dir().join(format!("needed-{}.zip", m.id));
        here.export(&m.id, &file)?;
        manager.install_file(staged, &file, true)?;
        if m.manifest.native.is_some() {
            native::set_consent(manager, &m.id, Some(native::Answer::Code))?;
        }
        out.push(m.id.clone());
    }
    Ok(out)
}

/// What the mod manager says about the mod in the copy. Returns whether it
/// can be written.
fn compatibility(
    game: &GameInstance,
    staged: &GameInstance,
    manager: &ModManager,
    id: &str,
    issues: &mut Vec<Issue>,
) -> Result<bool> {
    let known = ModManager::open(game).ok();
    let mut fits = true;
    for issue in manager
        .check(staged)?
        .iter()
        .filter(|issue| issue.mod_id == id)
    {
        let place = match &issue.subject {
            Subject::Resource(key) => super::resource(key),
            Subject::Stream(stream) => Place::Stream {
                stream: stream.clone(),
            },
            Subject::Mod => Place::Mod,
        };
        // An installed mod the checked one does not name, that has what is
        // missing.
        let giver = known.as_ref().and_then(|known| {
            known.mods().iter().find(|m| {
                m.id != id
                    && manager.get(&m.id).is_none()
                    && match (&issue.subject, &issue.problem) {
                        (
                            Subject::Resource(key),
                            Problem::StreamMissing
                            | Problem::ResourceMissing
                            | Problem::OriginalDiffers { .. },
                        ) => {
                            m.manifest.new_stream(&key.stream).is_some()
                                || m.manifest.resources.iter().any(|r| r.key == *key)
                        }
                        _ => false,
                    }
            })
        });
        match &issue.problem {
            // Said already; the rest of the mod is tried without it.
            Problem::DependencyMissing { .. } => {}
            _ if giver.is_some() => {
                let giver = giver.expect("just looked at");
                fits &= !issue.is_fatal();
                issues.push(Issue::error(
                    Code::MissingDependency,
                    Place::Dependency {
                        id: giver.id.clone(),
                    },
                    format!(
                        "{}: the installed mod \u{201c}{}\u{201d} changes it, and the \
                         dependencies do not name that mod ({})",
                        issue.subject,
                        giver.manifest.name,
                        issue.describe()
                    ),
                ));
            }
            // The toolkit here cannot install code: not the mod's fault.
            Problem::Native { .. } => {
                fits &= !issue.is_fatal();
                issues.push(Issue::warning(Code::NotTried, Place::Mod, issue.describe()));
            }
            _ if issue.is_fatal() => {
                fits = false;
                issues.push(Issue::error(Code::DoesNotFit, place, issue.describe()));
            }
            problem if problem.is_notice() => {
                issues.push(Issue::advice(Code::FitNote, place, issue.describe()));
            }
            _ => issues.push(Issue::warning(Code::FitNote, place, issue.describe())),
        }
    }
    // Without a mod it needs the manager writes nothing.
    fits &= !manager
        .check(staged)?
        .iter()
        .any(|i| i.mod_id == id && matches!(i.problem, Problem::DependencyMissing { .. }));
    Ok(fits)
}

/// Reads the copy with the mod as the toolkit reads a game: the streams, the
/// resources of the mod, its files. Returns how many resources have the data
/// of the mod or are gone when it removes them.
fn read_back(
    copy: &Path,
    unreadable: usize,
    manifest: &ModManifest,
    contents: &[(Change, Vec<u8>)],
    issues: &mut Vec<Issue>,
) -> Result<usize> {
    let mut error = |place: Place, what: String| {
        issues.push(Issue::error(Code::NotReadBack, place, what));
    };
    let game = match GameInstance::open(copy) {
        Ok(game) => game,
        Err(e) => {
            error(
                Place::Mod,
                format!("the game with the mod does not open: {e}"),
            );
            return Ok(0);
        }
    };
    let (_, failed) = game.build_index(|_| {});
    if failed.len() > unreadable {
        for (stream, e) in &failed {
            let stream = game.streams()[*stream].stream_name();
            error(Place::Stream { stream }, format!("cannot be read: {e}"));
        }
    }
    for stream in &manifest.streams {
        if game.find_stream(&stream.name).is_none() {
            let place = Place::Stream {
                stream: stream.name.clone(),
            };
            error(place, "no table of contents lists the stream".into());
        }
    }
    let mut good = 0;
    let mut open: Option<(String, crate::game::StreamFile)> = None;
    for (change, data) in contents {
        let key = &change.key;
        if open.as_ref().is_none_or(|(name, _)| *name != key.stream) {
            open = match game.find_stream(&key.stream).map(|s| game.open_stream(s)) {
                Some(Ok(file)) => Some((key.stream.clone(), file)),
                _ => None,
            };
        }
        let found = open.as_ref().and_then(|(_, file)| {
            key.find_in(file.layout())
                .and_then(|at| file.resource_data(at).ok())
        });
        match found {
            Some(_) if change.removed => error(
                super::resource(key),
                "the mod removes the resource, and it is still in the game file".into(),
            ),
            None if change.removed => good += 1,
            Some(found) if found == *data => good += 1,
            Some(_) => error(
                super::resource(key),
                "the game file has other data than the mod".into(),
            ),
            None => error(
                super::resource(key),
                "the resource is not in the game file".into(),
            ),
        }
    }
    Ok(good)
}

/// A workspace on the copy with what the mod changes.
fn workspace_of(
    game: &GameInstance,
    work: &Work,
    package: &Path,
    manifest: &ModManifest,
    contents: Vec<(Change, Vec<u8>)>,
) -> Result<Workspace> {
    const LABEL: &str = "the mod";
    let dir = work.dir().join("workspace");
    if dir.exists() {
        std::fs::remove_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
    }
    let mut ws = Workspace::create(dir, game)?;
    // A stream of the mod may have another one of it as its parent.
    let mut left: Vec<&NewStream> = manifest.streams.iter().collect();
    while !left.is_empty() {
        let count = left.len();
        let mut failed = None;
        let mut later = Vec::new();
        for stream in left {
            if let Err(error) = ws.add_stream(game, stream.clone()) {
                failed = Some(error);
                later.push(stream);
            }
        }
        left = later;
        if left.len() == count {
            return Err(failed.expect("a stream was refused"));
        }
    }
    let mut added = Vec::new();
    let mut removed = Vec::new();
    let mut replaced: BTreeMap<String, Vec<(Change, Vec<u8>)>> = BTreeMap::new();
    for (change, data) in contents {
        if change.removed {
            removed.push(change.key);
            continue;
        }
        match &change.added {
            Some(a) => added.push(AddedResourceEdit {
                order: a.order,
                resource: NewResourceEdit {
                    stream: change.key.stream.clone(),
                    header: ResourceHeader {
                        mem_policy: a.mem_policy,
                        alignment: a.alignment,
                        type_id: change.key.type_id,
                        ids: change.key.ids,
                        data_size: 0,
                    },
                    data,
                    storage: change.storage,
                    before: a.before.clone(),
                },
            }),
            None => replaced
                .entry(change.key.stream.clone())
                .or_default()
                .push((change, data)),
        }
    }
    if !added.is_empty() {
        ws.put_added_resources(game, LABEL, &added)?;
    }
    for (name, list) in replaced {
        // What is not there is told by the mod manager's check.
        let Some(stream) = game.find_stream(&name) else {
            continue;
        };
        let file = game.open_stream(stream)?;
        let edits: Vec<ResourceEdit> = list
            .into_iter()
            .filter_map(|(change, data)| {
                Some(ResourceEdit {
                    index: change.key.find_in(file.layout())?,
                    data,
                    storage: change.storage,
                })
            })
            .collect();
        ws.set_resources(game, LABEL, stream, &edits)?;
    }
    if !removed.is_empty() {
        ws.remove_resources(game, LABEL, &removed)?;
    }
    if !manifest.files.is_empty() {
        let mut archive = crate::mods::ModArchive::open(package)?;
        let mut new = Vec::new();
        for file in &manifest.files {
            let data = archive.read_payload(&file.payload)?;
            let key: &FileKey = &file.key;
            // The sound of a new voice line is not in the game.
            if files::original_data(game.root(), key).is_err() {
                new.push((key.clone(), data));
            } else {
                ws.set_file(game, key, data, LABEL)?;
            }
        }
        ws.change_resources_and_new_files(game, LABEL, &[], new)?;
    }
    Ok(ws)
}

/// The differences after a mirror of the game in `root` was changed by hand:
/// a file left, a file written, a file deleted.
#[cfg(test)]
pub(super) fn compare_for_tests(root: &Path, work: &Path) -> Vec<(String, &'static str)> {
    let copy = work.join("game");
    let mut linked = BTreeMap::new();
    mirror(root, &copy, "", &links::KINDS, &not_mirrored, &mut linked).unwrap();
    let before = state(&copy, &linked).unwrap();
    assert!(differences(&copy, &before).unwrap().is_empty());
    crate::atomic::write(&copy.join("gf2/left.str"), b"x").unwrap();
    crate::atomic::write(&copy.join("gf2/level.str"), b"y").unwrap();
    std::fs::remove_file(copy.join("gf2/level.toc")).unwrap();
    // A write that went through a link into the game.
    std::fs::write(root.join("gf2/town.str"), b"through").unwrap();
    let mut out = differences(&copy, &before).unwrap();
    out.sort();
    out
}
