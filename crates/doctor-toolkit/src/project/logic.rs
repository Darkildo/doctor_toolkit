//! A project of editable game logic. It uses the normal source formats,
//! shared manifests, build cache, patches and undoable project workspace.

mod diff;
pub use diff::{Details, Difference};
mod review;
mod watch;
pub use review::{Review, ReviewedEntry, TextChange};
pub use watch::{SourceChanges, SourceWatch};

use super::{
    CreateOptions, CreateReport, Kind, NewDocument, Project, config::BuildSettings,
    document::WORKSPACE_DIR,
};
use crate::game::GameInstance;
use crate::navigation::GameIndex;
use crate::resource::{
    chv::TYPE_CHV, dlg::TYPE_DLG, graph::TYPE_GRAPH, logic_import, lua::TYPE_LUA,
    trinity::TYPE_TRINITY_SEQ_MASTER,
};
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result, work};
use std::path::Path;
use std::sync::{Arc, atomic::AtomicBool};

const TYPE_LH2: u32 = crate::hash::sdbm(b"lh2");

fn included(t: u32) -> bool {
    logic_import::is_supported(t)
        || matches!(
            t,
            TYPE_GRAPH | TYPE_LUA | TYPE_LH2 | TYPE_DLG | TYPE_CHV | TYPE_TRINITY_SEQ_MASTER
        )
}

/// Export all supported logic, scripts, text and scene/dialogue documents
/// without copying the installation's workspace, textures or meshes.
pub fn create(
    game: &GameInstance,
    root: &Path,
    doc: &NewDocument,
    index: Option<&GameIndex>,
) -> Result<(Project, CreateReport)> {
    if game.has_staged() {
        return Err(Error::InvalidArgument(
            "use the original game or snapshot for a logic project".into(),
        ));
    }
    if let Some(db) = game.database() {
        db.check_output(root)?;
    }
    if root.is_dir()
        && std::fs::read_dir(root)
            .map_err(|e| Error::io(root, e))?
            .next()
            .is_some()
    {
        return Err(Error::InvalidArgument(
            "a logic project needs a new or empty directory".into(),
        ));
    }
    let ws = Workspace::for_project(game, &root.join(WORKSPACE_DIR))?;
    let (resources, errors) = game.build_index(|_| {});
    work::check()?;
    if let Some((_, err)) = errors.into_iter().next() {
        return Err(err);
    }
    let mut selection = Vec::new();
    for stream in resources.entries.chunk_by(|a, b| a.stream == b.stream) {
        let ids: Vec<_> = stream
            .iter()
            .filter(|r| included(r.header.type_id))
            .map(|r| r.resource as usize)
            .collect();
        if !ids.is_empty() {
            selection.push((stream[0].stream as usize, ids));
        }
    }
    if selection.is_empty() {
        return Err(Error::InvalidArgument("no logic resources found".into()));
    }
    let options = CreateOptions {
        name: doc.name.clone(),
        id: doc.id.clone(),
        author: doc.author.clone(),
        selection,
        settings: BuildSettings {
            workspace: Some(WORKSPACE_DIR.into()),
            ..Default::default()
        },
    };
    super::create(
        game,
        &ws,
        index,
        root,
        &options,
        &|_, _| {},
        &AtomicBool::new(false),
    )
}

/// One match per source file, including the resource needed for navigation.
/// A line of zero denotes a match in the name, key or file path.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Hit {
    pub entry: String,
    pub key: ResourceKey,
    pub file: String,
    pub line: usize,
    pub snippet: String,
    pub name: String,
}

/// A point-in-time view. Rebuild after edits; no access to the game or disk
/// is needed to search or follow a hit.
#[derive(Debug)]
pub struct SearchIndex(Vec<Arc<Source>>);

#[derive(Debug)]
struct Source {
    /// Why the text is not in the index; its name and key still are.
    unread: Option<String>,
    bytes: u64,
    identity: Hit,
    aliases: Vec<ResourceKey>,
    metadata: String,
    chunks: Vec<Chunk>,
}

