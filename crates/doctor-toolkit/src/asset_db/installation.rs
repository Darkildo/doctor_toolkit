//! Compare a fresh scan of the installed streams and tables to the database.
//! This is an observation of disk contents. Recheck the isolated copy before
//! using it as a base for project edits.
use std::collections::BTreeMap;
use std::fs::File;
use std::io::Read;
use std::path::Path;

use sha2::{Digest, Sha256};

use super::{Database, Entry};
use crate::{Error, Result, game::GameInstance, play, work};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct InstallationCheck {
    pub matched: usize,
    pub missing: Vec<String>,
    pub changed: Vec<String>,
    pub extra: Vec<String>,
    /// Presence only. The database does not contain an executable to compare.
    pub executable: bool,
}

impl InstallationCheck {
    /// This concerns the STR/TOC base and availability of the executable.
    /// Does not certify the version of the executable, scripts or other files.
    pub fn compatible(&self) -> bool {
        self.executable
            && self.missing.is_empty()
            && self.changed.is_empty()
            && self.extra.is_empty()
    }
}

impl Database {
    /// Hash installed bytes, including locally deployed modifications. Never
    /// substitute backups or trust timestamps. Match exact paths as in the
    /// snapshot fingerprint, independent of the installation directory.
    pub fn compare_installation(&self, root: &Path) -> Result<InstallationCheck> {
        work::check()?;
        let game = GameInstance::open(root)?;
        let mut files: BTreeMap<_, _> = game
            .streams()
            .iter()
            .chain(game.tocs())
            .map(|f| (f.rel_path.as_str(), f))
            .collect();
        let mut report = InstallationCheck {
            matched: 0,
            missing: Vec::new(),
            changed: Vec::new(),
            extra: Vec::new(),
            executable: play::find_executable(root).is_some_and(|p| p.is_file()),
        };
        let mut buffer = vec![0; 1 << 20];
        work::stage(work::Stage::Checking, self.files().len());
        for expected in self.files() {
            work::check()?;
            work::item(&expected.rel_path);
            match files.remove(expected.rel_path.as_str()) {
                None => report.missing.push(expected.rel_path.clone()),
                Some(file)
                    if file.len == expected.len && matches(&file.path, expected, &mut buffer)? =>
                {
                    report.matched += 1
                }
                Some(_) => report.changed.push(expected.rel_path.clone()),
            }
            work::advance();
        }
        report.extra.extend(files.into_keys().map(String::from));
        work::check()?;
        Ok(report)
    }
}

fn matches(path: &Path, expected: &Entry, buffer: &mut [u8]) -> Result<bool> {
    let mut file = File::open(path)
        .map_err(|e| Error::io(path, e))?
        .take(expected.len + 1);
    let mut digest = Sha256::new();
    loop {
        work::check()?;
        let n = file.read(buffer).map_err(|e| Error::io(path, e))?;
        if n == 0 {
            break;
        }
        digest.update(&buffer[..n]);
    }
    Ok(file.limit() == 1 && digest.finalize()[..] == expected.sha256)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing;
    use std::fs;

    #[test]
    fn compares_fresh_bytes_including_tocs_without_changing_either_side() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("Игра");
        testing::write_game(&source)?;
        let db = Database::build(&GameInstance::open(&source)?, &tmp.path().join("db"))?;
        let root = tmp.path().join("Вторая игра");
        testing::write_game(&root)?;
        let clean = db.compare_installation(&root)?;
        assert!(clean.compatible());
        assert_eq!(clean.matched, 3);
        let toc = root.join("gf2/level.toc");
        let timestamp = toc.metadata().unwrap().modified().unwrap();
        let mut bytes = fs::read(&toc).unwrap();
        *bytes.last_mut().unwrap() ^= 1;
        fs::write(&toc, &bytes).unwrap();
        File::options()
            .write(true)
            .open(&toc)
            .unwrap()
            .set_modified(timestamp)
            .unwrap();
        fs::rename(
            root.join("gf2/text/abcd.str"),
            root.join("gf2/text/extra.str"),
        )
        .unwrap();
        let report = db.compare_installation(&root)?;
        assert!(!report.compatible());
        assert_eq!(report.matched, 1);
        assert_eq!(report.changed, ["gf2/level.toc"]);
        assert_eq!(report.missing, ["gf2/text/abcd.str"]);
        assert_eq!(report.extra, ["gf2/text/extra.str"]);
        assert_eq!(fs::read(toc).unwrap(), bytes);
        db.verify()
    }

    #[test]
    fn a_stream_extract_is_not_a_launchable_installation_and_cancel_stops_hashing() -> Result<()> {
        let tmp = tempfile::tempdir().unwrap();
        let root = tmp.path().join("game");
        testing::write_game(&root)?;
        let db = Database::build(&GameInstance::open(&root)?, &tmp.path().join("db"))?;
        fs::remove_file(root.join("godfather2.exe")).unwrap();
        let report = db.compare_installation(&root)?;
        assert!(!report.compatible() && !report.executable);
        assert_eq!(report.matched, 3);
        let task = work::Work::cancelled_at(2);
        assert!(matches!(
            task.run(|| db.compare_installation(&root)),
            Err(Error::Cancelled)
        ));
        Ok(())
    }
}
