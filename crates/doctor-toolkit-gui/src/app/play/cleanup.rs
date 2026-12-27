//! Removes the one-time copies of the game in the background. A copy is
//! written down before the game starts in it, so one left behind by a closed
//! editor or by a failed removal is found at the next start.
use std::fs::{self, File};
use std::io::{ErrorKind, Read as _, Write as _};
use std::path::{Path, PathBuf};
use std::sync::mpsc::{Receiver, channel};
use std::time::{Duration, Instant};

use doctor_toolkit::{Error, Result, play};
use doctor_toolkit_mods::i18n::{tr, trf};
use serde::{Deserialize, Serialize};

use super::{BrowserApp, Level};
use crate::app::shell::Phase;

/// Folder of the records in the settings folder.
const RECORDS: &str = "test-copies-v1";
/// The file in the copy that proves it is the one of the record. It goes
/// last, so an interrupted removal can be continued.
const MARKER: &str = ".doctor-toolkit-copy";
/// Windows keeps files of a program that has just ended busy for a while.
const ATTEMPTS: u32 = 8;
/// When to look again for old copies that a running game kept.
const AGAIN: Duration = Duration::from_secs(10);

#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
struct Record {
    path: PathBuf,
    token: String,
}

/// The record of a copy. Its file stays locked while the copy is in use.
pub(super) struct Note {
    file: PathBuf,
    record: Record,
    _lock: File,
}

enum Removal {
    Done,
    /// Something else is in its place. It was not touched.
    Foreign,
}

impl Note {
    pub(super) fn write(settings: &Path, copy: &Path) -> Result<Self> {
        let seed = format!(
            "{}\0{}\0{:?}",
            copy.display(),
            std::process::id(),
            std::time::SystemTime::now()
        );
        let record = Record {
            path: copy.to_owned(),
            token: doctor_toolkit::workspace::store::sha256_hex(seed.as_bytes()),
        };
        let dir = settings.join(RECORDS);
        fs::create_dir_all(&dir).map_err(|e| Error::io(&dir, e))?;
        let file = dir.join(format!("{}.json", &record.token[..16]));
        let bytes =
            serde_json::to_vec(&record).map_err(|e| Error::InvalidArgument(e.to_string()))?;
        let mut lock = File::create_new(&file).map_err(|e| Error::io(&file, e))?;
        let marker = copy.join(MARKER);
        let written = lock
            .try_lock()
            .map_err(std::io::Error::from)
            .and_then(|()| lock.write_all(&bytes))
            .and_then(|()| lock.sync_all())
            .and_then(|()| File::create_new(&marker)?.write_all(record.token.as_bytes()));
        if let Err(error) = written {
            let _ = fs::remove_file(&file);
            return Err(Error::io(&marker, error));
        }
        Ok(Self {
            file,
            record,
            _lock: lock,
        })
    }

    /// `None`: another editor uses it, or it cannot be read.
    fn open(file: PathBuf) -> Option<Self> {
        let mut lock = File::options().read(true).write(true).open(&file).ok()?;
        lock.try_lock().ok()?;
        let mut bytes = Vec::new();
        lock.read_to_end(&mut bytes).ok()?;
        Some(Self {
            file,
            record: serde_json::from_slice(&bytes).ok()?,
            _lock: lock,
        })
    }

    fn remove(&self) -> std::io::Result<Removal> {
        let dir = &self.record.path;
        match fs::symlink_metadata(dir) {
            Ok(meta) if meta.is_dir() => (),
            Ok(_) => return self.forget(Removal::Foreign),
            Err(e) if e.kind() == ErrorKind::NotFound => return self.forget(Removal::Done),
            Err(e) => return Err(e),
        }
        let marker = dir.join(MARKER);
        match fs::read(&marker) {
            Ok(token) if token == self.record.token.as_bytes() => (),
            Ok(_) => return self.forget(Removal::Foreign),
            Err(e) if e.kind() == ErrorKind::NotFound => {
                // Nothing tells whose an empty folder is, nor is it a loss.
                let empty = fs::read_dir(dir)?.next().is_none();
                return self.forget(if empty {
                    Removal::Done
                } else {
                    Removal::Foreign
                });
            }
            Err(e) => return Err(e),
        }
        for item in fs::read_dir(dir)? {
            let item = item?;
            if item.file_name() == MARKER {
                continue;
            }
            // A link is removed, never followed.
            if item.file_type()?.is_dir() {
                fs::remove_dir_all(item.path())?;
            } else {
                fs::remove_file(item.path())?;
            }
        }
        fs::remove_file(&marker)?;
        fs::remove_dir(dir)?;
        self.forget(Removal::Done)
    }

