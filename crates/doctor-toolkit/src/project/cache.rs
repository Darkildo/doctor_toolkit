//! What the tool keeps in `.doctor/`: the build cache (`build.json`) and
//! the resource data that strings and logic are applied to (`base/`).

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::time::UNIX_EPOCH;

use serde::{Deserialize, Serialize};

use crate::workspace::store::sha256_hex;
use crate::workspace::{ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result};

use super::manifest::Entry;

/// Folder of the tool's data in the project.
pub const TOOL_DIR: &str = ".doctor";
/// The build cache in [`TOOL_DIR`]; deleting it only costs time.
pub const CACHE_FILE: &str = "build.json";
/// Resource data by SHA-256 in [`TOOL_DIR`]; needed to build strings and logic.
pub const BASE_DIR: &str = "base";

/// Version of the conversions between files and resource data: raised when
/// the same files give other data, so that entries built before are built
/// again.
const CONVERTER: u32 = 1;

/// How many hashes of earlier builds an entry remembers ([`Built::made`]).
const MADE_KEPT: usize = 32;

/// A file changed less than this before it was hashed may change again
/// within the same time stamp; it is hashed again next time.
const RACY_NS: u64 = 2_000_000_000;

/// State of a resource in the workspace: SHA-256 of the recorded data, or
/// `None` when the workspace does not change it.
pub type Outputs = BTreeMap<String, Option<String>>;

/// The state of an entry after its last build (or when the project was made).
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Built {
    /// Digest of the files (and patch) that were built.
    pub inputs: String,
    /// What the workspace had for the entry's resources and the resources
    /// the build added or changed besides them, by key.
    pub outputs: Outputs,
    /// Digest of what besides the files decides the result ([`params`]);
    /// empty in a cache written before it was recorded, which matches any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub params: String,
    /// The keys of `outputs` whose storage the workspace chose; `None` in a
    /// cache written before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub storage: Option<BTreeMap<String, StorageChoice>>,
    /// SHA-256 of the texts the workspace kept for the keys of `outputs`
    /// ([`crate::workspace::sources`]): an edit of comments changes no data.
    /// `None` in a cache written before it was recorded.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub texts: Option<BTreeMap<String, String>>,
    /// SHA-256 of the data and the texts earlier builds and pulls of this project left in
    /// the workspace for the entry, the newest last: data the project made
    /// itself is no edit of somebody else when an undo brings it back.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub made: Vec<String>,
}

