//! Writing several game files as one operation that a failure, the death of
//! the program or a power cut cannot leave half done.
//!
//! [`GameWrite`] puts the files in place; before the first of them changes, a
//! journal ([`JOURNAL_FILE`]) says what is about to be done and where the
//! files that go are kept. The journal goes when everything is in place: that
//! is the moment the write has happened. Whoever takes the lock of the game
//! files next ([`GameLock`]) and finds a journal undoes the write
//! ([`recover`]), so under the lock nobody ever sees half of one.
//!
//! What is written about the files (the record of the owner, `applied.json`,
//! and the list of what is written into the game, [`crate::workspace::ledger`])
//! belongs to the operation: it is written and put back with them.
//!
//! Undoing never deletes or replaces what somebody else put there meanwhile
//! (a store that verified the game): every step is undone only when the file
//! is the one that step left. What is found otherwise stays, and is told.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::fs;
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use super::{BACKUP_DIR, GameFile};
use crate::workspace::ledger::{Ledger, LedgerFile, WriterId};
use crate::workspace::{Deployment, FileStamp, GameLock};
use crate::{Error, Result, work};

/// Tool directory where a [`GameWrite`] keeps the files it replaces until
/// it is done.
pub const UNDO_DIR: &str = "_doctor_toolkit/undo";
/// The journal of the write under way.
pub const JOURNAL_FILE: &str = "_doctor_toolkit/undo/journal.json";
/// Tool directory where the versions of game files made by other programs
/// go when a write with `force` replaces them.
pub const SET_ASIDE_DIR: &str = "_doctor_toolkit/set-aside";

const JOURNAL_FORMAT: &str = "doctor_toolkit write journal";
const JOURNAL_VERSION: u32 = 1;
/// Below [`UNDO_DIR`]: the replaced files by their relative path, and the
/// records as they were, by number.
const KEPT: &str = "files";
const RECORDS: &str = "records";

/// Several game files changed as one operation.
///
/// Everything that can fail is done first: the new contents are written and
/// flushed next to their files ([`crate::atomic::Staged`]). [`Self::commit`]
/// then writes the journal, backs up every replaced file that has no backup
/// yet, and only after that puts the new files in place, one rename each,
/// with every replaced file kept in [`UNDO_DIR`]. When a step fails, the
/// files already put in place get their previous contents back and the
/// backups made by this write are removed: the game is as before. Dropped
/// without a commit, it changes nothing. The steps are done in the order they
/// were added.
///
/// It holds the lock of the game files ([`GameLock`]).
#[derive(Debug)]
pub struct GameWrite {
    root: PathBuf,
    /// How backups are made ([`super::make_backup`]).
    link_backups: bool,
    steps: Vec<WriteStep>,
    records: Vec<RecordFile>,
    /// Backups that go once the write is done: their files are the originals.
    spent: Vec<String>,
    /// Who writes, for the list of written files.
    by: String,
    _lock: GameLock,
}

#[derive(Debug)]
struct WriteStep {
    rel_path: String,
    path: PathBuf,
    action: WriteAction,
    /// What a [`WriteAction::Put`] puts there.
    new: Option<FileStamp>,
    /// Back the file up before it changes the first time.
    backup: bool,
    /// The contents are the game's original: nothing of the toolkit's.
    original: bool,
    /// Keep the replaced file here for good.
    aside: Option<String>,
    /// A failure of this step is told and does not undo the write.
    optional: bool,
}

#[derive(Debug)]
enum WriteAction {
    /// Puts the new contents in place (`None` once they are).
    Put(Option<crate::atomic::Staged>),
    Delete,
    /// Gives the file another name (relative path), which must be free.
    Rename(String),
}

/// A file about the game files that changes with them.
#[derive(Debug)]
struct RecordFile {
    path: PathBuf,
    /// Its contents while the write is under way, when they differ from
    /// those before: a program that knows no journal sees by them that the
    /// write did not finish.
    in_flight: Option<Vec<u8>>,
}

/// What is written about the files once they are in place.
#[derive(Debug, Default)]
pub(crate) struct Records {
    /// The new contents of files named by [`GameWrite::record`]; `None` for
    /// no file.
    pub files: Vec<(PathBuf, Option<Vec<u8>>)>,
    /// What the owners have in the game now, for the [`Ledger`].
    pub writers: Vec<(WriterId, Deployment)>,
    /// Paths another program's version of which is the game's original now.
    pub accepted: Vec<String>,
    /// Files that are in the game already and are to be put back like those
    /// written now.
    pub found: Vec<(String, LedgerFile)>,
}

/// What [`GameWrite::commit`] changed.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct WriteDone {
    /// Relative paths of the files written or deleted.
    pub written: Vec<String>,
    /// Relative paths of the files backed up by this write.
    pub backed_up: Vec<String>,
    /// Steps that failed and may ([`GameWrite::optional`]): the relative
    /// path and why.
    pub skipped: Vec<(String, String)>,
}

/// A failed [`GameWrite::commit`].
#[derive(Debug)]
pub struct WriteFailure {
    pub error: Error,
    /// Whether the game files are as they were before the write. When not,
    /// the journal is still there and the next program that takes
    /// [`GameLock`] undoes the write.
    pub unchanged: bool,
}