// Large SimGroups can exceed 100 MiB of JSON. Cut at line boundaries,
// so a single-line query only inflates likely chunks. The two filters
// cannot discard a matching line. Collisions just cost an exact check.
#[derive(Debug)]
struct Chunk {
    first_line: usize,
    pairs: [u64; 64],
    grams: Vec<u64>,
    text: Vec<u8>,
}

fn grams(text: &str) -> impl Iterator<Item = u32> + '_ {
    text.as_bytes().windows(4).map(|w| {
        let hash = u32::from_le_bytes(w.try_into().unwrap()).wrapping_mul(0x9e3779b1);
        hash ^ (hash >> 16)
    })
}

fn bit(value: u32, n: usize) -> (usize, u64) {
    ((value as usize >> 6) & (n - 1), 1 << (value % 64))
}

impl Chunk {
    fn new(first_line: usize, text: &str) -> Self {
        let mut filter = vec![0u64; (text.len() / 64).clamp(16, 4096).next_power_of_two()];
        let folded = text.to_lowercase();
        let mut pairs = [0u64; 64];
        for pair in folded.as_bytes().windows(2) {
            pairs[usize::from(pair[0] & 63)] |= 1u64 << (pair[1] & 63);
        }
        for value in grams(&folded) {
            let (i, mask) = bit(value, filter.len());
            filter[i] |= mask;
        }
        Self {
            first_line,
            pairs,
            grams: filter,
            text: lz4_flex::compress_prepend_size(text.as_bytes()),
        }
    }

    fn possible(&self, needle: &str, filter: &[u32]) -> bool {
        needle
            .as_bytes()
            .windows(2)
            .take(16)
            .all(|p| self.pairs[usize::from(p[0] & 63)] & (1u64 << (p[1] & 63)) != 0)
            && filter.iter().all(|&value| {
                let (i, mask) = bit(value, self.grams.len());
                self.grams[i] & mask != 0
            })
    }

    fn read(&self) -> Option<Vec<u8>> {
        lz4_flex::decompress_size_prepended(&self.text).ok()
    }
}

impl Source {
    fn new(identity: Hit, aliases: Vec<ResourceKey>, mut text: &str) -> Self {
        use std::fmt::Write;
        let mut metadata = format!("{}\n{}\n{}", identity.file, identity.name, identity.key);
        for key in &aliases {
            let _ = write!(metadata, "\n{key}");
        }
        let bytes = text.len() as u64;
        let mut chunks = Vec::new();
        const SIZE: usize = 16 << 10;
        let mut first_line = 1;
        while !text.is_empty() {
            let end = text
                .as_bytes()
                .get(SIZE..)
                .and_then(|b| b.iter().position(|&c| c == b'\n'))
                .map_or(text.len(), |n| SIZE + n + 1);
            let (part, rest) = text.split_at(end);
            chunks.push(Chunk::new(first_line, part));
            first_line += part.bytes().filter(|&b| b == b'\n').count();
            text = rest;
        }
        Self {
            unread: None,
            bytes,
            identity,
            aliases,
            metadata: metadata.to_lowercase(),
            chunks,
        }
    }

    fn unread(identity: Hit, aliases: Vec<ResourceKey>, why: impl Into<String>) -> Self {
        Self {
            unread: Some(why.into()),
            ..Self::new(identity, aliases, "")
        }
    }

    fn content(&self, needle: &str, filter: &[u32]) -> Option<Hit> {
        if needle.contains('\n') {
            let mut data = Vec::new();
            for chunk in &self.chunks {
                data.extend(chunk.read()?);
            }
            return self.matched(needle, 1, &data);
        }
        self.chunks
            .iter()
            .filter(|c| c.possible(needle, filter))
            .find_map(|c| self.matched(needle, c.first_line, &c.read()?))
    }