impl Built {
    /// What `ws` has for `keys` after files with the digest `inputs` were
    /// built into it (or written from it) with the parameters `params`.
    /// `before` is the record this one replaces.
    pub fn now<'k>(
        ws: &Workspace,
        inputs: String,
        params: String,
        keys: impl Iterator<Item = &'k ResourceKey>,
        before: Option<&Built>,
    ) -> Self {
        let mut outputs = Outputs::new();
        let mut storage = BTreeMap::new();
        let mut texts = BTreeMap::new();
        for key in keys {
            if let Some(source) = ws.source(key) {
                texts.insert(key.to_string(), source.text.sha256.clone());
            }
            let change = ws.change(key);
            outputs.insert(key.to_string(), change.map(|c| c.payload.sha256.clone()));
            if let Some(change) = change.filter(|c| !c.storage.is_keep()) {
                storage.insert(key.to_string(), change.storage);
            }
        }
        let mut made: Vec<String> = before
            .iter()
            .flat_map(|b| b.made.iter().chain(b.outputs.values().flatten()))
            .chain(outputs.values().flatten())
            .chain(texts.values())
            .cloned()
            .collect();
        // The newest place of each.
        let mut seen = std::collections::HashSet::new();
        made.reverse();
        made.retain(|sha| seen.insert(sha.clone()));
        made.truncate(MADE_KEPT);
        made.reverse();
        Self {
            inputs,
            outputs,
            params,
            storage: Some(storage),
            texts: Some(texts),
            made,
        }
    }

    /// Takes what `ws` has now for those of the recorded keys that are in
    /// `touched`: another entry built them.
    pub fn refresh(&mut self, ws: &Workspace, touched: &BTreeSet<ResourceKey>) {
        for (text, sha) in &mut self.outputs {
            let Some(key) = text.parse().ok().filter(|k| touched.contains(k)) else {
                continue;
            };
            let change = ws.change(&key);
            *sha = change.map(|c| c.payload.sha256.clone());
            if let Some(sha) = sha
                && !self.made.contains(sha)
            {
                self.made.push(sha.clone());
            }
            if let Some(texts) = &mut self.texts {
                texts.remove(text);
                if let Some(source) = ws.source(&key) {
                    texts.insert(text.clone(), source.text.sha256.clone());
                }
            }
            if let Some(storage) = &mut self.storage {
                storage.remove(text);
                if let Some(change) = change.filter(|c| !c.storage.is_keep()) {
                    storage.insert(text.clone(), change.storage);
                }
            }
        }
    }

    /// The keys `ws` has other data (or another storage) for than was
    /// recorded.
    pub fn changed_in(&self, ws: &Workspace) -> Vec<&str> {
        self.outputs
            .iter()
            .filter(|(text, sha)| {
                let Ok(key) = text.parse::<ResourceKey>() else {
                    return true;
                };
                let change = ws.change(&key);
                if change.map(|c| &c.payload.sha256) != sha.as_ref() {
                    return true;
                }
                if let Some(texts) = &self.texts
                    && ws.source(&key).map(|s| &s.text.sha256) != texts.get(*text)
                {
                    return true;
                }
                match (&self.storage, change) {
                    (Some(storage), Some(change)) => {
                        storage.get(*text).copied().unwrap_or_default() != change.storage
                    }
                    _ => false,
                }
            })
            .map(|(text, _)| text.as_str())
            .collect()
    }

    /// Whether `ws` holds an edit of the entry's resources the project did
    /// not make: other data than was recorded, which no earlier build of the
    /// entry left there. A change that is gone (undone, reverted) is none.
    pub fn edited_in(&self, ws: &Workspace) -> bool {
        self.changed_in(ws).iter().any(|text| {
            let key = text.parse::<ResourceKey>().ok();
            // A text written since: the author's comments at least.
            let written = key.as_ref().and_then(|key| ws.source(key));
            if self.texts.is_some() && written.is_some_and(|s| !self.made.contains(&s.text.sha256))
            {
                return true;
            }
            let change = key.and_then(|key| ws.change(&key));
            change.is_some_and(|change| {
                !self.made.contains(&change.payload.sha256)
                    // A cache written before `made`: by the name of the operation.
                    && !(self.made.is_empty() && is_build_label(&change.label))
            })
        })
    }
}

/// Whether `label` is the name a build of a project gives its operation.
pub fn is_build_label(label: &str) -> bool {
    ["project ", "src/", "shared/"].iter().any(|what| {
        label
            .strip_prefix("Build ")
            .is_some_and(|l| l.starts_with(what))
    })
}

/// Digest of what of `entry` besides its files decides what a build records:
/// its resources, the data it is applied to, the storage it asks for, the
/// records of the resources it adds, and with a patch the id of the project
/// (the GUIDs of new objects come from it).
pub fn params(entry: &Entry, patch: bool, project_id: &str) -> String {
    let bytes =
        serde_json::to_vec(&Params::new(entry, patch, project_id)).expect("build parameters");
    sha256_hex(&bytes)
}

// CLI dependencies can enable serde_json/preserve_order, while a standalone
// editor may use sorted maps. Serialize a struct directly to keep one digest
// in both builds, including the fields of added resources.
#[derive(Serialize)]
struct Params<'a> {
    converter: u32,
    kind: &'a super::manifest::Kind,
    #[serde(rename = "type")]
    type_tag: &'a str,
    keys: &'a [ResourceKey],
    base: Option<&'a str>,
    template: &'a [String],
    storage: Vec<StorageChoice>,
    added: &'a [super::manifest::AddedSource],
    project: Option<&'a str>,
}

impl<'a> Params<'a> {
    fn new(entry: &'a Entry, patch: bool, project_id: &'a str) -> Self {
        Self {
            converter: CONVERTER,
            kind: &entry.kind,
            type_tag: &entry.type_tag,
            keys: &entry.keys,
            base: entry.base.as_deref(),
            template: &entry.template,
            storage: entry.keys.iter().map(|k| entry.storage_of(k)).collect(),
            added: &entry.added,
            project: patch.then_some(project_id),
        }
    }
}

/// Also recognize existing caches from builds using sorted JSON objects.
/// Only pay for the legacy representation on a mismatch.
pub(super) fn matches_params(saved: &str, entry: &Entry, patch: bool, project_id: &str) -> bool {
    if saved == params(entry, patch, project_id) {
        return true;
    }
    let mut sorted =
        serde_json::to_value(Params::new(entry, patch, project_id)).expect("build parameters");
    sorted.sort_all_objects();
    saved == sha256_hex(sorted.to_string().as_bytes())
}

