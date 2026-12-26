//! Incremental deployment of a database project's STR/TOC changes to an
//! isolated directory. The archive is always the base, never a previous build.

use std::{
    collections::BTreeMap,
    fs,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};

use super::{Project, paths};
use crate::{
    Error, Result, asset_db, atomic,
    container::ustream::StreamLayout,
    game::GameInstance,
    work,
    workspace::{ApplyReport, Change, Workspace, deploy, store::sha256_hex},
};

const MANIFEST: &str = ".doctor-assembly.json";
const LOCK: &str = ".doctor-assembly.lock";
const FORMAT: u32 = 1;

#[derive(Debug, Default)]
pub struct AssemblyReport {
    pub written: Vec<String>,
    pub reused: Vec<String>,
    pub removed: Vec<String>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq)]
struct Manifest {
    format: u32,
    snapshot: String,
    project: String,
    files: BTreeMap<String, Record>,
}

#[derive(Serialize, Deserialize, PartialEq, Eq, Clone)]
struct Record {
    /// Digest of the sorted workspace changes and optional stream definition.
    recipe: String,
    sha256: String,
}

fn invalid(reason: impl Into<String>) -> Error {
    Error::InvalidArgument(reason.into())
}

fn json(value: &impl Serialize) -> Result<Vec<u8>> {
    serde_json::to_vec(value).map_err(|e| invalid(e.to_string()))
}

impl Project {
    /// Write changed streams and affected tables only. The output must be
    /// empty or the verified result of this same project and database.
    pub fn assemble(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        out: &Path,
    ) -> Result<AssemblyReport> {
        self.check_snapshot(game)?;
        ws.check_snapshot(game)?;
        // A newly created document has no manifest until its first edit.
        // A saved, now empty workspace must still reconcile old outputs.
        if !ws.is_saved() {
            return Err(invalid(
                "the project has no saved changes to assemble. Save an edit or build the sources first",
            ));
        }
        ws.check_not_changed_on_disk()?;
        let db = game
            .database()
            .ok_or_else(|| invalid("assembly requires a database project"))?;
        let workspace = self
            .config
            .workspace_dir(self.root())
            .ok_or_else(|| invalid("expected a private workspace"))?;
        if paths::real_path(&workspace) != paths::real_path(ws.dir()) {
            return Err(invalid("the workspace does not belong to this project"));
        }
        if ws.file_changes().next().is_some() {
            return Err(invalid(
                "assembly supports STR and TOC only; the workspace also changes loose files",
            ));
        }
        work::check()?;
        db.check_output(out)?;
        let mut output = Output::open(out, self, db)?;
        let mut by_stream = BTreeMap::<&str, Vec<Change>>::new();
        for change in ws.changes() {
            by_stream
                .entry(&change.key.stream)
                .or_default()
                .push(change.clone());
        }
        for stream in ws.new_streams() {
            if game.find_stream(&stream.name).is_some()
                || stream.tocs.is_empty()
                || stream.tocs.iter().any(|t| {
                    !game
                        .tocs()
                        .iter()
                        .any(|file| file.rel_path.eq_ignore_ascii_case(t))
                })
            {
                return Err(invalid(format!("invalid new stream {}", stream.name)));
            }
            by_stream.entry(&stream.name).or_default();
        }
        let mut sizes = BTreeMap::new();
        work::stage(work::Stage::Preparing, by_stream.len() + game.tocs().len());
        for (name, changes) in by_stream {
            work::check()?;
            work::item(name);
            let added = ws.new_stream(name);
            let path = match added {
                Some(stream) => stream.rel_path(),
                None => game
                    .find_stream(name)
                    .map(|i| game.streams()[i].rel_path.clone())
                    .ok_or_else(|| invalid(format!("unknown stream {name}")))?,
            };
            asset_db::validate_path(&path)?;
            let recipe = sha256_hex(&json(&(&changes, added))?);
            let payload = |c: &Change| ws.store().get(&c.payload);
            let size = if let Some(old) = output
                .previous
                .files
                .get(&path)
                .filter(|r| r.recipe == recipe)
            {
                let size = output.sizes[&path];
                output.report.reused.push(path.clone());
                output.next.files.insert(path, old.clone());
                size
            } else {
                let (bytes, size) = if added.is_some() {
                    let bytes = deploy::build_new_stream(name, &changes, &payload)?;
                    let size = StreamLayout::parse(&bytes)?.total_data_size();
                    (bytes, size)
                } else {
                    let original = db.read(&path)?;
                    let mut report = ApplyReport::default();
                    let result = deploy::build_stream(
                        name,
                        &original,
                        &changes,
                        &payload,
                        &mut report,
                        None,
                    )?;
                    if !report.warnings.is_empty() {
                        return Err(invalid(report.warnings.join("\n")));
                    }
                    result
                };
                output.save(path, recipe, &bytes)?;
                size
            };
            sizes.insert(
                name,
                u32::try_from(size).map_err(|_| invalid(format!("stream {name} exceeds 4 GiB")))?,
            );
            work::advance();
        }
        for (i, file) in game.tocs().iter().enumerate() {
            work::check()?;
            let path = &file.rel_path;
            work::item(path);
            let mut table = game.load_toc(i)?;
            let mut changed = false;
            for (name, &size) in &sizes {
                if let Some(j) = table.find_file(name)
                    && table.files[j].data_size != size
                {
                    table.files[j].data_size = size;
                    changed = true;
                }
            }
            for stream in ws
                .new_streams()
                .filter(|s| s.tocs.iter().any(|t| path.eq_ignore_ascii_case(t)))
            {
                deploy::add_stream_entry(
                    &mut table,
                    stream,
                    stream.parent_in(path),
                    sizes[stream.name.as_str()] as u64,
                )?;
                changed = true;
            }
            if changed {
                output.save(path.clone(), String::new(), &table.to_bytes()?)?;
            }
            work::advance();
        }
        output.finish(ws)
    }
}