#[cfg(test)]
thread_local! {
    /// Tests: fail a [`GameWrite::commit`] of this thread after this many
    /// files are in place.
    pub(crate) static FAIL_WRITE_AFTER: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
    /// Tests: stop a [`GameWrite::commit`] of this thread after this many
    /// steps as if the process was killed: nothing is put back.
    pub(crate) static STOP_WRITE_AFTER: std::cell::Cell<Option<usize>> =
        const { std::cell::Cell::new(None) };
}

fn exists(path: &Path) -> bool {
    fs::symlink_metadata(path).is_ok()
}

/// A free name for `rel_path` in [`SET_ASIDE_DIR`], relative to `root`.
/// `taken` are names promised already.
fn aside_name(root: &Path, rel_path: &str, taken: &BTreeSet<String>) -> String {
    (1..)
        .map(|n| match n {
            1 => format!("{SET_ASIDE_DIR}/{rel_path}"),
            n => format!("{SET_ASIDE_DIR}/{rel_path}.{n}"),
        })
        .find(|place| !taken.contains(place) && !exists(&root.join(place)))
        .expect("some name is free")
}

impl GameWrite {
    /// A write into the game in `root`, which is not looked at.
    pub(crate) fn at(root: &Path) -> Result<Self> {
        Self::new(root, false)
    }

    pub(super) fn new(root: &Path, link_backups: bool) -> Result<Self> {
        Ok(Self {
            root: root.to_owned(),
            link_backups,
            steps: Vec::new(),
            records: Vec::new(),
            spent: Vec::new(),
            by: "direct".to_owned(),
            _lock: GameLock::acquire(root)?,
        })
    }

    /// Names who writes (`mods`, `workspace`) for the list of written files.
    pub(crate) fn written_by(&mut self, by: &str) {
        by.clone_into(&mut self.by);
    }

    /// Whether nothing is to be written.
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// Whether a step of this write puts, deletes or renames `rel_path`.
    pub(crate) fn touches(&self, rel_path: &str) -> bool {
        self.steps.iter().any(|s| {
            s.rel_path == rel_path || matches!(&s.action, WriteAction::Rename(to) if to == rel_path)
        })
    }

    /// Replaces the game file `file` with `contents`; it is backed up first.
    pub fn replace(&mut self, file: &GameFile, contents: &[u8]) -> Result<()> {
        self.replace_path(&file.rel_path, contents)
    }

    /// Replaces the game file `rel_path` with `contents`; it is backed up first.
    pub fn replace_path(&mut self, rel_path: &str, contents: &[u8]) -> Result<()> {
        self.put(rel_path, contents, true)
    }

    /// Says that the contents given for `rel_path` are the game's original.
    pub(crate) fn is_original(&mut self, rel_path: &str) {
        if let Some(step) = self.step_for(rel_path) {
            step.original = true;
        }
    }

    /// Puts the backup of the game file `rel_path` in its place.
    pub fn put_back(&mut self, rel_path: &str) -> Result<()> {
        let backup = self.root.join(BACKUP_DIR).join(rel_path);
        self.put_file(rel_path, &backup, true)
    }

    /// Puts a copy of the file `from`, a file of the game in the tool
    /// directory, at `rel_path`.
    pub(crate) fn copy_from(&mut self, rel_path: &str, from: &Path) -> Result<()> {
        self.put_file(rel_path, from, true)
    }

    /// Puts a copy of the file `from` in the place of `rel_path`, without a
    /// backup. `original`: it is the game's own.
    fn put_file(&mut self, rel_path: &str, from: &Path, original: bool) -> Result<()> {
        let mut source = fs::File::open(from).map_err(|e| Error::io(from, e))?;
        let mut stamp = None;
        let staged = self.stage(rel_path, |path| {
            crate::atomic::stage_with(path, |file| {
                let mut out = Hashing::new(file);
                std::io::copy(&mut source, &mut out)?;
                stamp = Some(out.stamp());
                Ok(())
            })
        })?;
        self.push(rel_path, WriteAction::Put(Some(staged)), stamp, false)?;
        if original {
            self.is_original(rel_path);
        }
        Ok(())
    }

    /// Like [`Self::put_back`], and the backup goes once the write is done.
    /// It takes no space where the file system knows links.
    pub(crate) fn restore(&mut self, rel_path: &str) -> Result<()> {
        let backup = self.root.join(BACKUP_DIR).join(rel_path);
        match self.stage(rel_path, |path| crate::atomic::stage_link(&backup, path)) {
            Ok(staged) => {
                let stamp = FileStamp::of_file_cached(&backup)?;
                self.push(rel_path, WriteAction::Put(Some(staged)), Some(stamp), false)?;
                self.is_original(rel_path);
            }
            Err(_) => self.put_back(rel_path)?,
        }
        self.spent.push(rel_path.to_owned());
        Ok(())
    }

    /// Lets the backup of `rel_path` go once the write is done.
    pub(crate) fn drop_backup(&mut self, rel_path: &str) {
        self.spent.push(rel_path.to_owned());
    }