    fn matched(&self, needle: &str, first_line: usize, data: &[u8]) -> Option<Hit> {
        let source = std::str::from_utf8(data).ok()?;
        let folded = source.to_lowercase();
        let start = folded.find(needle)?;
        let line = folded[..start].bytes().filter(|&b| b == b'\n').count();
        let original = source.lines().nth(line)?.trim();
        let lower = original.to_lowercase();
        let column = lower
            .find(needle)
            .map(|i| lower[..i].chars().count())
            .unwrap_or_default();
        let start = original
            .char_indices()
            .nth(column.saturating_sub(48))
            .map_or(0, |(i, _)| i);
        let snippet = original[start..].chars().take(180).collect();
        Some(Hit {
            line: line + first_line,
            snippet,
            ..self.identity.clone()
        })
    }
}

impl SearchIndex {
    /// Index the current source files, including unapplied SimGroup patches.
    /// Optional navigation labels supply names for otherwise anonymous records.
    pub fn build(project: &Project, index: Option<&GameIndex>) -> Result<Self> {
        Self::collect(project, index, None, false)
    }

    /// The editor can still search remaining files after an external deletion.
    /// Missing required inputs are diagnosed by the Project panel and preview.
    pub fn available(project: &Project, index: Option<&GameIndex>) -> Result<Self> {
        Self::collect(project, index, None, true)
    }

    /// Re-read only changed files. Unchanged chunks are shared with searches
    /// already in flight; removing a file also removes its old matches.
    pub fn refresh(
        &self,
        project: &Project,
        index: Option<&GameIndex>,
        changes: &SourceChanges,
    ) -> Result<Self> {
        Self::collect(project, index, Some((self, changes)), true)
    }

    fn collect(
        project: &Project,
        index: Option<&GameIndex>,
        update: Option<(&Self, &SourceChanges)>,
        skip_missing: bool,
    ) -> Result<Self> {
        /// Text of one file, and of all of them.
        const LIMIT: u64 = 128 << 20;
        const TOTAL: u64 = 2 << 30;
        use rayon::prelude::*;
        use std::io::Read;
        let changed = |name: &str| update.is_none_or(|(_, set)| set.reload || set.includes(name));
        let mut retained = Vec::new();
        let mut retained_bytes = 0;
        if let Some((old, _)) = update {
            for source in &old.0 {
                if !changed(&source.identity.file) {
                    retained_bytes += source.bytes;
                    retained.push(source.clone());
                }
            }
        }
        let mut files = Vec::new();
        for (id, entry, dir) in project.entries() {
            let Some((key, aliases)) = entry.keys.split_first() else {
                continue;
            };
            if !included(key.type_id)
                || !matches!(
                    entry.kind,
                    Kind::Logic | Kind::Strings | Kind::Document | Kind::Script
                )
            {
                continue;
            }
            for file in entry
                .files
                .iter()
                .map(|f| format!("{dir}/{f}"))
                .chain(Project::patch_path(dir, entry))
                .filter(|file| changed(file))
            {
                let name = index
                    .and_then(|idx| idx.find_key(key).map(|r| idx.label(r)))
                    .filter(|n| !n.is_empty() && n != &entry.ids)
                    .unwrap_or_else(|| entry.name.clone());
                files.push((
                    Hit {
                        entry: id.clone(),
                        key: key.clone(),
                        file,
                        line: 0,
                        snippet: String::new(),
                        name,
                    },
                    aliases,
                ));
            }
        }
        let current = work::current();
        let bytes = std::sync::atomic::AtomicU64::new(retained_bytes);
        let sources = files
            .into_par_iter()
            .map(|(hit, aliases)| {
                if let Some(task) = &current {
                    task.check()?;
                }
                let path = super::paths::inside(project.root(), &hit.file)?;
                let file = match std::fs::File::open(&path) {
                    Ok(file) => file,
                    Err(error)
                        if error.kind() == std::io::ErrorKind::NotFound
                            && (skip_missing || hit.file.starts_with("patches/")) =>
                    {
                        return Ok(None);
                    }
                    Err(error) => return Err(Error::io(&path, error)),
                };
                let meta = file.metadata().map_err(|e| Error::io(&path, e))?;
                if !meta.is_file() {
                    return Err(Error::InvalidArgument(format!(
                        "not a regular source: {}",
                        hit.file
                    )));
                }
                // One file that cannot be searched must not take the search
                // of all others away.
                let aliases = aliases.to_vec();
                let unread =
                    |hit, aliases, why: &str| Ok(Some(Arc::new(Source::unread(hit, aliases, why))));
                let too_large = "larger than 128 MiB, its text is not searched";
                if meta.len() > LIMIT {
                    return unread(hit, aliases, too_large);
                }
                let mut data = Vec::with_capacity(meta.len() as usize);
                file.take(LIMIT + 1)
                    .read_to_end(&mut data)
                    .map_err(|e| Error::io(&path, e))?;
                let n = data.len() as u64;
                if n > LIMIT {
                    return unread(hit, aliases, too_large);
                }
                let Ok(text) = String::from_utf8(data) else {
                    return unread(hit, aliases, "not UTF-8 text, only its name is searched");
                };
                use std::sync::atomic::Ordering::Relaxed;
                if bytes.fetch_add(n, Relaxed) > TOTAL - n {
                    bytes.fetch_sub(n, Relaxed);
                    let why = "the project has more than 2 GiB of text, this file is not searched";
                    return unread(hit, aliases, why);
                }
                Ok(Some(Arc::new(Source::new(hit, aliases, &text))))
            })
            .collect::<Result<Vec<_>>>()?;
        retained.extend(sources.into_iter().flatten());
        retained.sort_by(|a, b| a.identity.file.cmp(&b.identity.file));
        Ok(Self(retained))
    }

