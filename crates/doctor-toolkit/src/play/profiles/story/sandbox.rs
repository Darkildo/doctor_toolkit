//! The PC 1.0.789 game asks the shell for two subdirectories with the
//! same publisher name: Documents for saves, LocalAppData for settings.
//! A verified disposable executable can name a different pair. Never move,
//! link or swap a player's folders, even temporarily.
use super::{check, directory, invalid, players};
use crate::{Error, Result, save, workspace::store::sha256_hex};
use serde::{Deserialize, Serialize};
use std::fs;
use std::path::{Path, PathBuf};
use tempfile::TempDir;

const MARKER: &str = ".doctor-toolkit-f5";
const PUBLISHER: usize = 0x95ce5c;
const SHA: &str = "31f579a80cfd14f42c0379bbfa5b5b7f151bb06ec5163593023ab5002b1f1286";

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Sandbox {
    name: String,
    pub local: PathBuf,
}

fn unavailable() -> Error {
    invalid("the isolated F5 folders or markers are missing, redirected or changed")
}

fn verified_copy_data(root: &Path) -> Result<(PathBuf, Vec<u8>)> {
    let bad = || invalid("private saves require the original PC 1.0.789.0 executable (2009-10-05)");
    let path = crate::play::find_executable(root).ok_or_else(bad)?;
    let meta = super::super::restore::files::physical(&path)?.ok_or_else(bad)?;
    if !meta.is_file() || meta.len() != 13_840_384 {
        return Err(bad());
    }
    let bytes = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    if sha256_hex(&bytes) != SHA {
        return Err(bad());
    }
    Ok((path, bytes))
}

fn redirect(bytes: &mut [u8], name: &str) -> Result<()> {
    let wide = |s: &str| {
        s.encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>()
    };
    let field = bytes
        .get_mut(PUBLISHER..PUBLISHER + 18)
        .ok_or_else(unavailable)?;
    let value = wide(name);
    if value.len() != 16 || field != wide("EA Games\0").as_slice() {
        return Err(unavailable());
    }
    field[..16].copy_from_slice(&value);
    Ok(())
}

impl Sandbox {
    pub fn name(&self) -> &str {
        &self.name
    }

    pub fn supported(root: &Path) -> Result<()> {
        verified_copy_data(root).map(drop)
    }

    /// Diagnostic after a failed [Self::supported] check. A missing path,
    /// unreadable file or unsupported version is not evidence of a link.
    /// Always use the full check to decide whether to create a sandbox.
    pub fn linked_executable(root: &Path) -> Option<PathBuf> {
        let path = crate::play::find_executable(root)?;
        matches!(
            super::super::restore::files::physical(&path),
            Err(Error::InvalidArgument(_))
        )
        .then_some(path)
    }

    pub(super) fn validate(&self) -> Result<()> {
        if !self.local.is_absolute()
            || !self.name.starts_with("DT")
            || self.name.len() != 8
            || !self.name.bytes().all(|c| c.is_ascii_alphanumeric())
        {
            return Err(unavailable());
        }
        Ok(())
    }

    pub(super) fn check(&self, documents: &Path) -> Result<()> {
        self.validate()?;
        for base in [documents, self.local.as_path()] {
            check(base, 0)?;
            let dir = base.join(&self.name);
            check(&dir, 3)?;
            let marker = dir.join(MARKER);
            if !marker.metadata().is_ok_and(|m| m.is_file() && m.len() == 8)
                || fs::read(&marker).ok().as_deref() != Some(self.name.as_bytes())
            {
                return Err(unavailable());
            }
        }
        Ok(())
    }