/// A stream the project creates, as the last build or export left it in
/// the workspace.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuiltStream {
    pub stream: String,
    /// Digest of its description in `stream.toml` at that time
    /// ([`super::manifest::NewStreamSource::digest`]): a description that
    /// differs was changed by hand and is not built yet.
    #[serde(default)]
    pub described: String,
}

/// Size and time of a source file and its SHA-256.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileStamp {
    pub size: u64,
    pub mtime_ns: u64,
    /// When the file was hashed.
    pub hashed_ns: u64,
    /// When the system last changed the file or its times, and the number
    /// of the file, where the system tells (Unix): a file replaced or
    /// rewritten with its old size and time is read again. Zero in a cache
    /// written before.
    #[serde(default)]
    pub ctime_ns: u64,
    #[serde(default)]
    pub file_id: u64,
    pub sha256: String,
}

/// `.doctor/build.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct BuildCache {
    pub format: u32,
    /// Entry id (path of its main file from the project root) → last build.
    pub entries: BTreeMap<String, Built>,
    /// Source files (path from the project root) → stamp and hash.
    #[serde(default)]
    pub files: BTreeMap<String, FileStamp>,
    /// Folders of streams the project creates (path from the project root)
    /// → the stream, as the last build or export left them in the
    /// workspace. A folder that is gone names a stream to remove.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    pub streams: BTreeMap<String, BuiltStream>,
    /// Resources of the game the last build or pull left removed by the
    /// manifests: a line that is gone names one to bring back.
    #[serde(default, skip_serializing_if = "BTreeSet::is_empty")]
    pub removed: BTreeSet<ResourceKey>,
}

type SourceFiles = Vec<Vec<(String, Option<String>)>>;

impl BuildCache {
    pub fn path(root: &Path) -> PathBuf {
        root.join(TOOL_DIR).join(CACHE_FILE)
    }

    /// Reads the cache; a missing or unreadable cache is empty.
    pub fn read(root: &Path) -> Self {
        std::fs::read(Self::path(root))
            .ok()
            .and_then(|bytes| serde_json::from_slice::<Self>(&bytes).ok())
            .filter(|c| c.format <= super::config::FORMAT)
            .unwrap_or_default()
    }

    pub fn write(&self, root: &Path) -> Result<()> {
        let path = super::paths::inside(root, &format!("{TOOL_DIR}/{CACHE_FILE}"))?;
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        let text = if self.format == super::config::FORMAT {
            serde_json::to_string_pretty(self)
        } else {
            let mut copy = self.clone();
            copy.format = super::config::FORMAT;
            serde_json::to_string_pretty(&copy)
        }
        .map_err(|e| Error::InvalidArgument(e.to_string()))?;
        crate::atomic::write(&path, (text + "\n").as_bytes())
    }

    /// SHA-256 of `root/rel`; read only when its size or time changed since
    /// it was last hashed. `None` when the file does not exist.
    pub fn file_sha(&mut self, root: &Path, rel: &str) -> Result<Option<String>> {
        let stamp = self.stamp(root, rel)?;
        Ok(self.remember(rel, stamp))
    }

    fn remember(&mut self, rel: &str, stamp: Option<FileStamp>) -> Option<String> {
        let stamp = stamp?;
        let sha = stamp.sha256.clone();
        if self.files.get(rel) != Some(&stamp) {
            self.files.insert(rel.to_owned(), stamp);
        }
        Some(sha)
    }

    /// Hash in parallel without holding a lock across IO. Apply stamps in
    /// manifest order on the caller thread so diagnostics are deterministic.
    pub(super) fn source_files(
        &mut self,
        root: &Path,
        dir: &str,
        entries: &[Entry],
    ) -> Result<SourceFiles> {
        use rayon::prelude::*;
        let current = crate::work::current().unwrap_or_default();
        let scan = |entry: &Entry| {
            current.run(|| -> Result<Vec<_>> {
                crate::work::check()?;
                let row = entry
                    .files
                    .iter()
                    .map(|name| {
                        let rel = format!("{dir}/{name}");
                        let stamp = self.stamp(root, &rel)?;
                        Ok((rel, stamp))
                    })
                    .collect::<Result<Vec<_>>>()?;
                crate::work::advance();
                Ok(row)
            })
        };
        let rows: Vec<_> = if entries.len() < 32 {
            entries.iter().map(scan).collect()
        } else {
            // At most eight concurrent batches, even for a very wide pool.
            entries
                .par_iter()
                .with_min_len(entries.len().div_ceil(8))
                .map(scan)
                .collect()
        };
        rows.into_iter()
            .map(|row| {
                Ok(row?
                    .into_iter()
                    .map(|(rel, stamp)| {
                        let sha = self.remember(&rel, stamp);
                        (rel, sha)
                    })
                    .collect())
            })
            .collect()
    }