    pub fn len(&self) -> usize {
        self.0.len()
    }

    /// The files whose text is not searched, each with the reason. They are
    /// still found by name, path and key.
    pub fn unread(&self) -> impl Iterator<Item = (&str, &str)> {
        self.0
            .iter()
            .filter_map(|s| Some((s.identity.file.as_str(), s.unread.as_deref()?)))
    }

    pub fn is_empty(&self) -> bool {
        self.0.is_empty()
    }

    /// Literal case-insensitive search. Names, IDs and paths precede text.
    pub fn query(&self, query: &str, limit: usize) -> Vec<Hit> {
        let q = query.trim().to_lowercase();
        if q.is_empty() || limit == 0 {
            return Vec::new();
        }
        let needle = q
            .strip_prefix("0x")
            .filter(|hex| hex.len() == 8 && hex.bytes().all(|b| b.is_ascii_hexdigit()))
            .unwrap_or(&q);
        let mut hits = Vec::new();
        let mut remaining = Vec::new();
        for source in &self.0 {
            if source.metadata.contains(needle) {
                let mut hit = source.identity.clone();
                if !hit.key.to_string().to_lowercase().contains(needle)
                    && let Some(alias) = source
                        .aliases
                        .iter()
                        .find(|k| k.to_string().to_lowercase().contains(needle))
                {
                    hit.key = alias.clone();
                }
                hit.snippet = hit.key.to_string();
                hits.push(hit);
                if hits.len() == limit {
                    return hits;
                }
            } else {
                remaining.push(source);
            }
        }
        let filter = grams(needle).take(128).collect::<Vec<_>>();
        use rayon::prelude::*;
        // Indexed collection preserves a stable result order across workers.
        for batch in remaining.chunks(2048) {
            let matched = batch
                .par_iter()
                .map(|source| source.content(needle, &filter))
                .collect::<Vec<_>>();
            hits.extend(matched.into_iter().flatten().take(limit - hits.len()));
            if hits.len() == limit {
                break;
            }
        }
        hits
    }
}

#[cfg(test)]
#[path = "logic/tests.rs"]
mod revision_tests;

