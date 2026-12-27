//! Inspect only real files. The staged game may contain the mod registry
//! and backups. None of those are input to a saved build.
use super::{Archive, Part, digest, invalid};
use crate::{Error, Result, asset_db, play::start::CMD_FILE, work};
use sha2::{Digest, Sha256};
use std::collections::{BTreeMap, BTreeSet};
use std::fs::{self, File, Metadata};
use std::io::{self, Read, Write};
use std::path::{Path, PathBuf};
use tempfile::TempDir;

pub(super) fn canonical(path: &Path) -> Result<PathBuf> {
    fs::canonicalize(path).map_err(|e| Error::io(path, e))
}

pub(in crate::play::profiles) fn physical(path: &Path) -> Result<Option<Metadata>> {
    let meta = match fs::symlink_metadata(path) {
        Ok(meta) => meta,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(Error::io(path, e)),
    };
    #[cfg(windows)]
    let linked = std::os::windows::fs::MetadataExt::file_attributes(&meta) & 0x400 != 0
        || (meta.is_file()
            && File::open(path)
                .and_then(winapi_util::file::information)
                .map_err(|e| Error::io(path, e))?
                .number_of_links()
                > 1);
    #[cfg(unix)]
    let linked = meta.is_file() && std::os::unix::fs::MetadataExt::nlink(&meta) > 1;
    #[cfg(not(any(unix, windows)))]
    let linked = false;
    if linked || (!meta.is_file() && !meta.is_dir()) {
        return Err(invalid(format!(
            "not a physical file or directory: {}",
            path.display()
        )));
    }
    Ok(Some(meta))
}

fn data(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    lower.ends_with(".str") || lower.ends_with(".toc")
}

fn media(rel: &str) -> bool {
    let lower = rel.to_ascii_lowercase();
    lower == "text/localetable.txt"
        || (lower.starts_with("movies/") && lower.ends_with(".vp6"))
        || (!lower.contains('/') && crate::container::big::archive_number(Path::new(rel)).is_some())
}

fn reserved(rel: &str) -> bool {
    rel.split('/').any(|part| {
        part.eq_ignore_ascii_case("scripts") || part.eq_ignore_ascii_case("_doctor_toolkit")
    })
}

pub(super) fn check_member(rel: &str) -> Result<()> {
    if rel != CMD_FILE {
        asset_db::validate_path(rel)?;
        if reserved(rel) {
            return Err(invalid(format!("reserved path in test build: {rel}")));
        }
    }
    Ok(())
}

pub(super) fn hash_ok(hash: &str) -> bool {
    hash.len() == 64 && hash.bytes().all(|c| c.is_ascii_hexdigit())
}

/// Hash the same bytes we copy and check cancellation even in large movies.
pub(super) fn transfer(
    mut source: impl Read,
    mut target: Option<&mut dyn Write>,
    buffer: &mut [u8],
) -> io::Result<Part> {
    let mut sha = Sha256::new();
    let mut len = 0;
    loop {
        work::check().map_err(io::Error::other)?;
        let n = source.read(buffer)?;
        if n == 0 {
            break;
        }
        len += n as u64;
        work::read_bytes(n);
        sha.update(&buffer[..n]);
        work::checked_bytes(n);
        if let Some(output) = target.as_mut() {
            output.write_all(&buffer[..n])?;
            work::written_bytes(n);
        }
    }
    Ok(Part {
        len,
        sha256: format!("{:x}", sha.finalize()),
    })
}

fn inventory(root: &Path, staged: bool) -> Result<BTreeMap<String, u64>> {
    let mut files = BTreeMap::new();
    let mut seen = BTreeSet::new();
    let mut dirs = vec![root.to_owned()];
    while let Some(dir) = dirs.pop() {
        for entry in fs::read_dir(&dir).map_err(|e| Error::io(&dir, e))? {
            work::check()?;
            let path = entry.map_err(|e| Error::io(&dir, e))?.path();
            let Some(meta) = physical(&path)? else {
                return Err(invalid("the temporary copy changed"));
            };
            let name = path
                .file_name()
                .and_then(|s| s.to_str())
                .filter(|s| !s.contains(['\\', ':']) && !s.ends_with([' ', '.']))
                .ok_or_else(|| invalid("invalid filename in the temporary copy"))?;
            if staged && dir == root && name == "_doctor_toolkit" && meta.is_dir() {
                continue;
            }
            let rel = path
                .strip_prefix(root)
                .unwrap()
                .to_str()
                .unwrap()
                .replace('\\', "/");
            if reserved(&rel) || !seen.insert(rel.to_lowercase()) {
                return Err(invalid(format!(
                    "unexpected or ambiguous path in test copy: {rel}"
                )));
            }
            if meta.is_dir() {
                dirs.push(path);
            } else {
                files.insert(rel, meta.len());
            }
        }
    }
    Ok(files)
}