    fn stamp(&self, root: &Path, rel: &str) -> Result<Option<FileStamp>> {
        use sha2::{Digest, Sha256};
        use std::io::Read;
        let path = root.join(rel);
        let metadata = match std::fs::metadata(&path) {
            Ok(m) if m.is_file() => m,
            Ok(_) => return Ok(None),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(Error::io(&path, e)),
        };
        let mtime_ns = metadata
            .modified()
            .ok()
            .and_then(|m| m.duration_since(UNIX_EPOCH).ok())
            .map_or(0, |d| d.as_nanos() as u64);
        let (ctime_ns, file_id) = change_of(&metadata);
        if let Some(stamp) = self.files.get(rel)
            && stamp.size == metadata.len()
            && stamp.mtime_ns == mtime_ns
            && stamp.ctime_ns == ctime_ns
            && stamp.file_id == file_id
            && mtime_ns != 0
            && stamp.hashed_ns > mtime_ns.saturating_add(RACY_NS)
        {
            return Ok(Some(stamp.clone()));
        }
        let mut file = std::fs::File::open(&path).map_err(|e| Error::io(&path, e))?;
        let mut digest = Sha256::new();
        let mut size = 0;
        let mut buf = vec![0; metadata.len().clamp(4096, 256 << 10) as usize];
        loop {
            crate::work::check()?;
            let n = file.read(&mut buf).map_err(|e| Error::io(&path, e))?;
            if n == 0 {
                break;
            }
            digest.update(&buf[..n]);
            crate::work::read_bytes(n);
            crate::work::checked_bytes(n);
            size += n as u64;
        }
        Ok(Some(FileStamp {
            size,
            mtime_ns,
            hashed_ns: now_ns(),
            ctime_ns,
            file_id,
            sha256: format!("{:x}", digest.finalize()),
        }))
    }

    /// Forgets the times of the files, so that every one is read again: for
    /// what is published, and for a file system that keeps no honest times.
    pub fn forget_files(&mut self) {
        self.files.clear();
    }
}

/// When the file's data or times last changed, and its number.
#[cfg(unix)]
fn change_of(metadata: &std::fs::Metadata) -> (u64, u64) {
    use std::os::unix::fs::MetadataExt as _;
    let ns = i128::from(metadata.ctime()) * 1_000_000_000 + i128::from(metadata.ctime_nsec());
    (u64::try_from(ns).unwrap_or(0), metadata.ino())
}

#[cfg(not(unix))]
fn change_of(_: &std::fs::Metadata) -> (u64, u64) {
    (0, 0)
}

fn now_ns() -> u64 {
    std::time::SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos() as u64)
}

/// Digest of the inputs of an entry: each file (path relative to its
/// manifest and SHA-256) and the SHA-256 of its patch, if any.
pub fn digest(files: &[(&str, &str)], patch: Option<&str>) -> String {
    let mut text = String::new();
    for (path, sha) in files {
        text.push_str(path);
        text.push('\0');
        text.push_str(sha);
        text.push('\n');
    }
    if let Some(patch) = patch {
        text.push_str("patch\0");
        text.push_str(patch);
        text.push('\n');
    }
    sha256_hex(text.as_bytes())
}

/// Path of the base data with SHA-256 `sha` from the project root.
pub(super) fn base_file(sha: &str) -> String {
    format!(
        "{TOOL_DIR}/{BASE_DIR}/{}/{sha}",
        sha.get(..2).unwrap_or("xx")
    )
}

/// Whether `text` is a SHA-256 as the tool writes it.
pub(crate) fn is_sha256(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|b| b.is_ascii_hexdigit())
}

/// Keeps `data` in `.doctor/base/` and returns its SHA-256.
pub fn put_base(root: &Path, data: &[u8]) -> Result<String> {
    let sha = sha256_hex(data);
    let path = super::paths::inside(root, &base_file(&sha))?;
    if !path.exists() {
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        crate::atomic::write(&path, data)?;
    }
    Ok(sha)
}