    fn forget(&self, removal: Removal) -> std::io::Result<Removal> {
        match fs::remove_file(&self.file) {
            Err(e) if e.kind() != ErrorKind::NotFound => Err(e),
            _ => Ok(removal),
        }
    }
}

fn with_retries(remove: impl Fn() -> std::io::Result<Removal>) -> std::io::Result<Removal> {
    let mut wait = Duration::from_millis(250);
    for _ in 1..ATTEMPTS {
        if let Ok(done) = remove() {
            return Ok(done);
        }
        std::thread::sleep(wait);
        wait = (wait * 2).min(Duration::from_secs(4));
    }
    remove()
}

/// A warning for the user, if there is one.
fn outcome(path: &Path, recorded: bool, result: std::io::Result<Removal>) -> Option<String> {
    let path = path.display();
    match result {
        Ok(Removal::Done) => None,
        Ok(Removal::Foreign) => Some(trf("diagnostic.foreign", &[("path", &path)])),
        Err(error) => {
            let mut text = trf("diagnostic.cleanup", &[("path", &path), ("error", &error)]);
            if recorded {
                text.push(' ');
                text.push_str(tr("diagnostic.again"));
            }
            Some(text)
        }
    }
}

enum News {
    Warning(String),
    /// A game runs, maybe from one of the old copies.
    Postponed,
}

#[derive(Default)]
pub(super) struct Cleanup {
    jobs: Vec<Receiver<News>>,
    /// Old copies were looked for.
    swept: bool,
    again: Option<Instant>,
}

impl Cleanup {
    pub(super) fn busy(&self) -> bool {
        !self.jobs.is_empty()
    }

    /// Removes a copy the game has just left. Without a settings folder
    /// there is no record.
    pub(super) fn remove(&mut self, dir: PathBuf, note: Option<Note>) {
        self.spawn(move |report| {
            let result = with_retries(|| match &note {
                Some(note) => note.remove(),
                None => fs::remove_dir_all(&dir).map(|()| Removal::Done),
            });
            if let Some(text) = outcome(&dir, note.is_some(), result) {
                report(News::Warning(text));
            }
        });
    }

    fn sweep(&mut self, settings: &Path) {
        self.swept = true;
        self.again = None;
        let dir = settings.join(RECORDS);
        if !dir.is_dir() {
            return;
        }
        self.spawn(move |report| {
            let Ok(items) = fs::read_dir(&dir) else {
                return;
            };
            for item in items.flatten() {
                if item.path().extension().is_none_or(|e| e != "json") {
                    continue;
                }
                let Some(note) = Note::open(item.path()) else {
                    continue;
                };
                if !play::game_processes().is_empty() {
                    report(News::Postponed);
                    return;
                }
                let result = with_retries(|| note.remove());
                if let Some(text) = outcome(&note.record.path, true, result) {
                    report(News::Warning(text));
                }
            }
        });
    }

    fn spawn(&mut self, work: impl FnOnce(&dyn Fn(News)) + Send + 'static) {
        let (send, receive) = channel();
        let started = std::thread::Builder::new()
            .name("test-copy-cleanup".into())
            .spawn(move || {
                work(&|news| {
                    let _ = send.send(news);
                });
            });
        match started {
            Ok(_) => self.jobs.push(receive),
            Err(error) => doctor_toolkit::report::log(&format!("test copy not removed: {error}")),
        }
    }

    fn poll(&mut self) -> Vec<String> {
        use std::sync::mpsc::TryRecvError;
        let mut warnings = Vec::new();
        let mut postponed = false;
        self.jobs.retain(|job| {
            loop {
                match job.try_recv() {
                    Ok(News::Warning(text)) => warnings.push(text),
                    Ok(News::Postponed) => postponed = true,
                    Err(TryRecvError::Empty) => return true,
                    Err(TryRecvError::Disconnected) => return false,
                }
            }
        });
        if postponed {
            self.swept = false;
            self.again = Some(Instant::now() + AGAIN);
        }
        warnings
    }
}