    /// Writes the file `rel_path` the tool owns (a created stream), without a backup.
    pub fn create(&mut self, rel_path: &str, contents: &[u8]) -> Result<()> {
        self.put(rel_path, contents, false)
    }

    fn put(&mut self, rel_path: &str, contents: &[u8], backup: bool) -> Result<()> {
        let staged = self.stage(rel_path, |path| crate::atomic::stage(path, contents))?;
        crate::work::written_bytes(contents.len());
        let stamp = Some(FileStamp::of_data(contents));
        self.push(rel_path, WriteAction::Put(Some(staged)), stamp, backup)
    }

    /// Deletes the file `rel_path` the tool owns (a created stream).
    pub fn delete(&mut self, rel_path: &str) -> Result<()> {
        self.push(rel_path, WriteAction::Delete, None, false)
    }

    /// Renames the file `from` to `to` (relative paths). Refused when `to`
    /// exists at that moment.
    pub fn rename(&mut self, from: &str, to: &str) -> Result<()> {
        self.push(from, WriteAction::Rename(to.to_owned()), None, false)
    }

    /// Lets the step for `rel_path` fail without undoing the write; the
    /// reason is in [`WriteDone::skipped`].
    pub(crate) fn optional(&mut self, rel_path: &str) {
        if let Some(step) = self.step_for(rel_path) {
            step.optional = true;
        }
    }

    /// Keeps the file the step for `rel_path` replaces or deletes in
    /// [`SET_ASIDE_DIR`] for good: it is somebody else's. Returns where,
    /// relative to the game directory.
    pub fn keep_aside(&mut self, rel_path: &str) -> String {
        let taken = self.steps.iter().filter_map(|s| s.aside.clone()).collect();
        let place = aside_name(&self.root, rel_path, &taken);
        if let Some(step) = self.step_for(rel_path) {
            step.aside = Some(place.clone());
        }
        place
    }

    /// Takes the file at `path` into the operation: what
    /// [`Self::commit_with`] writes into it is put back when the write is
    /// undone. `in_flight` are its contents while the write is under way.
    pub(crate) fn record(&mut self, path: &Path, in_flight: Option<Vec<u8>>) {
        if !self.records.iter().any(|r| r.path == path) {
            self.records.push(RecordFile {
                path: path.to_owned(),
                in_flight,
            });
        }
    }

    /// The step that puts or deletes `rel_path`.
    fn step_for(&mut self, rel_path: &str) -> Option<&mut WriteStep> {
        self.steps
            .iter_mut()
            .find(|s| s.rel_path == rel_path && !matches!(s.action, WriteAction::Rename(_)))
    }

    fn stage(
        &self,
        rel_path: &str,
        stage: impl FnOnce(&Path) -> Result<crate::atomic::Staged>,
    ) -> Result<crate::atomic::Staged> {
        work::check()?;
        let path = self.root.join(rel_path);
        if let Some(parent) = path.parent() {
            crate::atomic::create_dirs(parent)?;
        }
        stage(&path)
    }

    fn push(
        &mut self,
        rel_path: &str,
        action: WriteAction,
        new: Option<FileStamp>,
        backup: bool,
    ) -> Result<()> {
        if !matches!(action, WriteAction::Rename(_)) && self.step_for(rel_path).is_some() {
            return Err(Error::InvalidArgument(format!(
                "{rel_path} is written twice in one operation"
            )));
        }
        self.steps.push(WriteStep {
            rel_path: rel_path.to_owned(),
            path: self.root.join(rel_path),
            action,
            new,
            backup,
            original: false,
            aside: None,
            optional: false,
        });
        Ok(())
    }

    /// Puts every file in place; see [`GameWrite`].
    pub fn commit(self) -> std::result::Result<WriteDone, WriteFailure> {
        self.commit_with(|_| Ok(Records::default()))
    }

    /// Like [`Self::commit`]. Once the files are in place, `finish` gives
    /// the new contents of the files named by [`Self::record`]; when it or
    /// writing them fails, everything is put back.
    pub(crate) fn commit_with(
        self,
        finish: impl FnOnce(&WriteDone) -> Result<Records>,
    ) -> std::result::Result<WriteDone, WriteFailure> {
        let root = self.root.clone();
        let nothing_done = |error| WriteFailure {
            error,
            unchanged: true,
        };
        let ledger = match Ledger::load(&root) {
            Ok(ledger) => ledger,
            Err(error) => return Err(nothing_done(error)),
        };
        if self.steps.is_empty() && self.spent.is_empty() {
            return self.commit_records(ledger, finish).map_err(nothing_done);
        }
        self.commit_steps(ledger, finish)
    }

    /// A write without a game file: only what is written about them changes,
    /// if anything. One file needs no journal.
    fn commit_records(
        mut self,
        ledger: Ledger,
        finish: impl FnOnce(&WriteDone) -> Result<Records>,
    ) -> Result<WriteDone> {
        let mut records = finish(&WriteDone::default())?;
        let path = Ledger::path(&self.root);
        let after = self.ledger_after(&ledger, &WriteDone::default(), &records);
        records
            .files
            .retain(|(path, contents)| fs::read(path).ok() != *contents);
        let mut files = records.files.clone();
        if after != ledger {
            files.push((path, after.contents(self.has_backups())?));
        }
        match files.as_slice() {
            [] => {}
            [(path, contents)] => write_record(path, contents.as_deref())?,
            _ => {
                self.records
                    .retain(|r| records.files.iter().any(|(path, _)| *path == r.path));
                return self
                    .commit_steps(ledger, |_| Ok(records))
                    .map_err(|failure| failure.error);
            }
        }
        Ok(WriteDone::default())
    }