/// A temporary guard even for the first build when there is no manifest yet.
struct Lock(PathBuf);
impl Drop for Lock {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.0);
    }
}

struct Pending {
    path: PathBuf,
    new: Option<atomic::Staged>,
    old: Option<atomic::Staged>,
}

struct Output {
    dir: PathBuf,
    previous: Manifest,
    next: Manifest,
    sizes: BTreeMap<String, u64>,
    report: AssemblyReport,
    pending: Vec<Pending>,
    _lock: Lock,
}

impl Output {
    fn open(dir: &Path, project: &Project, db: &asset_db::Database) -> Result<Self> {
        if fs::symlink_metadata(dir).is_ok_and(|m| m.file_type().is_symlink()) {
            return Err(invalid("assembly directory must not be a symlink"));
        }
        fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        let dir = fs::canonicalize(dir).map_err(|e| Error::io(dir, e))?;
        db.check_output(&dir)?;
        let root = fs::canonicalize(project.root()).map_err(|e| Error::io(project.root(), e))?;
        if dir.starts_with(&root) || root.starts_with(&dir) || db.root().starts_with(&dir) {
            return Err(invalid(
                "choose an assembly directory separate from the project and database",
            ));
        }
        let path = dir.join(MANIFEST);
        let exists = match fs::symlink_metadata(&path) {
            Ok(m) if m.is_file() => true,
            Ok(_) => return Err(invalid("invalid assembly manifest")),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
            Err(e) => return Err(Error::io(&path, e)),
        };
        if !exists {
            // A cancelled first run may have created only empty directories.
            check_files(&dir, None)?;
        }
        let lock = dir.join(LOCK);
        fs::File::create_new(&lock).map_err(|e| Error::io(&lock, e))?;
        let lock = Lock(lock);
        let empty = || Manifest {
            format: FORMAT,
            snapshot: db.snapshot_sha256().into(),
            project: format!(
                "{}-{}",
                project.config.project.id,
                sha256_hex(root.as_os_str().as_encoded_bytes())
            ),
            files: BTreeMap::new(),
        };
        let next = empty();
        let previous = if exists {
            let bytes = fs::read(&path).map_err(|e| Error::io(&path, e))?;
            let old: Manifest = serde_json::from_slice(&bytes)
                .map_err(|e| invalid(format!("invalid assembly manifest: {e}")))?;
            if old.format != FORMAT || old.snapshot != next.snapshot || old.project != next.project
            {
                return Err(invalid(
                    "assembly belongs to a different project, snapshot or format",
                ));
            }
            old
        } else {
            empty()
        };
        check_files(&dir, Some(&previous))?;
        let mut sizes = BTreeMap::new();
        work::stage(work::Stage::Checking, previous.files.len());
        for (name, record) in &previous.files {
            work::check()?;
            let file = checked_path(&dir, name)?;
            let bytes = fs::read(&file).map_err(|e| Error::io(&file, e))?;
            if sha256_hex(&bytes) != record.sha256 {
                return Err(invalid(format!(
                    "assembled file {name} was changed externally"
                )));
            }
            if name.to_ascii_lowercase().ends_with(".str") {
                sizes.insert(name.clone(), StreamLayout::parse(&bytes)?.total_data_size());
            }
            work::advance();
        }
        Ok(Self {
            dir,
            previous,
            next,
            sizes,
            report: AssemblyReport::default(),
            pending: Vec::new(),
            _lock: lock,
        })
    }