impl BrowserApp {
    pub(super) fn poll_cleanup(&mut self) {
        for text in self.play.cleanup.poll() {
            self.log_step(Phase::Launch, Level::Warning, text);
        }
        let cleanup = &mut self.play.cleanup;
        if !cleanup.swept
            && cleanup.again.is_none_or(|at| at <= Instant::now())
            && self.play.running.is_empty()
            && self.play.session.is_none()
            && let Some(settings) = &self.store.dir
        {
            cleanup.sweep(settings);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{Fixture, fixture};

    fn wait(f: &mut Fixture) {
        let start = Instant::now();
        while f.app.play.cleanup.busy() {
            assert!(start.elapsed().as_secs() < 20);
            f.app.poll_cleanup();
            std::thread::sleep(Duration::from_millis(5));
        }
    }

    fn records(f: &Fixture) -> usize {
        fs::read_dir(f.base.join("settings").join(RECORDS)).map_or(0, Iterator::count)
    }

    fn copy() -> (tempfile::TempDir, PathBuf) {
        let dir = tempfile::tempdir().unwrap();
        fs::write(dir.path().join("godfather2.exe"), b"fixture").unwrap();
        fs::create_dir_all(dir.path().join("gf2/audio")).unwrap();
        fs::write(dir.path().join("gf2/audio/one"), b"fixture").unwrap();
        let path = dir.path().to_owned();
        (dir, path)
    }

    /// Closing the editor before the game leaves a record; the next editor
    /// removes the copy, and only it.
    #[cfg(unix)]
    #[test]
    fn a_copy_left_by_a_closed_editor_is_removed_at_the_next_start() {
        use crate::app::task_tests::game_files;
        use doctor_toolkit::play::LaunchMethod;
        let mut f = fixture("cleanup-closed");
        f.app.store.dir = Some(f.base.join("settings"));
        let before = game_files(&f);
        let (dir, path) = copy();
        let outside = f.base.join("outside");
        fs::create_dir(&outside).unwrap();
        fs::write(outside.join("mine"), b"keep").unwrap();
        std::os::unix::fs::symlink(&outside, path.join("link")).unwrap();
        let method = LaunchMethod::Wine {
            wine: Some("/bin/true".into()),
            prefix: None,
            dll_overrides: None,
        };
        f.app.start_copy(dir, f.game_dir(), method, false).unwrap();
        assert_eq!(records(&f), 1);
        // Another editor starts meanwhile: the copy is in use.
        let mut other = Cleanup::default();
        other.sweep(&f.base.join("settings"));
        while other.busy() {
            assert!(other.poll().is_empty());
        }
        assert!(path.join("godfather2.exe").is_file());
        // This one is closed.
        f.app.play.session = None;
        f.app.play.cleanup = Cleanup::default();
        f.app.poll_cleanup();
        wait(&mut f);
        assert!(!path.exists());
        assert_eq!(records(&f), 0);
        assert_eq!(fs::read(outside.join("mine")).unwrap(), b"keep");
        assert_eq!(before, game_files(&f));
    }

    #[test]
    fn a_folder_that_is_not_the_recorded_copy_stays() {
        let mut f = fixture("cleanup-foreign");
        let settings = f.base.join("settings");
        f.app.store.dir = Some(settings.clone());
        let (_changed, changed) = copy();
        drop(Note::write(&settings, &changed).unwrap());
        fs::write(changed.join(MARKER), b"other").unwrap();
        let (_bare, bare) = copy();
        drop(Note::write(&settings, &bare).unwrap());
        fs::remove_file(bare.join(MARKER)).unwrap();
        // Cleared by a restart of the computer.
        let (gone, path) = copy();
        drop(Note::write(&settings, &path).unwrap());
        gone.close().unwrap();
        f.app.poll_cleanup();
        wait(&mut f);
        for path in [&changed, &bare] {
            assert!(path.join("gf2/audio/one").is_file());
            let text = trf("diagnostic.foreign", &[("path", &path.display())]);
            assert!(f.app.notes.entries.iter().any(|e| e.text == text));
        }
        assert_eq!(f.app.notes.entries.len(), 2);
        assert_eq!(records(&f), 0);
    }

    /// Files stay busy for a moment after the game; a copy that cannot be
    /// removed keeps its record and its marker.
    #[cfg(unix)]
    #[test]
    fn a_busy_copy_is_tried_again_and_stays_recorded() {
        use std::os::unix::fs::PermissionsExt;
        let f = fixture("cleanup-busy");
        let settings = f.base.join("settings");
        let (_dir, path) = copy();
        let note = Note::write(&settings, &path).unwrap();
        let mode =
            |m| fs::set_permissions(path.join("gf2/audio"), fs::Permissions::from_mode(m)).unwrap();
        mode(0o555);
        let failed = note.remove();
        assert!(failed.is_err());
        assert!(path.join(MARKER).is_file());
        assert_eq!(records(&f), 1);
        let text = outcome(&path, true, failed).unwrap();
        assert!(text.contains(&path.display().to_string()));
        assert!(text.ends_with(tr("diagnostic.again")));
        let mut cleanup = Cleanup::default();
        cleanup.remove(path.clone(), Some(note));
        std::thread::sleep(Duration::from_millis(100));
        assert!(path.exists());
        mode(0o755);
        while cleanup.busy() {
            assert!(cleanup.poll().is_empty());
        }
        assert!(!path.exists());
        assert_eq!(records(&f), 0);
    }
}