    fn commit_steps(
        mut self,
        ledger: Ledger,
        finish: impl FnOnce(&WriteDone) -> Result<Records>,
    ) -> std::result::Result<WriteDone, WriteFailure> {
        let root = self.root.clone();
        let nothing_done = |error| WriteFailure {
            error,
            unchanged: true,
        };
        // A cancelled write ends here at the latest: what follows is a
        // rename for each file, and a journal that says how to go back.
        let prepared = self.prepare().and_then(|journal| {
            work::no_return()?;
            work::stage(work::Stage::Writing, self.steps.len());
            Ok(journal)
        });
        let journal = match prepared {
            Ok(journal) => journal,
            Err(error) => {
                let _ = fs::remove_dir_all(root.join(UNDO_DIR));
                return Err(nothing_done(error));
            }
        };
        match self.run(&journal, ledger, finish) {
            Ok(done) => {
                clean_up(&root, &journal);
                Ok(done)
            }
            Err(Stop::Failed(error)) => {
                // The temporary files go now: undoing needs the space.
                self.steps.clear();
                Err(match undo(&root, &journal) {
                    Ok(left) => nothing_done(Error::mod_error(format!(
                        "{error}. The files written so far were put back: nothing is changed \
                         in the game{}",
                        left.iter().map(|l| format!("; {l}")).collect::<String>()
                    ))),
                    Err(again) => WriteFailure {
                        error: Error::mod_error(format!(
                            "{error}. Putting the written files back failed too ({again}). It is \
                             tried again before the next write, or with Restore originals: \
                             close the game and what else may use its files first"
                        )),
                        unchanged: false,
                    },
                })
            }
            #[cfg(test)]
            Err(Stop::Killed) => Err(WriteFailure {
                error: Error::io(&root, std::io::Error::other("simulated kill")),
                unchanged: false,
            }),
        }
    }

    /// Keeps what goes and writes the journal. No game file changes here.
    fn prepare(&mut self) -> Result<Journal> {
        let root = &self.root.clone();
        let undo_root = root.join(UNDO_DIR);
        // Without a journal it is what a version up to 1.4.2 left.
        if undo_root.exists() {
            fs::remove_dir_all(&undo_root).map_err(|e| Error::io(&undo_root, e))?;
        }
        crate::atomic::create_dirs(&undo_root)?;
        let kept_root = undo_root.join(KEPT);

        // Which file is where after the steps so far: a path to the path the
        // file has now, or to nothing.
        let mut moved: HashMap<PathBuf, Option<PathBuf>> = HashMap::new();
        let source = |moved: &HashMap<PathBuf, Option<PathBuf>>, path: &Path| match moved.get(path)
        {
            Some(from) => from.clone(),
            None => exists(path).then(|| path.to_owned()),
        };
        let mut dirs = BTreeSet::new();
        let mut steps = Vec::with_capacity(self.steps.len());
        let mut backups = Vec::new();
        for step in &self.steps {
            work::check()?;
            let there = source(&moved, &step.path);
            let mut entry = JournalStep {
                kind: StepKind::Delete,
                path: step.rel_path.clone(),
                to: None,
                file: None,
                kept: false,
                temp: None,
                aside: step.aside.clone(),
            };
            if let WriteAction::Rename(to) = &step.action {
                let to_path = root.join(to);
                if source(&moved, &to_path).is_some() {
                    return Err(Error::InvalidArgument(format!(
                        "cannot rename {} to {to}: the name is taken",
                        step.rel_path
                    )));
                }
                let from = there
                    .ok_or_else(|| Error::io(&step.path, std::io::ErrorKind::NotFound.into()))?;
                entry.kind = StepKind::Rename;
                entry.to = Some(to.clone());
                entry.file = Some(Identity::of(&from).map_err(|e| Error::io(&from, e))?);
                moved.insert(to_path, Some(from));
                moved.insert(step.path.clone(), None);
            } else {
                if let Some(from) = there {
                    if from != step.path {
                        return Err(Error::InvalidArgument(format!(
                            "{} is renamed and written in one operation",
                            step.rel_path
                        )));
                    }
                    let at = kept_root.join(&step.rel_path);
                    keep(&from, &at)?;
                    dirs.extend(at.parent().map(Path::to_owned));
                    entry.kept = true;
                }
                let put = matches!(step.action, WriteAction::Put(_));
                moved.insert(step.path.clone(), put.then(|| step.path.clone()));
                if let WriteAction::Put(Some(staged)) = &step.action {
                    let new = step.new.as_ref().expect("a file that is put has a stamp");
                    entry.kind = StepKind::Put;
                    entry.file = Some(new.placed_at(staged.temp()));
                    let name = staged.temp().file_name();
                    entry.temp = name.map(|n| n.to_string_lossy().into_owned());
                }
            }
            if step.backup
                && exists(&step.path)
                && !exists(&root.join(BACKUP_DIR).join(&step.rel_path))
            {
                backups.push(step.rel_path.clone());
            }
            steps.push(entry);
        }

        // The list of what is written into the game is one more record.
        self.records.push(RecordFile {
            path: Ledger::path(root),
            in_flight: None,
        });
        let mut records = Vec::new();
        for (number, record) in self.records.iter().enumerate() {
            let kept = undo_root.join(RECORDS).join(number.to_string());
            let there = match fs::read(&record.path) {
                Ok(data) => {
                    crate::atomic::create_dirs(&undo_root.join(RECORDS))?;
                    crate::atomic::write(&kept, &data)?;
                    true
                }
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => false,
                Err(e) => return Err(Error::io(&record.path, e)),
            };
            records.push(JournalRecord {
                path: record
                    .path
                    .strip_prefix(root)
                    .unwrap_or(&record.path)
                    .to_owned(),
                kept: there,
            });
        }
        for dir in &dirs {
            crate::atomic::sync_dir(dir);
        }
        let journal = Journal {
            format: JOURNAL_FORMAT.to_owned(),
            version: JOURNAL_VERSION,
            finished: false,
            steps,
            backups,
            records,
            spent: self.spent.clone(),
        };
        journal.write(root)?;
        Ok(journal)
    }