    fn save(&mut self, name: String, recipe: String, bytes: &[u8]) -> Result<()> {
        let path = checked_path(&self.dir, &name)?;
        let sha256 = sha256_hex(bytes);
        let previous = self.previous.files.get(&name);
        if previous.is_some_and(|r| r.sha256 == sha256) {
            self.report.reused.push(name.clone());
        } else {
            if previous.is_none() && path.try_exists().map_err(|e| Error::io(&path, e))? {
                return Err(invalid(format!(
                    "assembly would overwrite an unrelated file: {name}"
                )));
            }
            self.stage(path, Some(bytes), previous.is_some())?;
            self.report.written.push(name.clone());
        }
        self.next.files.insert(name, Record { recipe, sha256 });
        Ok(())
    }

    // Keep at most one stream's data in memory. Back up files by hard link
    // where possible so a failed multi-file update can be rolled back.
    fn stage(&mut self, path: PathBuf, bytes: Option<&[u8]>, exists: bool) -> Result<()> {
        if let Some(parent) = path.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let old = if exists {
            Some(atomic::stage_link(&path, &path).or_else(|_| {
                atomic::stage(&path, &fs::read(&path).map_err(|e| Error::io(&path, e))?)
            })?)
        } else {
            None
        };
        let new = bytes.map(|bytes| atomic::stage(&path, bytes)).transpose()?;
        self.pending.push(Pending { path, new, old });
        Ok(())
    }

    fn finish(mut self, ws: &Workspace) -> Result<AssemblyReport> {
        let retired: Vec<_> = self
            .previous
            .files
            .keys()
            .filter(|name| !self.next.files.contains_key(*name))
            .cloned()
            .collect();
        for name in retired {
            self.stage(checked_path(&self.dir, &name)?, None, true)?;
            self.report.removed.push(name);
        }
        let manifest = self.dir.join(MANIFEST);
        let exists = manifest.is_file();
        if self.previous != self.next || !exists {
            self.stage(manifest, Some(&json(&self.next)?), exists)?;
        }
        ws.check_not_changed_on_disk()?;
        work::no_return()?;
        let mut done: Vec<(PathBuf, Option<atomic::Staged>)> = Vec::new();
        for file in self.pending {
            if let Err(e) = place(&file.path, file.new) {
                for (path, old) in done.into_iter().rev() {
                    place(&path, old)?;
                }
                return Err(e);
            }
            done.push((file.path, file.old));
        }
        Ok(self.report)
    }
}

fn place(path: &Path, staged: Option<atomic::Staged>) -> Result<()> {
    match staged {
        Some(file) => file.commit(),
        None => atomic::remove(path),
    }
}

/// No symlinks, untracked resources, or unrelated files belong in a
/// deployable overlay. Empty folders may remain after a cancelled build.
fn check_files(dir: &Path, previous: Option<&Manifest>) -> Result<()> {
    let mut folders = vec![dir.to_owned()];
    while let Some(folder) = folders.pop() {
        work::check()?;
        for entry in fs::read_dir(&folder).map_err(|e| Error::io(&folder, e))? {
            let entry = entry.map_err(|e| Error::io(&folder, e))?;
            let path = entry.path();
            let kind = entry.file_type().map_err(|e| Error::io(&path, e))?;
            if kind.is_dir() {
                folders.push(path);
                continue;
            }
            if kind.is_file()
                && let Some(manifest) = previous
                && let Some(rel) = path.strip_prefix(dir).ok().and_then(Path::to_str)
            {
                let name = rel.replace(std::path::MAIN_SEPARATOR, "/");
                if name == LOCK || name == MANIFEST || manifest.files.contains_key(&name) {
                    continue;
                }
            }
            return Err(invalid(format!(
                "unrelated file in assembly directory: {}",
                path.display()
            )));
        }
    }
    Ok(())
}

fn checked_path(dir: &Path, name: &str) -> Result<PathBuf> {
    asset_db::validate_path(name)?;
    let mut path = dir.to_owned();
    for part in name.split('/') {
        path.push(part);
        match fs::symlink_metadata(&path) {
            Ok(m) if m.file_type().is_symlink() => {
                return Err(invalid(format!("symlink in assembly: {name}")));
            }
            Ok(_) => {}
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
            Err(e) => return Err(Error::io(&path, e)),
        }
    }
    Ok(path)
}

#[cfg(test)]
mod tests;