#[cfg(test)]
mod tests {
    use super::*;
    use crate::{asset_db::Database, project::BuildOptions, testing};
    use std::fs;

    #[test]
    fn large_text_finds_late_unicode_short_queries_and_cross_chunk_lines() {
        let hit = Hit {
            entry: "e".to_owned(),
            key: "test:simgroup:00000001".parse().unwrap(),
            file: "notes".to_owned(),
            line: 0,
            name: "n".to_owned(),
            snippet: String::new(),
        };
        let mut text = "aa\n".repeat(12_000);
        text.push_str("Длинная строка\nzz\n");
        let index = SearchIndex(vec![Arc::new(Source::new(hit, vec![], &text))]);
        assert!(index.0[0].chunks.len() > 1);
        assert_eq!(index.query("ДЛИННАЯ", 1)[0].line, 12001);
        assert_eq!(index.query("ZZ", 1)[0].line, 12002);
        assert_eq!(index.query("aa\nдлинная", 1)[0].line, 12000);
        assert!(index.query("zZx", 1).is_empty());
    }

    #[test]
    fn search_offline_edit_build_and_undo_both_sources() {
        let tmp = tempfile::tempdir().unwrap();
        let source = tmp.path().join("game");
        fs::create_dir(&source).unwrap();
        testing::write_game(&source).unwrap();
        let native = GameInstance::open(&source).unwrap();
        let db = Database::build(&native, &tmp.path().join("db")).unwrap();
        for game in [native, GameInstance::from_database(db)] {
            let path = tmp.path().join(if game.is_database() {
                "packed"
            } else {
                "native"
            });
            let doc = NewDocument {
                name: "Logic".into(),
                id: None,
                author: String::new(),
            };
            let (project, report) = create(&game, &path, &doc, None).unwrap();
            assert!(report.entries > 0);
            assert!(
                project
                    .entries()
                    .all(|(_, e, _)| included(e.keys[0].type_id))
            );
            assert_eq!(project.workspace_dir().unwrap(), path.join(WORKSPACE_DIR));
            assert!(project.config.game.path.is_none());
            let reopened = project.game(None).unwrap();
            let mut workspace = project.workspace(&reopened).unwrap();
            let build = |ws: &mut Workspace| {
                project
                    .build(&reopened, ws, &BuildOptions::default())
                    .unwrap()
            };
            assert!(build(&mut workspace).built.is_empty());
            let (entry, strings, _) = project
                .entries()
                .find(|(_, e, _)| e.kind == Kind::Strings)
                .unwrap();
            let file = path.join(&entry);
            let mut json: serde_json::Value =
                serde_json::from_slice(&fs::read(&file).unwrap()).unwrap();
            json["entries"][0]["text"] = "Хранилище".into();
            fs::write(&file, serde_json::to_vec_pretty(&json).unwrap()).unwrap();
            let idx = SearchIndex::build(&project, None).unwrap();
            let found = idx.query("хРАНИЛИЩЕ", 1);
            assert_eq!(found.len(), 1);
            assert_eq!(found[0].file, entry);
            assert!(found[0].line > 0 && found[0].snippet.contains("Хранилище"));
            assert_eq!(found[0].key, strings.keys[0]);
            let id = format!("0x{:08X}", strings.keys[0].ids[3]);
            assert!(
                idx.query(&id, 100)
                    .iter()
                    .any(|h| h.line == 0 && h.entry == entry)
            );
            assert!(idx.query("   ", 1).is_empty());
            assert!(idx.query(&entry, 0).is_empty());
            let report = build(&mut workspace);
            assert!(report.errors.is_empty(), "{report:?}");
            assert_eq!(report.built.len(), 1);
            assert!(build(&mut workspace).built.is_empty());
            assert!(workspace.undo().unwrap().is_some());
            assert_eq!(workspace.changes().count(), 0);
            if let Some(db) = game.database() {
                db.verify().unwrap();
            }
        }
    }
}