    /// Does what the journal says, up to the moment the write has happened.
    fn run(
        &mut self,
        journal: &Journal,
        ledger: Ledger,
        finish: impl FnOnce(&WriteDone) -> Result<Records>,
    ) -> std::result::Result<WriteDone, Stop> {
        let root = self.root.clone();
        let root = &root;
        let mut done = WriteDone::default();
        // Backups first: until every one is made, no game file changes.
        for rel_path in &journal.backups {
            if super::make_backup(root, rel_path, self.link_backups)? {
                done.backed_up.push(rel_path.clone());
            }
        }
        for record in &self.records {
            if let Some(contents) = &record.in_flight {
                write_record(&record.path, Some(contents))?;
            }
        }
        #[cfg(test)]
        let mut numbers = 0..;
        for step in &mut self.steps {
            #[cfg(test)]
            let number = numbers.next();
            #[cfg(test)]
            if STOP_WRITE_AFTER.get() == number {
                return Err(Stop::Killed);
            }
            #[cfg(test)]
            if FAIL_WRITE_AFTER.get() == number {
                let error = std::io::Error::other("simulated failure");
                return Err(Stop::Failed(Error::io(&step.path, error)));
            }
            work::advance();
            match place(step, root) {
                Ok(()) => {
                    if !matches!(step.action, WriteAction::Rename(_)) {
                        done.written.push(step.rel_path.clone());
                    }
                }
                Err(error) if step.optional => {
                    // Its temporary file goes with it.
                    step.action = WriteAction::Delete;
                    done.skipped.push((step.rel_path.clone(), reason(&error)));
                }
                Err(error) => return Err(Stop::Failed(error)),
            }
        }
        #[cfg(test)]
        if STOP_WRITE_AFTER.get() == Some(self.steps.len()) {
            return Err(Stop::Killed);
        }
        let mut records = finish(&done)?;
        let after = self.ledger_after(&ledger, &done, &records);
        let contents = after.contents(self.has_backups())?;
        if fs::read(Ledger::path(root)).ok() != contents {
            records.files.push((Ledger::path(root), contents));
        }
        for (path, contents) in &records.files {
            debug_assert!(self.records.iter().any(|r| r.path == *path), "{path:?}");
            write_record(path, contents.as_deref())?;
        }
        // From here on the write has happened.
        if journal.spent.is_empty() {
            crate::atomic::remove(&root.join(JOURNAL_FILE))?;
        } else {
            let journal = Journal {
                finished: true,
                ..journal.clone()
            };
            journal.write(root)?;
        }
        Ok(done)
    }

    /// Whether a backup is left once this write is over.
    fn has_backups(&self) -> bool {
        let stays = |rel: &String| {
            let place = format!("{BACKUP_DIR}/{rel}");
            let renamed =
                |s: &WriteStep| s.rel_path == place && matches!(s.action, WriteAction::Rename(_));
            !self.spent.contains(rel) && !self.steps.iter().any(renamed)
        };
        let mut backups = Vec::new();
        let _ = super::collect_files(&self.root.join(BACKUP_DIR), "", &mut backups);
        backups.iter().any(stays)
    }

    /// The list of what is written into the game after this write.
    fn ledger_after(&self, before: &Ledger, done: &WriteDone, records: &Records) -> Ledger {
        let mut ledger = before.clone();
        for step in &self.steps {
            if done.skipped.iter().any(|(rel, _)| *rel == step.rel_path) {
                continue;
            }
            match (&step.action, &step.new) {
                (WriteAction::Rename(_), _) => {}
                (WriteAction::Put(_), Some(new)) if !step.original => {
                    let file = LedgerFile {
                        written: new.placed_at(&step.path),
                        by: self.by.clone(),
                    };
                    ledger.files.insert(step.rel_path.clone(), file);
                }
                _ => {
                    ledger.files.remove(&step.rel_path);
                }
            }
        }
        for rel_path in &records.accepted {
            ledger.files.remove(rel_path);
        }
        ledger.files.extend(records.found.iter().cloned());
        for (id, record) in &records.writers {
            ledger.set_writer(&self.root, id, record);
        }
        ledger
    }
}

