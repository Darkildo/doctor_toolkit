//! The workspace's version of the sources: [`Project::pull`] writes it into
//! the files of entries that are out of sync, [`Project::export_workspace`]
//! writes sources for everything the project's own workspace holds.
//!
//! Everything a pull writes is made in memory first and put in place
//! together ([`paths::Changes`]): an entry that fails, or a disk that is
//! full, leaves the project as it was.

use std::collections::{BTreeMap, BTreeSet};

use crate::export::gltf::AssetSource;
use crate::game::GameInstance;
use crate::resource::simgroup::{Object, Packet, SimGroup};
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result, work};

use super::cache::{self, BuildCache};
use super::paths::{self, Changes};
use super::removed::{RemovalStatus, put_removals};
use super::{
    Additions, Entry, EntryState, EntryStatus, Folder, Kind, NewStreamSource, Project,
    SimGroupPatch, cook, create, document, guid, manifest, manifest_path, plain,
};

/// Options of [`Project::pull_with`].
#[derive(Debug, Clone, Default)]
pub struct PullOptions {
    /// Only entries whose id (path from the root) starts with one of these.
    pub only: Vec<String>,
    /// Also entries whose files were changed too ([`EntryState::Conflict`]):
    /// the workspace's version replaces them. Otherwise they are listed in
    /// [`PullReport::conflicts`] and left alone.
    pub take_workspace: bool,
}

/// What [`Project::pull_with`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PullReport {
    /// Entries whose files now hold the workspace's version (ids).
    pub pulled: Vec<String>,
    /// Entries removed with their files: the workspace no longer adds the
    /// resource.
    pub removed: Vec<String>,
    /// Resources of the game whose removal the manifests say now, or no
    /// longer say: the workspace removed them or has them again.
    pub removals: Vec<RemovalStatus>,
    /// Entries left alone because their files were changed too, with what
    /// to do.
    pub conflicts: Vec<String>,
    /// `path: error` of each entry that cannot be written; nothing of it is.
    pub errors: Vec<String>,
    /// What else happened (a patch folded into its source).
    pub notes: Vec<String>,
}

/// What [`Project::export_workspace`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct SourcesReport {
    /// Entries written for changes that had no sources (ids).
    pub added: Vec<String>,
    /// Entries whose files now hold the workspace's version.
    pub pulled: Vec<String>,
    /// Entries and folders of streams removed: the workspace no longer adds
    /// the resource or creates the stream.
    pub removed: Vec<String>,
    /// As [`PullReport::removals`].
    pub removals: Vec<RemovalStatus>,
    /// Streams the workspace creates whose description was written.
    pub streams: Vec<String>,
    pub files: usize,
    pub bytes: u64,
    /// What stays in the workspace only or was kept as raw data, and why.
    pub notes: Vec<String>,
}

/// An entry made anew from the workspace, not written yet.
struct Pulled {
    folder: usize,
    entry: usize,
    fresh: Entry,
    id: String,
    built: cache::Built,
}

/// A pull made in memory.
#[derive(Default)]
struct Prepared {
    changes: Changes,
    pulled: Vec<Pulled>,
    /// Entries to remove: folder, id, files from the root.
    removed: Vec<(usize, String, Vec<String>)>,
    /// Removals to write into the manifests, or to take out of them.
    removals: Vec<RemovalStatus>,
    errors: Vec<String>,
    notes: Vec<String>,
}

impl Project {
    /// Writes the workspace's version of out-of-sync entries (`ids`, or all
    /// of them) into their files, so that the project follows edits made
    /// elsewhere. Returns the ids written. Strings and logic also take the
    /// workspace's data as their new base. An entry of a resource the
    /// project adds that the workspace no longer has is removed with its
    /// files (its id is returned too): that is the workspace's version.
    ///
    /// An entry that cannot be written, or whose file was changed too, is
    /// an error, and then nothing is written at all; [`Self::pull_with`]
    /// writes the others and tells about it.
    pub fn pull(
        &mut self,
        game: &GameInstance,
        ws: &Workspace,
        ids: &[String],
    ) -> Result<Vec<String>> {
        let options = PullOptions {
            only: ids.to_vec(),
            ..PullOptions::default()
        };
        self.pull_all(game, ws, &options)
    }

