//! A diagnostic start uses real copies. In particular, neither changing a
//! setting in the copy nor cleaning it up can write through a link. The
//! ordinary overlay is unsuitable here: it mirrors third party modules,
//! needs a loader and can copy files back into the installation.
pub(in crate::app::play) mod cache;

use std::collections::BTreeMap;
use std::fs::{self, File};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};

use doctor_toolkit::container::big;
use doctor_toolkit::game::{GameInstance, write::JOURNAL_FILE};
use doctor_toolkit::mods::integrity::{self, Reference};
use doctor_toolkit::work::{self, Stage};
use doctor_toolkit::workspace::{ledger, lock::GAME_LOCK_FILE};
use doctor_toolkit::{Error, Result};
use doctor_toolkit_mods::i18n::{tr, trf};
use sha2::{Digest, Sha256};
use tempfile::TempDir;

const CHUNK: usize = 1 << 20;
pub(in crate::app::play) const RESERVE: u64 = 128 << 20;

// DLLs checked on the PC 1.0.789.0 installations. No proxy DLLs, even
// when renamed to one of these. Other editions need their own checks.
const LIBRARIES: &[(&str, &str)] = &[
    (
        "cmdportalclient.dll",
        "b35d68a1eba98f9e2222800405d8603f906598f182db693344ae7bff7c05a424",
    ),
    (
        "gdfbinary.dll",
        "2d5d54758a1f941cc596c377accb8a7cf701276d775438fcd7b00f9ed94d2c0f",
    ),
    (
        "paul.dll",
        "5e302dfa935547e76ee81a1055d4cce36134340c2033c085f46cb5a539feaaf5",
    ),
    (
        "winui.dll",
        "c7bb0c48a7baefc452a4c23875b9b15b33d4c2465ce704344a34f1e04db3aa8f",
    ),
];

#[derive(Debug, PartialEq, Eq, serde::Serialize)]
struct Item {
    path: PathBuf,
    rel: String,
    size: u64,
    modified: std::time::SystemTime,
    hash: Option<String>,
}

fn invalid(message: impl Into<String>) -> Error {
    Error::InvalidArgument(message.into())
}

pub(in crate::app::play) fn shortfall(required: u64, free: u64) -> String {
    trf(
        "preparation.shortfall",
        &[
            ("required", &required.div_ceil(1 << 20)),
            ("free", &(free >> 20)),
            ("missing", &required.saturating_sub(free).div_ceil(1 << 20)),
        ],
    )
}

fn mismatch(rel: &str) -> Error {
    invalid(trf("diagnostic.mismatch", &[("file", &rel)]))
}

fn check_installation(root: &Path) -> Result<()> {
    for name in [GAME_LOCK_FILE, JOURNAL_FILE] {
        let path = root.join(name);
        if path.try_exists().map_err(|e| Error::io(&path, e))? {
            return Err(invalid(tr("diagnostic.busy")));
        }
    }
    // A written movie or shifted archive cannot be checked against the
    // stream reference. Do not silently include it or re-order archives.
    let mut problems = Vec::new();
    if ledger::owners(root, &mut problems)
        .iter()
        .any(|o| !o.record.files.is_empty())
        || !problems.is_empty()
    {
        return Err(invalid(tr("diagnostic.media")));
    }
    Ok(())
}

#[derive(Debug, Default, PartialEq, Eq, serde::Serialize)]
pub(in crate::app::play) struct Inventory {
    items: BTreeMap<String, Item>,
    pub(in crate::app::play) size: u64,
}

impl Inventory {
    /// Relative destination, actual base file (possibly its backup), size,
    /// and approved hash for program files, STR and TOC.
    pub(in crate::app::play) fn files(
        &self,
    ) -> impl Iterator<Item = (&str, &Path, u64, Option<&str>)> {
        self.items.values().map(|file| {
            (
                file.rel.as_str(),
                file.path.as_path(),
                file.size,
                file.hash.as_deref(),
            )
        })
    }

    fn add(&mut self, path: PathBuf, rel: &str, hash: Option<&str>) -> Result<()> {
        work::check()?;
        // Never take a destination from reference.json. The paths come
        // from directory entries and still have to be plain components.
        let key = rel.to_ascii_lowercase();
        if rel.contains(['\\', ':'])
            || rel
                .split('/')
                .any(|p| p.is_empty() || p.ends_with([' ', '.']))
            || self.items.contains_key(&key)
        {
            return Err(mismatch(rel));
        }
        let metadata = fs::metadata(&path).map_err(|e| Error::io(&path, e))?;
        if !metadata.is_file() {
            return Err(mismatch(rel));
        }
        let modified = metadata.modified().map_err(|e| Error::io(&path, e))?;
        let size = metadata.len();
        self.size = self.size.checked_add(size).ok_or_else(|| mismatch(rel))?;
        self.items.insert(
            key,
            Item {
                path,
                rel: rel.to_owned(),
                size,
                modified,
                hash: hash.map(str::to_owned),
            },
        );
        Ok(())
    }

