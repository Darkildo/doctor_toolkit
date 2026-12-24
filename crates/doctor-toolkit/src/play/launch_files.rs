//! The files of a module put into `scripts/` of the game for one launch —
//! the live module ([`crate::live::ModuleInstall`]) and the graphics module
//! ([`super::render::RenderInstall`]) — and the way back.
//!
//! Every file is accounted for on its own. What the toolkit writes is kept
//! as `<name>.written` in the state folder, and a file of the player that
//! was there before as `<name>.original`, saved before anything replaces
//! it. Taking the files away, also after a crash of the toolkit:
//!
//! - a file that is what the toolkit wrote goes, and the player's comes back;
//! - a file someone changed in between stays; the player's earlier one is
//!   then kept in the state folder as `<name>.kept`;
//! - a file that cannot be taken away now (the game holds it) keeps its
//!   record, so that the next try finds it; the other files go all the same.

use std::path::{Path, PathBuf};

use crate::live::SCRIPTS_DIR;
use crate::{Error, Result};

/// Marks that `scripts/` was created by the toolkit.
const MADE_SCRIPTS: &str = "scripts.made";

/// One module and where the toolkit records what it did for it.
pub(crate) struct LaunchFiles {
    /// The state folder in the game folder.
    pub state: &'static str,
    pub module: &'static str,
    pub config: &'static str,
    pub log: &'static str,
    /// Where the log of the last launch is kept, in the game folder.
    pub last_log: &'static str,
}

fn exists(path: &Path) -> bool {
    std::fs::symlink_metadata(path).is_ok()
}

/// Removes `path`; that it is not there is fine.
fn remove(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(Error::io(path, e)),
        _ => Ok(()),
    }
}

fn read_if_there(path: &Path) -> Result<Option<Vec<u8>>> {
    match std::fs::read(path) {
        Ok(data) => Ok(Some(data)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(Error::io(path, e)),
    }
}

impl LaunchFiles {
    fn written(&self, root: &Path, name: &str) -> PathBuf {
        root.join(self.state).join(format!("{name}.written"))
    }

    fn original(&self, root: &Path, name: &str) -> PathBuf {
        root.join(self.state).join(format!("{name}.original"))
    }

    /// Whether the module in the game was put there for a launch.
    pub fn is_recorded(&self, root: &Path) -> bool {
        self.written(root, self.module).is_file()
    }

    /// Puts the module and its configuration into `root` for a launch. The
    /// module must not be there ([`Self::restore`] was called before); a
    /// configuration and a log of the player are saved first.
    pub fn install(&self, root: &Path, module: &[u8], config: &str) -> Result<()> {
        let result = self.put(root, module, config);
        if result.is_err() {
            // Half an installation: back to what was there.
            let _ = self.restore(root);
        }
        result
    }

    fn put(&self, root: &Path, module: &[u8], config: &str) -> Result<()> {
        let scripts = root.join(SCRIPTS_DIR);
        let state = root.join(self.state);
        std::fs::create_dir_all(&state).map_err(|e| Error::io(&state, e))?;
        if !scripts.is_dir() {
            std::fs::create_dir_all(&scripts).map_err(|e| Error::io(&scripts, e))?;
            crate::atomic::write(&state.join(MADE_SCRIPTS), b"")?;
        }
        // The player's log before the module: with the module recorded, a
        // log in `scripts/` is the launch's.
        let log = scripts.join(self.log);
        if exists(&log) {
            let original = self.original(root, self.log);
            std::fs::rename(&log, &original).map_err(|e| Error::io(&log, e))?;
        }
        for (name, bytes) in [(self.module, module), (self.config, config.as_bytes())] {
            let target = scripts.join(name);
            // The player's file first: from here on it can be put back.
            if exists(&target) {
                crate::atomic::copy(&target, &self.original(root, name))?;
            }
            crate::atomic::write(&self.written(root, name), bytes)?;
            crate::atomic::write(&target, bytes)?;
        }
        Ok(())
    }

    /// Takes away what [`Self::install`] put into `root`, now or in an
    /// earlier run of the toolkit. Does every step it can and returns the
    /// first error; what failed keeps its record for the next try. Returns
    /// whether the game folder changed.
    pub fn restore(&self, root: &Path) -> Result<bool> {
        let state = root.join(self.state);
        let recorded =
            |name: &str| exists(&self.written(root, name)) || exists(&self.original(root, name));
        if ![self.module, self.config, self.log]
            .into_iter()
            .any(recorded)
        {
            return Ok(false);
        }
        let mut changed = false;
        let mut failed = None;
        let mut note = |result: Result<bool>| match result {
            Ok(done) => changed |= done,
            Err(error) => {
                failed.get_or_insert(error);
            }
        };
        let log = self.restore_log(root);
        let log_failed = log.is_err();
        note(log);
        // The module's record says that the log is the launch's.
        note(self.restore_file(root, self.module, log_failed));
        note(self.restore_file(root, self.config, false));
        if failed.is_none() && exists(&state.join(MADE_SCRIPTS)) {
            // Only when empty: anything else in it is not ours.
            changed |= std::fs::remove_dir(root.join(SCRIPTS_DIR)).is_ok();
            let _ = std::fs::remove_file(state.join(MADE_SCRIPTS));
        }
        match failed {
            Some(error) => Err(error),
            None => Ok(changed),
        }
    }

    fn restore_file(&self, root: &Path, name: &str, keep_record: bool) -> Result<bool> {
        let target = root.join(SCRIPTS_DIR).join(name);
        let (written, original) = (self.written(root, name), self.original(root, name));
        let now = read_if_there(&target)?;
        let mine = read_if_there(&written)?;
        let before = exists(&original);
        let mut changed = false;
        if now.is_none() || now == mine {
            if before {
                crate::atomic::copy(&original, &target)?;
                changed = true;
            } else if now.is_some() {
                remove(&target)?;
                changed = true;
            }
            remove(&original)?;
        } else if before {
            // Another file now: it stays. The player's earlier one is not
            // thrown away, unless it is this very file (nothing replaced it).
            if read_if_there(&original)? == now {
                remove(&original)?;
            } else {
                let kept = root.join(self.state).join(format!("{name}.kept"));
                crate::atomic::copy(&original, &kept)?;
                remove(&original)?;
                crate::report::log(&format!(
                    "{} was changed during the launch and stays; the one before it is {}",
                    target.display(),
                    kept.display()
                ));
            }
        }
        // Last: until here a failure is found again by the next try.
        if !keep_record {
            remove(&written)?;
        }
        Ok(changed)
    }

    /// The log of the launch goes to [`Self::last_log`], the player's own
    /// comes back.
    fn restore_log(&self, root: &Path) -> Result<bool> {
        let log = root.join(SCRIPTS_DIR).join(self.log);
        let original = self.original(root, self.log);
        let mut changed = false;
        if self.is_recorded(root) && log.is_file() {
            let keep = root.join(self.last_log);
            let _ = std::fs::remove_file(&keep);
            std::fs::rename(&log, &keep).map_err(|e| Error::io(&log, e))?;
            changed = true;
        }
        if exists(&original) {
            std::fs::rename(&original, &log).map_err(|e| Error::io(&original, e))?;
            changed = true;
        }
        Ok(changed)
    }
}