    /// Create both roots exclusively. An unsuccessful import only removes
    /// newly created directories. Existing saves are always read-only.
    pub fn create(documents: &Path, local: &Path, import: Option<&Path>) -> Result<Self> {
        check(documents, 0)?;
        check(local, 0)?;
        if documents == local {
            return Err(unavailable());
        }
        let dir = tempfile::Builder::new()
            .prefix("DT")
            .rand_bytes(6)
            .tempdir_in(documents)
            .map_err(|e| Error::io(documents, e))?;
        let name = dir
            .path()
            .file_name()
            .and_then(|n| n.to_str())
            .ok_or_else(unavailable)?
            .to_owned();
        let sandbox = Self {
            name,
            local: local.to_owned(),
        };
        sandbox.validate()?;
        if let Some(source) = import {
            copy_title(source, dir.path())?;
        }
        let other = local.join(&sandbox.name);
        fs::create_dir(&other).map_err(|e| Error::io(&other, e))?;
        let finish = || -> Result<()> {
            for path in [other.as_path(), dir.path()] {
                crate::atomic::write(&path.join(MARKER), sandbox.name.as_bytes())?;
            }
            sandbox.check(documents)
        };
        if let Err(error) = finish() {
            let _ = fs::remove_file(other.join(MARKER));
            let _ = fs::remove_dir(&other);
            return Err(error);
        }
        let _ = dir.keep();
        Ok(sandbox)
    }

    /// The caller must pass the disposable copy, after all archive operations.
    /// No redirect is ever persisted in project data or the reusable cache.
    pub fn redirect_copy(
        &self,
        documents: &Path,
        copy: &TempDir,
        installation: &Path,
    ) -> Result<()> {
        self.check(documents)?;
        let source = installation
            .canonicalize()
            .map_err(|e| Error::io(installation, e))?;
        let root = copy
            .path()
            .canonicalize()
            .map_err(|e| Error::io(copy.path(), e))?;
        if root.starts_with(&source) || source.starts_with(&root) {
            return Err(unavailable());
        }
        let (path, mut data) = verified_copy_data(&root)?;
        redirect(&mut data, &self.name)?;
        crate::atomic::write(&path, &data)?;
        if fs::read(&path).map_err(|e| Error::io(&path, e))? != data {
            return Err(unavailable());
        }
        Ok(())
    }
}