impl Archive {
    pub(super) fn check_copy(&self, copy: &TempDir) -> Result<()> {
        let cache = self.check_dir()?;
        let root = copy.path();
        if !physical(root)?.is_some_and(|meta| meta.is_dir()) {
            return Err(invalid("choose a fresh temporary copy"));
        }
        let path = canonical(root)?;
        self.outside_sources(&path)?;
        if path.starts_with(&cache) || cache.starts_with(&path) {
            return Err(invalid("keep the cache outside the temporary game copy"));
        }
        Ok(())
    }

    pub(super) fn outside_sources(&self, path: &Path) -> Result<()> {
        for source in [&self.project, &self.installation]
            .into_iter()
            .chain(self.source.as_ref())
        {
            if source.exists() && path.starts_with(canonical(source)?) {
                return Err(invalid("choose a folder outside the game and project"));
            }
        }
        Ok(())
    }

    /// In prepare mode (a byte budget) discover overrides. In restore mode
    /// (None) require exact original names and contents, with no extras.
    pub(super) fn inspect(
        &self,
        root: &Path,
        input: &BTreeMap<String, Option<String>>,
        budget: Option<u64>,
    ) -> Result<(String, BTreeMap<String, Part>)> {
        let staged = budget.is_some();
        let mut available = budget.unwrap_or(0);
        let mut clean = BTreeMap::new();
        let files = inventory(root, staged)?;
        for (name, hash) in input {
            let rel = name.replace('\\', "/");
            if !files.contains_key(&rel)
                || clean.contains_key(&rel)
                || rel.eq_ignore_ascii_case(CMD_FILE)
                || (!data(&rel)
                    && !media(&rel)
                    && !rel.to_ascii_lowercase().ends_with(".exe")
                    && !rel.to_ascii_lowercase().ends_with(".dll"))
                || hash
                    .as_deref()
                    .map_or_else(|| !media(&rel), |s| !hash_ok(s))
            {
                return Err(invalid(format!(
                    "missing or invalid clean game file: {rel}"
                )));
            }
            clean.insert(rel, hash.clone());
        }
        if !clean.keys().any(|k| data(k)) {
            return Err(invalid("empty stream inventory"));
        }
        for rel in files.keys() {
            if !clean.contains_key(rel) && (!staged || check_member(rel).is_err()) {
                return Err(invalid(format!("unexpected file in test copy: {rel}")));
            }
        }
        work::stage(work::Stage::Checking, files.len());
        let mut changes = BTreeMap::new();
        // A staged file can change after the copy check. Read this version
        // in full and compare results in path order, independent of IO order.
        let parts = work::verify_files(
            files.into_iter().collect(),
            |(_, size)| *size,
            || vec![0; 1 << 20],
            |buffer, (rel, size)| {
                work::item(&rel);
                let path = root.join(&rel);
                let part = File::open(&path)
                    .and_then(|f| transfer(f, None, buffer))
                    .map_err(|e| Error::io(&path, e))?;
                if part.len != size {
                    return Err(invalid("the temporary copy changed"));
                }
                work::advance();
                Ok((rel, part))
            },
        )?;
        for (rel, part) in parts.into_iter().collect::<BTreeMap<_, _>>() {
            work::check()?;
            match clean.get_mut(&rel) {
                Some(hash @ None) => *hash = Some(part.sha256),
                Some(Some(hash)) if part.sha256 == *hash => {}
                _ if staged && (data(&rel) || rel == CMD_FILE) => {
                    check_member(&rel)?;
                    available = available.checked_sub(part.len).ok_or_else(|| {
                        invalid("saved test builds exceed the 2 GiB limit for this profile")
                    })?;
                    changes.insert(rel, part);
                }
                _ => {
                    return Err(invalid(format!(
                        "file differs from clean installation: {rel}"
                    )));
                }
            }
        }
        if staged && changes.get(CMD_FILE) != self.command.as_ref() {
            return Err(invalid("cmd.txt does not match the test profile"));
        }
        Ok((digest(&clean)?, changes))
    }
}