/// Why a write stops.
enum Stop {
    Failed(Error),
    #[cfg(test)]
    Killed,
}

impl From<Error> for Stop {
    fn from(error: Error) -> Self {
        Self::Failed(error)
    }
}

/// The cause of `error` without the path, when it is a failure of the system.
pub(crate) fn reason(error: &Error) -> String {
    match error {
        Error::Io { source, .. } => source.to_string(),
        other => other.to_string(),
    }
}

/// Writes or removes a file about the game files.
fn write_record(path: &Path, contents: Option<&[u8]>) -> Result<()> {
    match contents {
        Some(contents) => {
            if let Some(parent) = path.parent() {
                crate::atomic::create_dirs(parent)?;
            }
            crate::atomic::write(path, contents)
        }
        None if exists(path) => crate::atomic::remove(path),
        None => Ok(()),
    }
}

/// Does `step`. What it replaces is kept already.
fn place(step: &mut WriteStep, root: &Path) -> Result<()> {
    if let WriteAction::Rename(to) = &step.action {
        let to = root.join(to);
        // A rename replaces what has the name on most systems.
        if exists(&to) {
            return Err(Error::InvalidArgument(format!(
                "cannot rename {} to {}: the name is taken",
                step.rel_path,
                to.display()
            )));
        }
        if let Some(parent) = to.parent() {
            crate::atomic::create_dirs(parent)?;
        }
        return rename(&step.path, &to);
    }
    if let Some(aside) = step.aside.as_ref().filter(|_| exists(&step.path)) {
        keep(&step.path, &root.join(aside))?;
    }
    match &mut step.action {
        WriteAction::Put(staged) => match staged.take() {
            Some(staged) => staged.commit(),
            None => Ok(()),
        },
        WriteAction::Delete if exists(&step.path) => crate::atomic::remove(&step.path),
        WriteAction::Delete | WriteAction::Rename(_) => Ok(()),
    }
}

/// Renames a file, on the disk when it returns. Between file systems (a
/// folder of the game that is a link elsewhere) it is copied.
fn rename(from: &Path, to: &Path) -> Result<()> {
    match crate::atomic::rename(from, to) {
        Ok(()) => {
            for path in [from, to] {
                crate::atomic::sync_dir(path.parent().unwrap_or(Path::new(".")));
            }
            Ok(())
        }
        Err(e) if e.kind() == std::io::ErrorKind::CrossesDevices => {
            crate::atomic::copy(from, to)?;
            crate::atomic::remove(from)
        }
        Err(e) => Err(Error::io(from, e)),
    }
}

/// Gives the file at `path` a second name `at`, or copies it there where
/// links are not supported.
fn keep(path: &Path, at: &Path) -> Result<()> {
    if let Some(parent) = at.parent() {
        crate::atomic::create_dirs(parent)?;
    }
    crate::fault::point().map_err(|e| Error::io(at, e))?;
    if fs::hard_link(path, at).is_err() {
        crate::atomic::copy(path, at)?;
    }
    Ok(())
}

/// Counts and hashes what goes through it.
struct Hashing<'f> {
    out: &'f mut fs::File,
    hasher: Sha256,
    size: u64,
}

impl<'f> Hashing<'f> {
    fn new(out: &'f mut fs::File) -> Self {
        Self {
            out,
            hasher: Sha256::new(),
            size: 0,
        }
    }

    fn stamp(self) -> FileStamp {
        FileStamp::of_hash(self.size, &self.hasher.finalize())
    }
}

impl std::io::Write for Hashing<'_> {
    fn write(&mut self, data: &[u8]) -> std::io::Result<usize> {
        let n = self.out.write(data)?;
        crate::work::read_bytes(n);
        crate::work::written_bytes(n);
        self.hasher.update(&data[..n]);
        self.size += n as u64;
        Ok(n)
    }

    fn flush(&mut self) -> std::io::Result<()> {
        self.out.flush()
    }
}

// --------------------------------------------------------------- the journal

/// What a write is about to do ([`JOURNAL_FILE`]). Paths are relative to the
/// game directory.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Journal {
    format: String,
    version: u32,
    /// The write has happened; only [`Self::spent`] is left to delete.
    #[serde(default)]
    finished: bool,
    steps: Vec<JournalStep>,
    /// The backups the write makes.
    #[serde(default)]
    backups: Vec<String>,
    #[serde(default)]
    records: Vec<JournalRecord>,
    /// The backups that go when it is finished.
    #[serde(default)]
    spent: Vec<String>,
}