    /// [`Self::pull`] with options: all of the entries, or an error and
    /// nothing.
    pub fn pull_all(
        &mut self,
        game: &GameInstance,
        ws: &Workspace,
        options: &PullOptions,
    ) -> Result<Vec<String>> {
        let report = self.pull_entries(game, ws, options, true)?;
        let mut manifests: Vec<String> = report
            .removals
            .iter()
            .map(RemovalStatus::manifest)
            .collect();
        manifests.dedup();
        Ok(report
            .pulled
            .into_iter()
            .chain(report.removed)
            .chain(manifests)
            .collect())
    }

    /// [`Self::pull`] with options: the entries that cannot be written are
    /// told in the report, the others are written.
    pub fn pull_with(
        &mut self,
        game: &GameInstance,
        ws: &Workspace,
        options: &PullOptions,
    ) -> Result<PullReport> {
        self.pull_entries(game, ws, options, false)
    }

    fn pull_entries(
        &mut self,
        game: &GameInstance,
        ws: &Workspace,
        options: &PullOptions,
        strict: bool,
    ) -> Result<PullReport> {
        self.no_open_variant(ws)?;
        let mut cache = BuildCache::read(&self.root);
        let status = self.status_with(ws, &mut cache)?;
        let mut report = PullReport::default();
        let mut wanted = Vec::new();
        let named = |id: &str| {
            options.only.is_empty()
                || options
                    .only
                    .iter()
                    .any(|o| id.starts_with(o.trim_end_matches('/')))
        };
        for entry in status.entries {
            match entry.state {
                _ if !named(&entry.id) => {}
                EntryState::OutOfSync => wanted.push(entry),
                EntryState::Conflict if options.take_workspace => wanted.push(entry),
                EntryState::Conflict => report.conflicts.push(format!(
                    "{}: conflict: {}, and the resource was edited in the workspace; keep a copy \
                     of the file and take the workspace's version (`project pull \
                     --take-workspace`), or build the file over the edit (`project build \
                     --take-files`)",
                    entry.id,
                    if entry.inputs.is_some() {
                        "the file changed"
                    } else {
                        "the file is gone"
                    }
                )),
                _ => {}
            }
        }
        let mut prepared = self.prepare_pull(game, ws, &wanted, None);
        prepared.removals = self.removals_to_pull(ws, &cache, named);
        report.removals = prepared.removals.clone();
        report.errors = prepared.errors.clone();
        report.notes = prepared.notes.clone();
        work::check()?;
        if strict && !(report.errors.is_empty() && report.conflicts.is_empty()) {
            let all: Vec<&str> = report
                .errors
                .iter()
                .chain(&report.conflicts)
                .map(String::as_str)
                .collect();
            return Err(Error::InvalidArgument(match all.as_slice() {
                [one] => format!("{one}; nothing is written"),
                many => format!("nothing is written:\n  {}", many.join("\n  ")),
            }));
        }
        work::check()?;
        document::ensure_gitattributes(&self.root)?;
        (report.pulled, report.removed) = self.commit_pull(ws, &mut cache, prepared)?;
        Ok(report)
    }