    /// The reference names the base of this installation. Changed STR
    /// and TOC files come from backups, extra streams are omitted.
    pub(in crate::app::play) fn read(game: &GameInstance) -> Result<Self> {
        let root = game.root();
        check_installation(root)?;
        let mut reference =
            Reference::load(root)?.ok_or_else(|| invalid(tr("diagnostic.reference")))?;
        if reference.files.is_empty() || game.is_database() || game.has_staged() {
            return Err(invalid(tr("diagnostic.reference")));
        }
        let mut out = Self::default();
        for file in game.streams().iter().chain(game.tocs()) {
            if let Some(expected) = reference.files.remove(&file.rel_path) {
                out.add(
                    integrity::pristine_path(game, file),
                    &file.rel_path,
                    Some(&expected.sha256),
                )?;
            }
        }
        if let Some(rel) = reference.files.keys().next() {
            return Err(mismatch(rel));
        }

        // Include only the known program, its support files and data.
        // No cmd.txt, scripts, toolkit settings, proxy DLLs or user files.
        let known = doctor_toolkit::edition::KNOWN
            .iter()
            .find(|e| e.id == "1.0.789.0-2009-10-05")
            .ok_or_else(|| mismatch("godfather2.exe"))?;
        for entry in fs::read_dir(root).map_err(|e| Error::io(root, e))? {
            let entry = entry.map_err(|e| Error::io(root, e))?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            match lower.as_str() {
                "godfather2.exe" => out.add(path, &name, Some(known.executable_sha256))?,
                "movies" | "text" => out.media(&path, &name, lower == "movies", true)?,
                _ if big::archive_number(&path).is_some() => {
                    if big::BigArchive::open(&path)?
                        .entries
                        .iter()
                        .any(|e| big::is_tool_entry(&e.name))
                    {
                        return Err(invalid(tr("diagnostic.media")));
                    }
                    out.add(path, &name, None)?;
                }
                _ => {
                    if let Some((_, hash)) = LIBRARIES.iter().find(|(dll, _)| *dll == lower) {
                        out.add(path, &name, Some(hash))?;
                    }
                }
            }
        }
        if !out.items.contains_key("godfather2.exe") {
            return Err(mismatch("godfather2.exe"));
        }
        Ok(out)
    }

    fn media(&mut self, dir: &Path, rel: &str, movies: bool, top: bool) -> Result<()> {
        for entry in fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
            let entry = entry.map_err(|e| Error::io(dir, e))?;
            let path = entry.path();
            let name = entry.file_name().to_string_lossy().into_owned();
            let rel = format!("{rel}/{name}");
            if movies && top && path.is_dir() {
                self.media(&path, &rel, true, false)?;
            } else if (movies
                && path
                    .extension()
                    .is_some_and(|e| e.eq_ignore_ascii_case("vp6")))
                || (!movies && name.eq_ignore_ascii_case("localetable.txt"))
            {
                self.add(path, &rel, None)?;
            }
        }
        Ok(())
    }

    /// Reject mismatches against the intended STR/TOC inventory before a
    /// multi-gigabyte copy. The staged bytes are checked again after copying.
    pub(in crate::app::play) fn check_snapshot(
        &self,
        db: &doctor_toolkit::asset_db::Database,
    ) -> Result<()> {
        for entry in db.files() {
            let expected = format!("{:x}", sha2::digest::Output::<Sha256>::from(entry.sha256));
            if !self
                .items
                .get(&entry.rel_path.to_ascii_lowercase())
                .is_some_and(|item| {
                    item.rel == entry.rel_path
                        && item.size == entry.len
                        && item.hash.as_ref() == Some(&expected)
                })
            {
                return Err(invalid(trf(
                    "profiles.different",
                    &[("file", &entry.rel_path)],
                )));
            }
        }
        for (lower, item) in &self.items {
            if (lower.ends_with(".str") || lower.ends_with(".toc")) && db.entry(&item.rel).is_none()
            {
                return Err(invalid(trf("profiles.different", &[("file", &item.rel)])));
            }
        }
        Ok(())
    }

    pub(in crate::app::play) fn fits(&self, free: u64) -> bool {
        self.size <= free.saturating_sub(RESERVE)
    }

    pub(in crate::app::play) fn build(
        &self,
        game: &GameInstance,
        parent: &Path,
    ) -> Result<TempDir> {
        work::check()?;
        if Self::read(game)? != *self {
            return Err(invalid(tr("diagnostic.stale")));
        }
        let free = space(game.root(), parent)?;
        if !self.fits(free) {
            return Err(invalid(shortfall(self.size.saturating_add(RESERVE), free)));
        }
        let dir = self.write_copy(parent)?;
        if Self::read(game)? != *self {
            return Err(invalid(tr("diagnostic.stale")));
        }
        Ok(dir)
    }

    fn write_copy(&self, parent: &Path) -> Result<TempDir> {
        let mut builder = tempfile::Builder::new();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            builder.permissions(fs::Permissions::from_mode(0o700));
        }
        let dir = builder
            .prefix("doctor-menu-")
            .tempdir_in(parent)
            .map_err(|e| Error::io(parent, e))?;
        let steps = self
            .items
            .values()
            .map(|f| f.size.div_ceil(CHUNK as u64) as usize)
            .sum();
        work::stage(Stage::Preparing, steps);
        let mut buffer = vec![0; CHUNK];
        // Fail early on an unsupported executable. Verify all code and
        // streams before copying large unverified movies and audio.
        self.items["godfather2.exe"].copy(dir.path(), &mut buffer)?;
        for verify in [true, false] {
            for item in self.items.values().filter(|item| {
                item.hash.is_some() == verify && !item.rel.eq_ignore_ascii_case("godfather2.exe")
            }) {
                item.copy(dir.path(), &mut buffer)?;
            }
        }
        work::check()?;
        Ok(dir)
    }
}