/// One step. Plain fields: what goes through an enum with a tag loses the
/// 128-bit times of the stamps.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalStep {
    #[serde(rename = "do")]
    kind: StepKind,
    path: String,
    /// Where a [`StepKind::Rename`] leads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    to: Option<String>,
    /// The new file of a [`StepKind::Put`]; the file of a
    /// [`StepKind::Rename`] ([`Identity`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    file: Option<FileStamp>,
    /// The file the step replaces is in [`UNDO_DIR`]; else there is none.
    #[serde(default)]
    kept: bool,
    /// Name of the temporary file with the new contents, next to `path`.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    temp: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    aside: Option<String>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
enum StepKind {
    Put,
    Delete,
    Rename,
}

/// A record file (relative when it is in the game directory) and whether
/// there was one; it is kept under its number in the list.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct JournalRecord {
    path: PathBuf,
    kept: bool,
}

impl Journal {
    fn write(&self, root: &Path) -> Result<()> {
        let path = root.join(JOURNAL_FILE);
        let text = serde_json::to_vec_pretty(self)
            .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))?;
        crate::atomic::write(&path, &text)
    }
}

/// How a renamed file is recognised without reading all of it: the archives
/// of the game have hundreds of megabytes. By its time and id, or, when the
/// game folder was copied since, by its size and both ends.
struct Identity;

impl Identity {
    const END: u64 = 64 * 1024;

    fn of(path: &Path) -> std::io::Result<FileStamp> {
        use std::io::{Read, Seek, SeekFrom};
        let mut file = fs::File::open(path)?;
        let size = file.metadata()?.len();
        let mut hasher = Sha256::new();
        let mut buffer = Vec::new();
        file.by_ref().take(Self::END).read_to_end(&mut buffer)?;
        hasher.update(&buffer);
        file.seek(SeekFrom::Start(size.saturating_sub(Self::END)))?;
        buffer.clear();
        file.take(Self::END).read_to_end(&mut buffer)?;
        hasher.update(&buffer);
        Ok(FileStamp::of_hash(size, &hasher.finalize()).placed_at(path))
    }

    fn is(file: &FileStamp, path: &Path) -> bool {
        file.quick_match(path) || Self::of(path).is_ok_and(|now| now.same_contents(file))
    }
}

/// Whether `path` and the kept file `kept` are one file or have the same
/// contents.
fn is_kept(path: &Path, kept: &Path) -> bool {
    let links = |path: &Path| fs::read_link(path).ok();
    if let (Some(a), Some(b)) = (links(path), links(kept)) {
        return a == b;
    }
    let one_file = |a: &Path, b: &Path| {
        FileStamp::of_data(&[])
            .placed_at(a)
            .is_same_file(&FileStamp::of_data(&[]).placed_at(b))
    };
    one_file(path, kept) || FileStamp::same_files(path, kept).unwrap_or(false)
}

/// Undoes the write of `journal`, whatever part of it was done, last step
/// first, and takes the journal away. Can be repeated from any point. Returns
/// what stays as it is because somebody else changed it since.
fn undo(root: &Path, journal: &Journal) -> Result<Vec<String>> {
    let undo_root = root.join(UNDO_DIR);
    let mut left = Vec::new();
    let mut foreign = BTreeSet::new();
    for step in journal.steps.iter().rev() {
        let path = root.join(&step.path);
        if let (StepKind::Rename, Some(to), Some(file)) = (step.kind, &step.to, &step.file) {
            let at = root.join(to);
            // Else it is not renamed yet, or renamed back already.
            if !file.quick_match(&path) && Identity::is(file, &at) {
                if exists(&path) {
                    // Two files want the name: neither is deleted.
                    left.push(format!(
                        "{} is there again although it stands as {to}: check the game files with \
                         the store",
                        step.path
                    ));
                } else {
                    rename(&at, &path)?;
                }
            }
            continue;
        }
        let new = step.file.as_ref().filter(|_| step.kind == StepKind::Put);
        // A file that was to be renamed before this step and was not.
        let not_moved = !step.kept
            && journal.steps.iter().any(|s| {
                s.kind == StepKind::Rename
                    && s.path == step.path
                    && s.file.as_ref().is_some_and(|f| Identity::is(f, &path))
            });
        if not_moved || put_back(root, &step.path, step.kept, new, &mut left)? {
            if let Some(aside) = &step.aside {
                crate::atomic::remove(&root.join(aside))?;
            }
        } else {
            foreign.insert(&step.path);
        }
        // Only a name this program gives.
        if let Some(temp) = &step.temp
            && crate::atomic::temp_target(temp).is_some()
            && !temp.contains(['/', '\\'])
        {
            crate::atomic::remove(&path.with_file_name(temp))?;
        }
    }
    for (number, record) in journal.records.iter().enumerate() {
        let path = root.join(&record.path);
        let kept = undo_root.join(RECORDS).join(number.to_string());
        if !record.kept {
            if exists(&path) {
                crate::atomic::remove(&path)?;
            }
        } else if path.parent().is_some_and(Path::is_dir) && !is_kept(&path, &kept) {
            // By a second name when it can be: the disk may be full.
            match crate::atomic::stage_link(&kept, &path).and_then(|s| s.commit()) {
                Ok(()) => {}
                Err(_) => crate::atomic::copy(&kept, &path)?,
            }
        }
    }
    // The files they were made of are in their places again.
    for rel_path in &journal.backups {
        if !foreign.contains(rel_path) {
            crate::atomic::remove(&root.join(BACKUP_DIR).join(rel_path))?;
        }
    }
    crate::atomic::remove(&root.join(JOURNAL_FILE))?;
    let _ = fs::remove_dir_all(&undo_root);
    Ok(left)
}