    /// Makes the workspace's version of the entries `wanted` in memory.
    /// Models are written again only with `assets`.
    fn prepare_pull(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        wanted: &[EntryStatus],
        mut assets: Option<&mut (dyn AssetSource + '_)>,
    ) -> Prepared {
        let mut all = Prepared::default();
        let gone = self.gone(ws);
        work::stage(work::Stage::Building, wanted.len());
        for status in wanted {
            // The one who puts the pull in place asks as well.
            if work::check().is_err() {
                break;
            }
            work::advance();
            work::item(&status.id);
            let (folder, index) = self
                .locate_entry(&status.id)
                .expect("the status lists entries of the project");
            let dir = &self.folders[folder].dir;
            let whole = &self.folders[folder].manifest.resources[index];
            let entry = &whole
                .without(&gone)
                .expect("an entry without resources is not out of sync");
            // What the project adds and the workspace no longer has.
            if entry.is_added() && entry.keys.iter().all(|k| ws.change(k).is_none()) {
                let files: Vec<String> = entry.files.iter().map(|f| format!("{dir}/{f}")).collect();
                for file in &files {
                    all.changes.remove(file.clone());
                }
                all.removed.push((folder, status.id.clone(), files));
                continue;
            }
            let lent: Option<&mut dyn AssetSource> = match &mut assets {
                Some(assets) => Some(&mut **assets),
                None => None,
            };
            match self.prepare_entry(game, ws, status, dir, entry, lent, &mut all.notes) {
                Ok((changes, fresh, built)) => {
                    all.changes.extend(changes);
                    all.pulled.push(Pulled {
                        folder,
                        entry: index,
                        id: format!("{dir}/{}", fresh.files[0]),
                        fresh: fresh.with_all_of(whole),
                        built,
                    });
                }
                Err(error) => {
                    let message = plain(&error);
                    all.errors.push(if message.starts_with(&status.id) {
                        message
                    } else {
                        format!("{}: {message}", status.id)
                    });
                }
            }
        }
        all
    }

    #[allow(clippy::too_many_arguments)]
    fn prepare_entry(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        status: &EntryStatus,
        dir: &str,
        entry: &Entry,
        assets: Option<&mut dyn AssetSource>,
        notes: &mut Vec<String>,
    ) -> Result<(Changes, Entry, cache::Built)> {
        // Edits of the workspace apply to what the patch gave. The file is
        // what the patch is applied to, so it must not have the result too:
        // a new object would be there twice after the next build.
        let mut patch = None;
        let mut below = None;
        if let Some(path) = &status.patch {
            let full = self.root.join(path);
            let text = std::fs::read(&full).map_err(|e| Error::io(&full, e))?;
            let parsed = SimGroupPatch::parse(&String::from_utf8_lossy(&text))
                .map_err(|e| super::at(path, e))?;
            let current = create::entry_data(game, ws, entry)?;
            let scope = cook::patch_scope(&self.config.project.id, entry);
            patch = Some((path, text));
            if !parsed.is_empty() {
                below = without_patch(&parsed, &current, &scope)?;
                if below.is_none() {
                    // The edits touch what the patch sets: the file takes
                    // all of it and the patch has done its work.
                    let (path, text) = patch.take().expect("set above");
                    let kept = (1..)
                        .map(|n| match n {
                            1 => format!("{path}.merged"),
                            n => format!("{path}.merged-{n}"),
                        })
                        .find(|p| !self.root.join(p).exists())
                        .expect("a number that is free");
                    notes.push(format!(
                        "{}: the edits of the workspace change what {path} sets, so the file has \
                         the result of the patch now; the patch is kept as {kept} and no longer \
                         applied",
                        status.id
                    ));
                    let mut changes = Changes::default();
                    changes.write(kept, text);
                    changes.remove(path.clone());
                    let (more, fresh) = self.fresh(game, ws, dir, entry, assets, None)?;
                    changes.extend(more);
                    let built = self.pulled_state(ws, dir, &fresh, &changes, None);
                    return Ok((changes, fresh, built));
                }
            }
        }
        let (changes, fresh) = self.fresh(game, ws, dir, entry, assets, below)?;
        let left: Vec<&str> = entry
            .files
            .iter()
            .filter(|f| cook::is_authors_input(entry.kind, f) && !fresh.files.contains(f))
            .map(String::as_str)
            .collect();
        if !left.is_empty() {
            notes.push(format!(
                "{}: the file has the result of {} now, so the entry no longer lists them; they \
                 stay in {dir}",
                status.id,
                left.join(", ")
            ));
        }
        let sha = patch.map(|(_, text)| crate::workspace::store::sha256_hex(&text));
        let built = self.pulled_state(ws, dir, &fresh, &changes, sha.as_deref());
        Ok((changes, fresh, built))
    }

    /// The files of `entry` made of the workspace's data (or of `data`).
    fn fresh(
        &self,
        game: &GameInstance,
        ws: &Workspace,
        dir: &str,
        entry: &Entry,
        assets: Option<&mut dyn AssetSource>,
        data: Option<Vec<u8>>,
    ) -> Result<(Changes, Entry)> {
        create::export_entry(game, ws, &self.root, dir, entry, &self.config, assets, data)
    }

    /// The build record of an entry written from the workspace.
    fn pulled_state(
        &self,
        ws: &Workspace,
        dir: &str,
        fresh: &Entry,
        changes: &Changes,
        patch: Option<&str>,
    ) -> cache::Built {
        let shas: Vec<String> = fresh
            .files
            .iter()
            .map(|f| {
                let bytes = changes.contents(&format!("{dir}/{f}")).unwrap_or_default();
                crate::workspace::store::sha256_hex(bytes)
            })
            .collect();
        let pairs: Vec<(&str, &str)> = fresh
            .files
            .iter()
            .zip(&shas)
            .map(|(f, s)| (f.as_str(), s.as_str()))
            .collect();
        cache::Built::now(
            ws,
            cache::digest(&pairs, patch),
            cache::params(fresh, patch.is_some(), &self.config.project.id),
            fresh.keys.iter(),
            None,
        )
    }

    /// Puts a prepared pull in place: the files, the manifests, then the
    /// build cache. Returns the ids written and the ids removed.
    fn commit_pull(
        &mut self,
        ws: &Workspace,
        cache: &mut BuildCache,
        prepared: Prepared,
    ) -> Result<(Vec<String>, Vec<String>)> {
        let Prepared {
            mut changes,
            pulled,
            removed,
            removals,
            ..
        } = prepared;
        if pulled.is_empty() && removed.is_empty() && removals.is_empty() {
            cache.write(&self.root)?;
            return Ok(Default::default());
        }
        let mut folders = self.folders.clone();
        let mut touched = BTreeSet::new();
        for p in &pulled {
            folders[p.folder].manifest.resources[p.entry] = p.fresh.clone();
            touched.insert(p.folder);
        }
        for (folder, id, _) in &removed {
            let dir = folders[*folder].dir.clone();
            folders[*folder]
                .manifest
                .resources
                .retain(|e| format!("{dir}/{}", e.files[0]) != *id);
            touched.insert(*folder);
        }
        // By name: a folder made for a removal moves the others.
        let mut touched: BTreeSet<String> = touched
            .into_iter()
            .map(|at: usize| folders[at].dir.clone())
            .collect();
        touched.extend(put_removals(&mut folders, &removals, cache));
        for folder in folders.iter().filter(|f| touched.contains(&f.dir)) {
            let Folder { dir, manifest } = folder;
            changes.write(manifest_path(dir), manifest.to_text()?.into_bytes());
        }
        changes.commit(&self.root)?;
        self.folders = folders;
        for (_, id, files) in &removed {
            cache.entries.remove(id);
            for file in files {
                cache.files.remove(file);
            }
        }
        let mut keys: BTreeSet<ResourceKey> = BTreeSet::new();
        let mut ids = Vec::new();
        for p in pulled {
            keys.extend(p.fresh.keys);
            cache.entries.insert(p.id.clone(), p.built);
            ids.push(p.id);
        }
        // Another entry with the same resources (the textures a model was
        // built with) has them as they are now.
        for built in cache.entries.values_mut() {
            built.refresh(ws, &keys);
        }
        cache.write(&self.root)?;
        Ok((ids, removed.into_iter().map(|(_, id, _)| id).collect()))
    }

    /// Writes sources for everything the project's own workspace holds, so
    /// that `src/` describes all of it: new entries for the changes no
    /// entry has yet (resources replaced and added, with the description of
    /// the streams the workspace creates), the workspace's version of the
    /// entries that are out of sync ([`Self::pull`]; models too, with
    /// `index`), and nothing left of what the workspace no longer adds or
    /// creates. Files changed and not built yet are left as they are.
    /// `index` names the files and gives models their materials and
    /// textures.
    ///
    /// Only for a project with its own workspace: the workspace of the game
    /// may hold other work, which a project made of streams does not take.
    pub fn export_workspace(
        &mut self,
        game: &GameInstance,
        ws: &Workspace,
        index: Option<&crate::navigation::GameIndex>,
    ) -> Result<SourcesReport> {
        use crate::navigation::unpack::{AssetMaps, IndexAssets};
        self.no_open_variant(ws)?;
        if !self.has_own_workspace() {
            return Err(Error::InvalidArgument(
                "the project builds into the workspace of the game, which may hold other work; \
                 sources of a workspace are written for a project with its own workspace (make \
                 one from the workspace: `project new GAME DIR --move-workspace`)"
                    .into(),
            ));
        }
        document::ensure_gitattributes(&self.root)?;
        let mut report = SourcesReport::default();
        let mut cache = BuildCache::read(&self.root);

        // 1. Entries that are out of sync follow the workspace.
        let status = self.status_with(ws, &mut cache)?;
        work::check()?;
        for entry in &status.entries {
            if entry.state == EntryState::Conflict {
                report.notes.push(format!(
                    "{}: conflict: the file and the resource in the workspace both changed; left \
                     as it is (`project pull --take-workspace` or `project build --take-files`)",
                    entry.id
                ));
            }
        }
        let wanted: Vec<EntryStatus> = status
            .entries
            .into_iter()
            .filter(|e| e.state == EntryState::OutOfSync)
            .collect();
        let maps = index
            .filter(|_| wanted.iter().any(|e| e.kind == Kind::Model))
            .map(AssetMaps::new);
        let mut assets = index
            .zip(maps.as_ref())
            .map(|(index, maps)| IndexAssets::new(game, index, maps));
        let mut prepared = self.prepare_pull(
            game,
            ws,
            &wanted,
            assets
                .as_mut()
                .map(|a| a as &mut dyn crate::export::gltf::AssetSource),
        );
        prepared.removals = self.removals_to_pull(ws, &cache, |_| true);
        report.removals = prepared.removals.clone();
        report.notes.extend(prepared.errors.iter().cloned());
        report.notes.extend(prepared.notes.iter().cloned());

        // 2. What no entry has yet: new files, next to the others. Until
        // they are written the project is as it was.
        let covered: BTreeSet<ResourceKey> = self
            .entries()
            .flat_map(|(_, e, _)| e.keys.clone())
            .collect();
        let mut selection: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
        let mut additions = Additions::default();
        for change in ws.changes().filter(|c| !covered.contains(&c.key)) {
            if change.is_added() {
                additions.resources.push(change.key.clone());
                continue;
            }
            // Said by the manifest of its stream.
            if change.removed {
                continue;
            }
            let place = game.find_stream(&change.key.stream).and_then(|s| {
                let file = game.open_stream(s).ok()?;
                Some((s, change.key.find_in(file.layout())?))
            });
            match place {
                Some((s, r)) => selection.entry(s).or_default().push(r),
                None => report
                    .notes
                    .push(format!("{} is not in the game; no sources", change.key)),
            }
        }
        for stream in ws.new_streams() {
            let dir = create::stream_dir(&stream.name);
            if !self.folders.iter().any(|f| f.dir == dir) {
                additions.streams.push(stream.name.clone());
            }
        }
        let selection: Vec<(usize, Vec<usize>)> = selection.into_iter().collect();
        let exported = match selection.is_empty() && additions.is_empty() {
            true => None,
            false => {
                let planned = prepared.changes.paths();
                Some(create::export_more(
                    game, ws, index, self, &selection, &additions, &planned,
                )?)
            }
        };
        (report.pulled, report.removed) = work::no_return()
            .and_then(|()| self.commit_pull(ws, &mut cache, prepared))
            .inspect_err(|_| {
                if let Some(exported) = &exported {
                    exported.remove_files(&self.root);
                }
            })?;
        for stream in ws.new_streams() {
            let dir = create::stream_dir(&stream.name);
            let described = NewStreamSource::of(stream);
            let recorded = cache::BuiltStream {
                stream: stream.name.clone(),
                described: described.digest(),
            };
            match self.folders.iter_mut().find(|f| f.dir == dir) {
                Some(folder) if folder.manifest.new.as_ref() == Some(&described) => {
                    cache.streams.insert(dir, recorded);
                }
                // A description changed in `stream.toml` and not built yet
                // is the author's, like a changed file.
                Some(folder)
                    if folder.manifest.new.as_ref().is_some_and(|new| {
                        cache
                            .streams
                            .get(&dir)
                            .is_none_or(|built| built.described != new.digest())
                    }) =>
                {
                    report.notes.push(format!(
                        "{dir}/{}: the description of stream {} was changed and is not built; \
                         left as it is",
                        manifest::STREAM_MANIFEST,
                        stream.name
                    ));
                }
                // Described anew: the workspace changed how it is loaded.
                Some(folder) => {
                    folder.manifest.new = Some(described);
                    folder.manifest.stream = Some(stream.name.clone());
                    folder
                        .manifest
                        .write(&paths::inside(&self.root, &manifest_path(&dir))?)?;
                    report.streams.push(stream.name.clone());
                    cache.streams.insert(dir, recorded);
                }
                // Its description comes with its resources.
                None => {}
            }
        }
        if let Some(exported) = exported {
            report.files = exported.report.files;
            report.bytes = exported.report.bytes;
            report.notes.extend(exported.report.notes);
            for (dir, fresh) in exported.manifests {
                let id = &self.config.project.id;
                create::record(&mut cache, ws, &self.root, id, &dir, &fresh)?;
                report.added.extend(
                    fresh
                        .resources
                        .iter()
                        .map(|e| format!("{dir}/{}", e.files[0])),
                );
                if fresh.new.is_some() {
                    report.streams.extend(fresh.stream.clone());
                }
                let folder = match self.folders.iter().position(|f| f.dir == dir) {
                    Some(at) => {
                        let folder = &mut self.folders[at];
                        folder.manifest.resources.extend(fresh.resources);
                        if folder.manifest.new.is_none() {
                            folder.manifest.new = fresh.new;
                        }
                        folder
                    }
                    None => {
                        self.folders.push(Folder {
                            dir: dir.clone(),
                            manifest: fresh,
                        });
                        self.folders.last_mut().expect("pushed above")
                    }
                };
                folder
                    .manifest
                    .resources
                    .sort_by(|a, b| a.files[0].cmp(&b.files[0]));
                folder
                    .manifest
                    .write(&paths::inside(&self.root, &manifest_path(&dir))?)?;
            }
        }

        // 3. Streams the workspace no longer creates.
        let mut gone = Vec::new();
        for folder in &self.folders {
            let (Some(stream), Some(_)) = (&folder.manifest.stream, &folder.manifest.new) else {
                continue;
            };
            // Only a folder that was built or written from the workspace:
            // one written by hand and not built yet is the author's.
            if ws.new_stream(stream).is_some() || !cache.streams.contains_key(&folder.dir) {
                continue;
            }
            if folder.manifest.resources.is_empty() {
                let manifest = paths::inside(&self.root, &manifest_path(&folder.dir))?;
                let _ = std::fs::remove_file(manifest);
                let _ = std::fs::remove_dir(self.root.join(&folder.dir));
                cache.streams.remove(&folder.dir);
                gone.push(folder.dir.clone());
            } else {
                report.notes.push(format!(
                    "{}: the workspace does not create {stream}, but the folder has files that \
                     were changed and not built; a build creates the stream again",
                    folder.dir
                ));
            }
        }
        self.folders.retain(|f| !gone.contains(&f.dir));
        report.removed.extend(gone);
        let outside = ws.file_changes().count();
        if outside > 0 {
            report.notes.push(format!(
                "{outside} file(s) outside the streams (sound archives, movies) have no sources: \
                 they stay in the workspace"
            ));
        }
        report.notes.sort();
        self.folders.sort_by(|a, b| a.dir.cmp(&b.dir));
        cache.write(&self.root)?;
        Ok(report)
    }
}

/// The group a patch is applied to so that it gives `data`: `data` without
/// the objects the patch adds. `None` when the patch does not give the same
/// objects back, because something it sets was edited.
fn without_patch(patch: &SimGroupPatch, data: &[u8], scope: &str) -> Result<Option<Vec<u8>>> {
    let whole = SimGroup::parse(data)?;
    let mut group = whole.clone();
    for new in &patch.new {
        let guid = guid::derived(scope, &new.name, |_| false);
        if let Some(at) = group.objects.iter().position(|o| o.guid == guid) {
            group.remove_object(at)?;
        }
    }
    let below = group.encode();
    let mut again = SimGroup::parse(&below)?;
    // A patch that does not apply any more is not one to keep.
    if patch.apply(&mut again, scope).is_err() {
        return Ok(None);
    }
    let again = SimGroup::parse(&again.encode())?;
    Ok(same_objects(&whole, &again).then_some(below))
}

/// Whether two groups hold the same objects, in any order.
fn same_objects(a: &SimGroup, b: &SimGroup) -> bool {
    type Attrs<'a> = Vec<(u16, &'a crate::resource::simgroup::Value)>;
    fn packet(p: &Packet) -> (u32, u16, Attrs<'_>) {
        let attrs = p.attrs.iter().map(|a| (a.index, &a.value)).collect();
        (p.class.0, p.attr_count, attrs)
    }
    let same = |x: &Object, y: &Object| {
        (x.flags, x.flags2, x.class, &x.links) == (y.flags, y.flags2, y.class, &y.links)
            && x.components.map(|p| packet(&a.packets[p]))
                == y.components.map(|p| packet(&b.packets[p]))
            && x.packets.len() == y.packets.len()
            && x.packets
                .iter()
                .zip(&y.packets)
                .all(|(&p, &q)| packet(&a.packets[p]) == packet(&b.packets[q]))
    };
    let by_guid: BTreeMap<[u8; 16], &Object> = b.objects.iter().map(|o| (o.guid.0, o)).collect();
    (a.version, a.group_hash, a.flags) == (b.version, b.group_hash, b.flags)
        && a.objects.len() == b.objects.len()
        && by_guid.len() == b.objects.len()
        && a.objects
            .iter()
            .all(|x| by_guid.get(&x.guid.0).is_some_and(|y| same(x, y)))
}