fn copy_title(source: &Path, dest: &Path) -> Result<()> {
    check(source, 2)?;
    let bad = || invalid("select one game title folder with profiles.dat and valid GF2 saves");
    let title = source
        .file_name()
        .and_then(|s| s.to_str())
        .ok_or_else(bad)?;
    let path = source.join("profiles.dat");
    if !path
        .metadata()
        .is_ok_and(|m| m.is_file() && m.len() <= 12 + 64 * 1284)
    {
        return Err(bad());
    }
    let data = fs::read(&path).map_err(|e| Error::io(&path, e))?;
    let list = players(&data, title).ok_or_else(bad)?;
    let folder = dest.join(title);
    fs::create_dir(&folder).map_err(|e| Error::io(&folder, e))?;
    let mut count = 0;
    for player in list {
        let id = player.id.to_string();
        let out = folder.join(&id);
        fs::create_dir(&out).map_err(|e| Error::io(&out, e))?;
        for save in directory(&source.join(id))? {
            let Some(name) = save.file_name().and_then(|s| s.to_str()) else {
                continue;
            };
            if !name.to_ascii_lowercase().starts_with("gf2-") || !save::snapshot::is_save_name(name)
            {
                continue;
            }
            if !save
                .metadata()
                .is_ok_and(|m| m.is_file() && m.len() == save::FILE_SIZE as u64)
                || count >= 256
            {
                return Err(bad());
            }
            let bytes = fs::read(&save).map_err(|e| Error::io(&save, e))?;
            if !save::SaveFile::parse(&bytes)?.checksums.ok() {
                return Err(bad());
            }
            let output = out.join(name);
            let modified = save
                .metadata()
                .and_then(|m| m.modified())
                .map_err(|e| Error::io(&save, e))?;
            crate::atomic::write(&output, &bytes)?;
            fs::File::options()
                .write(true)
                .open(&output)
                .and_then(|f| f.set_modified(modified))
                .map_err(|e| Error::io(&output, e))?;
            count += 1;
        }
    }
    if count == 0 || fs::read(&path).map_err(|e| Error::io(&path, e))? != data {
        return Err(bad());
    }
    crate::atomic::write(&folder.join("profiles.dat"), &data)
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn publisher_field_is_bounded_and_not_reused() {
        let mut bytes = vec![0xcc; PUBLISHER + 32];
        let field = "EA Games\0"
            .encode_utf16()
            .flat_map(u16::to_le_bytes)
            .collect::<Vec<_>>();
        bytes[PUBLISHER..PUBLISHER + 18].copy_from_slice(&field);
        assert!(redirect(&mut bytes, "invalid").is_err());
        redirect(&mut bytes, "DT123456").unwrap();
        assert_eq!(bytes[PUBLISHER - 1], 0xcc);
        assert_eq!(bytes[PUBLISHER + 18], 0xcc);
        assert!(redirect(&mut bytes, "DT654321").is_err());
    }

    #[test]
    fn private_roots_exclude_existing_folders_and_reject_swaps() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path().canonicalize().unwrap();
        let docs = root.join("Documents");
        let local = root.join("AppData/Local");
        for base in [&docs, &local] {
            fs::create_dir_all(base.join("EA Games")).unwrap();
            fs::write(base.join("EA Games/mine"), b"mine").unwrap();
        }
        let first = Sandbox::create(&docs, &local, None).unwrap();
        let second = Sandbox::create(&docs, &local, None).unwrap();
        assert_ne!(first.name, second.name);
        let before = fs::read_dir(&docs).unwrap().count();
        assert!(Sandbox::create(&docs, &local, Some(&docs.join("EA Games"))).is_err());
        assert_eq!(fs::read_dir(&docs).unwrap().count(), before);
        fs::remove_file(local.join(&first.name).join(MARKER)).unwrap();
        assert!(first.check(&docs).is_err());
        assert!(second.check(&docs).is_ok());
        let other = local.join(&second.name).join("linked");
        fs::hard_link(docs.join("EA Games/mine"), &other).unwrap();
        assert!(second.check(&docs).is_err());
        for base in [&docs, &local] {
            assert_eq!(fs::read(base.join("EA Games/mine")).unwrap(), b"mine");
        }
    }

    #[test]
    #[ignore = "requires local PC 1.0.789 and test saves"]
    fn sandbox_fixture_copy() {
        let root = PathBuf::from(std::env::var_os("GF2_MENU_FIXTURES").unwrap());
        let game = root.join("game").canonicalize().unwrap();
        let saves = root
            .join("saves/Documents/EA Games")
            .canonicalize()
            .unwrap();
        let title = directory(&saves).unwrap().remove(0);
        let data = tempfile::tempdir().unwrap();
        let docs = data.path().canonicalize().unwrap().join("Documents");
        let local = docs.parent().unwrap().join("Local");
        fs::create_dir(&docs).unwrap();
        fs::create_dir(&local).unwrap();
        let sandbox = Sandbox::create(&docs, &local, Some(&title)).unwrap();
        let entries = super::super::inspect_folder(&docs, &docs.join(sandbox.name())).unwrap();
        assert_eq!(entries[0].player.name, "bench");
        assert!(entries[0].languages.contains("EN"));
        let copy = tempfile::tempdir().unwrap();
        let exe = copy.path().join("godfather2.exe");
        let source = crate::play::find_executable(&game).unwrap();
        fs::copy(&source, &exe).unwrap();
        sandbox.redirect_copy(&docs, &copy, &game).unwrap();
        assert_ne!(sha256_hex(&fs::read(exe).unwrap()), SHA);
        assert_eq!(sha256_hex(&fs::read(source).unwrap()), SHA);
    }
}