/// Gives `path` the file back it had before a step put `new` there (`None`:
/// deleted it). Returns whether it has it; a file somebody else put there
/// stays, and the kept one goes to [`SET_ASIDE_DIR`].
fn put_back(
    root: &Path,
    rel_path: &str,
    had_file: bool,
    new: Option<&FileStamp>,
    left: &mut Vec<String>,
) -> Result<bool> {
    let path = root.join(rel_path);
    let kept = root.join(UNDO_DIR).join(KEPT).join(rel_path);
    let is_new = |path: &Path| match new {
        Some(new) => new.matches_file(path),
        None => Ok(false),
    };
    if !had_file {
        if !exists(&path) {
            return Ok(true);
        }
        if is_new(&path)? {
            crate::atomic::remove(&path)?;
            return Ok(true);
        }
        left.push(format!(
            "{rel_path} was changed by another program and stays"
        ));
        return Ok(false);
    }
    if !exists(&kept) {
        // Put back by an attempt before this one.
        return Ok(true);
    }
    if exists(&path) {
        if is_kept(&path, &kept) {
            return Ok(true);
        }
        if !is_new(&path)? {
            let aside = aside_name(root, rel_path, &BTreeSet::new());
            let at = root.join(&aside);
            if let Some(parent) = at.parent() {
                crate::atomic::create_dirs(parent)?;
            }
            rename(&kept, &at)?;
            left.push(format!(
                "{rel_path} was changed by another program and stays; the file it had before is \
                 kept as {aside}"
            ));
            return Ok(false);
        }
    }
    rename(&kept, &path)?;
    Ok(true)
}

/// Deletes what a write that has happened leaves behind. What cannot be
/// deleted now goes the next time: the journal stays until then.
fn clean_up(root: &Path, journal: &Journal) {
    let backups = root.join(BACKUP_DIR);
    if !journal.spent.is_empty() {
        for rel_path in &journal.spent {
            if crate::atomic::remove(&backups.join(rel_path)).is_err() {
                return;
            }
        }
        if backups.is_dir() {
            let _ = super::remove_empty_dirs(&backups);
        }
        if crate::atomic::remove(&root.join(JOURNAL_FILE)).is_err() {
            return;
        }
    }
    let _ = fs::remove_dir_all(root.join(UNDO_DIR));
}

/// The files of the write of the game in `root` that stopped before it had
/// happened and is not undone yet, if there is one: relative paths. Not to
/// be asked while a program writes ([`GameLock::holder`]): its write is
/// under way.
pub fn unfinished(root: &Path) -> Option<Vec<String>> {
    let text = fs::read(root.join(JOURNAL_FILE)).ok()?;
    let journal: Journal = serde_json::from_slice(&text).ok()?;
    let paths = journal.steps.into_iter().map(|s| s.path).collect();
    (!journal.finished).then_some(paths)
}

/// Undoes the write a program that died left half done, if there is one, or
/// finishes cleaning up after one that happened. The caller holds the lock of
/// the game files. Returns what a person should know about it.
pub(crate) fn recover(root: &Path) -> Result<Vec<String>> {
    let path = root.join(JOURNAL_FILE);
    let text = match fs::read(&path) {
        Ok(text) => text,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(Vec::new()),
        Err(e) => return Err(Error::io(&path, e)),
    };
    let head: BTreeMap<String, serde_json::Value> =
        serde_json::from_slice(&text).unwrap_or_default();
    let version = head.get("version").and_then(serde_json::Value::as_u64);
    if version.is_some_and(|v| v > u64::from(JOURNAL_VERSION)) {
        return Err(Error::mod_error(format!(
            "a newer version of the program was writing into the game in {} and did not finish: \
             start that version, it puts the files back",
            root.display()
        )));
    }
    let Some(journal) = serde_json::from_slice::<Journal>(&text)
        .ok()
        .filter(|j| j.format == JOURNAL_FORMAT)
    else {
        // The records say what was about to be written, as before there was
        // a journal; the kept files are not thrown away.
        let aside = aside_name(root, "unfinished-write", &BTreeSet::new());
        let at = root.join(&aside);
        if let Some(parent) = at.parent() {
            crate::atomic::create_dirs(parent)?;
        }
        rename(&root.join(UNDO_DIR), &at)?;
        return Ok(vec![format!(
            "the journal of a write into the game that did not finish is damaged; the files the \
             write replaced are kept in {aside}"
        )]);
    };
    if journal.finished {
        clean_up(root, &journal);
        return Ok(Vec::new());
    }
    undo(root, &journal).map_err(|error| {
        Error::mod_error(format!(
            "the last write into the game in {} did not finish, and what it had written cannot \
             be put back now: {error}. Close the game and what else may use its files, then try \
             again",
            root.display()
        ))
    })
}