/// The base data with SHA-256 `sha`, checked against it.
pub fn get_base(root: &Path, sha: &str) -> Result<Vec<u8>> {
    if !is_sha256(sha) {
        return Err(Error::InvalidArgument(format!(
            "`{sha}` is not a SHA-256 (64 hexadecimal digits)"
        )));
    }
    let path = root.join(base_file(sha));
    let data = std::fs::read(&path).map_err(|e| {
        Error::InvalidArgument(format!(
            "{}: {e}; the data the file is applied to is missing (make the project again)",
            path.display()
        ))
    })?;
    crate::work::read_bytes(data.len());
    crate::work::checked_bytes(data.len());
    if sha256_hex(&data) != sha {
        return Err(Error::InvalidArgument(format!(
            "{} is damaged (its SHA-256 does not match)",
            path.display()
        )));
    }
    Ok(data)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample() -> Entry {
        toml::from_str(
            r#"
name = "example"
kind = "document"
type = "chv"
ids = "12345678"
policy = "default"
files = ["example.json"]
keys = ["gf2/test:chv:12345678"]
"#,
        )
        .unwrap()
    }

    #[test]
    fn parallel_scan_preserves_order_checks_large_files_and_honours_cancel() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        std::fs::create_dir(root.join("shared")).unwrap();
        let mut entries = vec![sample(); 65];
        let mut expected = Vec::new();
        let mut total = 0;
        for (i, entry) in entries.iter_mut().enumerate() {
            entry.files = vec![format!("{i}.json"), "missing".into()];
            let data = vec![i as u8; if i == 42 { 600_000 } else { i }];
            total += data.len() as u64;
            let name = format!("shared/{i}.json");
            std::fs::write(root.join(&name), &data).unwrap();
            expected.push(vec![
                (name, Some(sha256_hex(&data))),
                ("shared/missing".into(), None),
            ]);
        }
        let mut cache = BuildCache::default();
        let work = crate::work::Work::default();
        let scan = work
            .run(|| cache.source_files(root, "shared", &entries))
            .unwrap();
        assert_eq!(scan, expected);
        assert_eq!(work.io_bytes().checked, total);
        assert_eq!(work.io_bytes().read, total);
        cache.forget_files();
        assert!(work.cancel());
        assert!(matches!(
            work.run(|| cache.source_files(root, "shared", &entries)),
            Err(Error::Cancelled)
        ));
        assert!(cache.files.is_empty());
        std::fs::write(root.join("shared/3.json"), b"new").unwrap();
        expected[3][0].1 = Some(sha256_hex(b"new"));
        assert_eq!(
            cache.source_files(root, "shared", &entries).unwrap(),
            expected
        );
    }

    #[test]
    fn cli_and_editor_share_parameter_digests_and_read_legacy_caches() {
        let mut entry = sample();
        let ordered = sha256_hex(br#"{"converter":1,"kind":"document","type":"chv","keys":["gf2/test:chv:12345678"],"base":null,"template":[],"storage":["keep"],"added":[],"project":null}"#);
        let sorted = sha256_hex(br#"{"added":[],"base":null,"converter":1,"keys":["gf2/test:chv:12345678"],"kind":"document","project":null,"storage":["keep"],"template":[],"type":"chv"}"#);
        assert_eq!(params(&entry, false, ""), ordered);
        for digest in [&ordered, &sorted] {
            assert!(matches_params(digest, &entry, false, ""));
            assert!(!matches_params(digest, &entry, true, "project"));
        }
        entry.base = Some("different".into());
        assert!(!matches_params(&sorted, &entry, false, ""));
    }

    #[test]
    fn digests_change_with_any_file_or_the_patch() {
        let a = digest(&[("a.png", "11"), ("b.png", "22")], None);
        assert_ne!(a, digest(&[("a.png", "11"), ("b.png", "23")], None));
        assert_ne!(a, digest(&[("a.png", "11")], None));
        assert_ne!(a, digest(&[("a.png", "11"), ("b.png", "22")], Some("33")));
        assert_eq!(a, digest(&[("a.png", "11"), ("b.png", "22")], None));
    }

    #[test]
    fn files_are_hashed_again_only_when_they_change() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(dir.path().join("x"), b"one").unwrap();
        let mut cache = BuildCache::default();
        let first = cache.file_sha(dir.path(), "x").unwrap().unwrap();
        assert_eq!(first, sha256_hex(b"one"));
        std::fs::write(dir.path().join("x"), b"two!").unwrap();
        assert_eq!(
            cache.file_sha(dir.path(), "x").unwrap().unwrap(),
            sha256_hex(b"two!")
        );
        assert_eq!(cache.file_sha(dir.path(), "missing").unwrap(), None);
        let sha = put_base(dir.path(), b"base").unwrap();
        assert_eq!(get_base(dir.path(), &sha).unwrap(), b"base");
        cache.write(dir.path()).unwrap();
        assert_eq!(BuildCache::read(dir.path()).files.len(), 1);
    }
}