pub(in crate::app::play) fn space(root: &Path, parent: &Path) -> Result<u64> {
    let real = |p: &Path| fs::canonicalize(p).map_err(|e| Error::io(p, e));
    let game = real(root)?;
    if real(parent)?.starts_with(game) {
        return Err(invalid(tr("diagnostic.temp")));
    }
    fs2::available_space(parent).map_err(|e| Error::io(parent, e))
}

impl Item {
    fn copy(&self, dir: &Path, buffer: &mut [u8]) -> Result<()> {
        work::check()?;
        work::item(&self.rel);
        let target = dir.join(&self.rel);
        if let Some(parent) = target.parent() {
            fs::create_dir_all(parent).map_err(|e| Error::io(parent, e))?;
        }
        let mut input = File::open(&self.path).map_err(|e| Error::io(&self.path, e))?;
        let mut output = File::create_new(&target).map_err(|e| Error::io(&target, e))?;
        let mut hash = self.hash.as_ref().map(|_| Sha256::new());
        let mut remaining = self.size;
        while remaining != 0 {
            work::check()?;
            let bytes = &mut buffer[..remaining.min(CHUNK as u64) as usize];
            input
                .read_exact(bytes)
                .map_err(|e| Error::io(&self.path, e))?;
            work::read_bytes(bytes.len());
            if let Some(hash) = &mut hash {
                hash.update(&*bytes);
                work::checked_bytes(bytes.len());
            }
            output.write_all(bytes).map_err(|e| Error::io(&target, e))?;
            work::written_bytes(bytes.len());
            remaining -= bytes.len() as u64;
            work::advance();
        }
        let meta = fs::metadata(&self.path).map_err(|e| Error::io(&self.path, e))?;
        if meta.len() != self.size
            || meta.modified().ok() != Some(self.modified)
            || hash.map(|h| format!("{:x}", h.finalize())) != self.hash
        {
            return Err(mismatch(&self.rel));
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::{testing, work::Work, workspace::FileStamp};

    fn fixture() -> (TempDir, GameInstance) {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().join("Папка игры");
        testing::write_game(&root).unwrap();
        let game = GameInstance::open(&root).unwrap();
        integrity::save_reference(&game, |_, _| {}).unwrap();
        (dir, game)
    }

    #[test]
    fn preflight_detects_a_renamed_stream_before_copying_the_installation() {
        let (dir, game) = fixture();
        let db = doctor_toolkit::asset_db::Database::build(&game, &dir.path().join("db")).unwrap();
        let mut inventory = Inventory::read(&game).unwrap();
        inventory.check_snapshot(&db).unwrap();
        let item = inventory.items.get_mut("gf2/level.str").unwrap();
        item.rel = "gf2/Level.str".into();
        let error = inventory.check_snapshot(&db).unwrap_err();
        assert!(error.to_string().contains("gf2/level.str"));
    }

    #[test]
    fn only_the_base_and_selected_media_enter_the_copy() {
        let (dir, game) = fixture();
        let root = game.root();
        let data = &game.streams()[0];
        let original = fs::read(&data.path).unwrap();
        game.ensure_backup(data).unwrap();
        fs::write(&data.path, b"changed by a mod").unwrap();
        for rel in [
            "dinput8.dll",
            "D3D9.DLL",
            "CMD.TXT",
            "scripts/plugin.asi",
            "loader.asi",
            "text/other.txt",
            "movies/en/winmm.dll",
            "movies/en/trailer.vp6",
            "text/localetable.txt",
            "gf2/new.str",
        ] {
            let path = root.join(rel);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, b"file").unwrap();
        }
        let mut inventory = Inventory::read(&game).unwrap();
        assert_eq!(
            inventory.items.len(),
            3 + game.streams().len() + game.tocs().len()
        );
        assert!(!inventory.fits(inventory.size + RESERVE - 1));
        assert!(inventory.fits(inventory.size + RESERVE));
        // A miniature game has no real executable. Normal builds reject it.
        assert!(inventory.build(&game, dir.path()).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
        // Exercise the file writer directly with the fixture's fingerprint.
        inventory.items.get_mut("godfather2.exe").unwrap().hash =
            Some(FileStamp::of_data(b"MZ fake").sha256);
        let copy = inventory.write_copy(dir.path()).unwrap();
        let target = copy.path().join(&data.rel_path);
        assert_eq!(fs::read(&target).unwrap(), original);
        assert!(copy.path().join("movies/en/trailer.vp6").is_file());
        assert!(copy.path().join("text/localetable.txt").is_file());
        fs::write(target, b"game wrote something").unwrap();
        assert_eq!(fs::read(&data.path).unwrap(), b"changed by a mod");
        assert_eq!(fs::read(game.backup_path(data)).unwrap(), original);
        let path = copy.path().to_owned();
        drop(copy);
        assert!(!path.exists());
        fs::write(game.backup_path(data), b"bad backup").unwrap();
        assert!(inventory.write_copy(dir.path()).is_err());
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn a_stale_plan_unsafe_paths_or_cancellation_leave_no_copy() {
        let (dir, game) = fixture();
        let inventory = Inventory::read(&game).unwrap();
        assert!(space(game.root(), game.root()).is_err());
        let mut bad = Inventory::default();
        for rel in ["../outside", "D:foo", "a\\b", "abc./def", "/tmp/file"] {
            assert!(
                bad.add(game.root().join("godfather2.exe"), rel, None)
                    .is_err()
            );
        }
        let work = Work::new();
        work.cancel();
        assert!(matches!(
            work.run(|| inventory.build(&game, dir.path())),
            Err(Error::Cancelled)
        ));
        fs::write(game.root().join("winui.dll"), b"foreign").unwrap();
        let err = inventory.build(&game, dir.path()).unwrap_err().to_string();
        assert!(err.contains(tr("diagnostic.stale")), "{err}");
        assert_eq!(fs::read_dir(dir.path()).unwrap().count(), 1);
    }

    #[test]
    fn missing_reference_active_writes_and_archive_overlays_block_the_start() {
        let (_dir, game) = fixture();
        let root = game.root();
        let lock = root.join(GAME_LOCK_FILE);
        fs::write(&lock, b"").unwrap();
        assert!(Inventory::read(&game).is_err());
        fs::remove_file(lock).unwrap();
        let archive = root.join("GODFATH0.viv");
        let marker = doctor_toolkit::workspace::files::OVERLAY_MARKER;
        fs::write(
            &archive,
            big::build_archive(&[(marker.into(), vec![1])]).unwrap(),
        )
        .unwrap();
        assert!(Inventory::read(&game).is_err());
        fs::remove_file(archive).unwrap();
        fs::remove_file(root.join(integrity::REFERENCE_FILE)).unwrap();
        assert!(Inventory::read(&game).is_err());
    }

    /// Build and discard an installation-sized copy. Never start the game.
    #[test]
    #[ignore = "requires DOCTOR_TEST_DIAGNOSTIC_GAME, a reference and temporary disk space"]
    fn check_installation_copy() {
        let game =
            GameInstance::open(std::env::var_os("DOCTOR_TEST_DIAGNOSTIC_GAME").unwrap()).unwrap();
        let inventory = Inventory::read(&game).unwrap();
        let dir = inventory.build(&game, &std::env::temp_dir()).unwrap();
        let copy = GameInstance::open(dir.path()).unwrap();
        assert_eq!(
            copy.streams().len() + copy.tocs().len(),
            Reference::load(game.root()).unwrap().unwrap().files.len()
        );
        for omitted in ["scripts", "cmd.txt", "dinput8.dll", "_doctor_toolkit"] {
            assert!(!dir.path().join(omitted).exists());
        }
        eprintln!("{} files, {} bytes", inventory.items.len(), inventory.size);
        dir.close().unwrap();
    }
}
