//! `unpack` and `pack`: resources as a tree of files in common formats.
//!
//! [`unpack`] writes the chosen resources to `<dir>/<stream>/<type>/<name>.<ext>`
//! and a `manifest.json` that maps every file to its resource keys with the
//! SHA-256 of the file and of the resource data. [`pack`] finds the files
//! whose contents changed since and records them **in the workspace**, never
//! in the game files, with the importers of the library:
//!
//! | Resource | Files | Editable |
//! |---|---|---|
//! | texture (`tg4h` + `tg4d`) | PNG (first surface), DDS for cube and volume textures or with `dds` | yes |
//! | string table (`lh2`) | JSON as written by `text-export` | yes |
//! | model (`mesh`) | glTF (`.glb`, default), FBX, OBJ or USD with side files in `<name>_textures/` | yes: imported again over the mesh |
//! | game logic, rigs | JSON | no, `.bin` |
//! | sound bank (`sbk`) | `.snu` or WAV per sound | no, `.bin` |
//! | script (`lua`) | `.luac` | yes (raw) |
//! | everything else | `.bin`, the decompressed data | yes (raw) |
//!
//! Files that are only views (glTF, JSON of game logic, sounds) are marked
//! as such in the manifest; changing one is an error at `pack`, as is a file
//! that is not in the manifest or a missing file. Nothing is recorded when
//! any file is in error.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::export::gltf::AssetSource;
use crate::game::{GameInstance, StreamFile};
use crate::resource::lh2::StringTable;
use crate::resource::logic;
use crate::resource::material::Material;
use crate::resource::mesh::{self, Model, TYPE_MESH};
use crate::resource::names::type_tags;
use crate::resource::rcb::{self, Skeleton};
use crate::resource::texture::{self, TYPE_TG4D, TYPE_TG4H, Texture, TexturePair};
use crate::resource::{audio, lua};
use crate::scene::{self, ModelFormat};
use crate::workspace::store::sha256_hex;
use crate::workspace::{ResourceEdit, ResourceKey, StorageChoice, Workspace};
use crate::{Error, Result, work};

use super::index::{Anchor, GameIndex, RecordId, Target};

/// Name of the manifest file in an unpacked directory.
pub const MANIFEST: &str = "manifest.json";
/// Value of the manifest's `format` field.
pub const FORMAT: &str = "doctor-toolkit-unpack";
/// Current version of the manifest format.
pub const VERSION: u32 = 1;

const TYPE_LH2: u32 = crate::hash::sdbm(b"lh2");
const TYPE_APX: u32 = crate::hash::sdbm(b"apx");

/// What a file of an unpacked directory holds.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "kebab-case")]
pub enum FileKind {
    /// A texture as PNG; `keys` are its `tg4h` and `tg4d`.
    TexturePng,
    /// A texture as DDS; `keys` are its `tg4h` and `tg4d`.
    TextureDds,
    /// A string table as JSON.
    Strings,
    /// The decompressed data of one resource.
    Raw,
    /// A conversion for reading only (JSON, sounds); not imported.
    View,
    /// A model (glTF, FBX, OBJ, USD) of a `mesh`; imported over it again.
    Model,
    /// A file next to a model (material library, texture); a change
    /// imports the model of the same resource again.
    ModelFile,
}

impl FileKind {
    pub fn is_editable(self) -> bool {
        self != Self::View
    }
}

/// One file of an unpacked directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct FileEntry {
    /// Path relative to the directory, with forward slashes.
    pub path: String,
    pub kind: FileKind,
    /// Resources the file stands for.
    pub keys: Vec<ResourceKey>,
    /// SHA-256 of the file as written.
    pub sha256: String,
    /// SHA-256 of the data of each resource of `keys` when it was unpacked.
    pub sources: Vec<String>,
    /// What [`pack`] made of the file; `None` when it was not packed.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub packed: Option<Packed>,
}

/// A file as [`pack`] recorded it.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Packed {
    /// SHA-256 of the file (of a model: over it and its side files).
    pub file: String,
    /// SHA-256 of the data packs of the file left in the workspace, the
    /// newest last. Other data there is somebody else's edit.
    pub data: Vec<String>,
}

/// `manifest.json` of an unpacked directory.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Manifest {
    pub format: String,
    pub version: u32,
    /// Profile of the game the files come from.
    pub game: String,
    pub files: Vec<FileEntry>,
}

impl Manifest {
    /// Reads `<dir>/manifest.json`.
    pub fn read(dir: &Path) -> Result<Self> {
        let path = dir.join(MANIFEST);
        let text = std::fs::read_to_string(&path).map_err(|e| Error::io(&path, e))?;
        let manifest: Self = serde_json::from_str(&text)
            .map_err(|e| Error::InvalidArgument(format!("{}: {e}", path.display())))?;
        if manifest.format != FORMAT {
            return Err(Error::InvalidArgument(format!(
                "{} is not an unpack manifest",
                path.display()
            )));
        }
        if manifest.version > VERSION {
            return Err(Error::InvalidArgument(format!(
                "{} has version {}; this tool reads up to {VERSION}",
                path.display(),
                manifest.version
            )));
        }
        for entry in &manifest.files {
            crate::project::paths::check_relative(&entry.path)
                .map_err(|e| crate::project::at(&path.display().to_string(), e))?;
        }
        Ok(manifest)
    }

    fn write(&self, dir: &Path) -> Result<()> {
        let text = serde_json::to_string_pretty(self)
            .map_err(|e| Error::InvalidArgument(e.to_string()))?;
        crate::atomic::write(&dir.join(MANIFEST), (text + "\n").as_bytes())
    }
}

/// Options of [`unpack`].
#[derive(Debug, Clone, Copy)]
pub struct UnpackOptions {
    /// Textures as DDS instead of PNG.
    pub dds: bool,
    /// Sounds of banks as WAV instead of `.snu`.
    pub wav: bool,
    /// Also write the raw data of resources that get a view (models, game
    /// logic, rigs, sound banks), so that they can be edited and packed.
    pub raw: bool,
    /// Write views at all (glTF, JSON, sounds).
    pub views: bool,
    /// Embed materials, textures and skeletons in models (needs the index).
    pub model_assets: bool,
    /// File format of models.
    pub model_format: ModelFormat,
    /// Also replace files that were changed since they were written, and
    /// files of the same name that no export wrote. Otherwise they are kept
    /// ([`UnpackReport::kept`]).
    pub overwrite: bool,
}

impl Default for UnpackOptions {
    fn default() -> Self {
        Self {
            dds: false,
            wav: false,
            raw: true,
            views: true,
            model_assets: true,
            model_format: ModelFormat::Glb,
            overwrite: false,
        }
    }
}

/// What [`unpack`] wrote.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct UnpackReport {
    pub files: usize,
    pub resources: usize,
    pub bytes: u64,
    /// Resources that could not be converted, with the reason; their raw data
    /// is written instead when possible.
    pub failed: Vec<String>,
    /// Files (paths in the directory) left as they are, because they were
    /// changed since an earlier export wrote them, or no export wrote them.
    pub kept: Vec<String>,
    pub cancelled: bool,
}

/// Resources to unpack: per stream (index into [`GameInstance::streams`]),
/// resource indices in stream order.
pub type Selection = Vec<(usize, Vec<usize>)>;

/// Every resource of the named streams (all streams when empty) whose type is
/// in `types` (all types when empty).
pub fn select(game: &GameInstance, streams: &[String], types: &[u32]) -> Result<Selection> {
    let chosen: Vec<usize> = if streams.is_empty() {
        (0..game.streams().len()).collect()
    } else {
        streams
            .iter()
            .map(|name| {
                game.find_stream(name)
                    .ok_or_else(|| Error::InvalidArgument(format!("stream `{name}` not found")))
            })
            .collect::<Result<_>>()?
    };
    let mut selection = Vec::new();
    for s in chosen {
        let stream = game.open_stream(s)?;
        let resources: Vec<usize> = (0..stream.layout().resources.len())
            .filter(|&i| {
                types.is_empty() || types.contains(&stream.layout().resources[i].header.type_id)
            })
            .collect();
        if !resources.is_empty() {
            selection.push((s, resources));
        }
    }
    Ok(selection)
}

/// The selection of a list of index records.
pub fn select_records(index: &GameIndex, records: &[RecordId]) -> Selection {
    let mut by_stream: BTreeMap<usize, Vec<usize>> = BTreeMap::new();
    for &id in records {
        by_stream
            .entry(index.stream_of(id))
            .or_default()
            .push(index.record(id).resource as usize);
    }
    by_stream
        .into_iter()
        .map(|(s, mut list)| {
            list.sort_unstable();
            list.dedup();
            (s, list)
        })
        .collect()
}

/// Writes the selected resources into `out` with a manifest. An existing
/// manifest in `out` is kept and updated, so several exports can share a
/// directory: a resource keeps the file name it has there, and a file that
/// was changed since it was written stays as it is
/// ([`UnpackReport::kept`]), unless [`UnpackOptions::overwrite`] is set. A
/// manifest that cannot be read is an error: without it the changed files
/// cannot be told from the others. `index` gives file names and the materials, textures and
/// skeletons of models; without it files are named by id and models carry
/// geometry only.
///
/// `progress(done, total)` counts resources; `cancel` stops between streams.
pub fn unpack(
    game: &GameInstance,
    index: Option<&GameIndex>,
    selection: &Selection,
    out: &Path,
    options: UnpackOptions,
    progress: &(dyn Fn(usize, usize) + Sync),
    cancel: &AtomicBool,
) -> Result<UnpackReport> {
    unpack_edited(game, None, index, selection, out, options, progress, cancel)
}

/// [`unpack`] of the resources as they are with the edits recorded in
/// `workspace`, applied to the game or not.
#[allow(clippy::too_many_arguments)]
pub fn unpack_edited(
    game: &GameInstance,
    workspace: Option<&Workspace>,
    index: Option<&GameIndex>,
    selection: &Selection,
    out: &Path,
    options: UnpackOptions,
    progress: &(dyn Fn(usize, usize) + Sync),
    cancel: &AtomicBool,
) -> Result<UnpackReport> {
    let mut manifest = if out.join(MANIFEST).exists() {
        Manifest::read(out).map_err(|e| {
            Error::InvalidArgument(format!(
                "{}; nothing is written: without the manifest your changed files cannot be told \
                 from the others. Unpack into another folder, or restore {MANIFEST} (deleting it \
                 keeps the files; those that differ from the game are then listed and left alone)",
                crate::project::plain(&e)
            ))
        })?
    } else {
        Manifest {
            format: FORMAT.into(),
            version: VERSION,
            game: game.profile().name.to_owned(),
            files: Vec::new(),
        }
    };
    std::fs::create_dir_all(out).map_err(|e| Error::io(out, e))?;
    let known = Known::new(&manifest);
    let total: usize = selection.iter().map(|(_, list)| list.len()).sum();
    let done = AtomicUsize::new(0);
    let has_models = index.is_some_and(|index| {
        selection.iter().any(|(s, list)| {
            list.iter().any(|&r| {
                index
                    .locate(*s, r)
                    .is_some_and(|id| index.record(id).header.type_id == TYPE_MESH)
            })
        })
    });
    let maps = index
        .filter(|_| options.model_assets && options.views && has_models)
        .map(AssetMaps::new);
    let results: Vec<Result<StreamOutput>> = selection
        .par_iter()
        .map(|(s, resources)| {
            if cancel.load(Ordering::Relaxed) {
                return Ok(StreamOutput {
                    cancelled: true,
                    ..StreamOutput::default()
                });
            }
            let mut writer = StreamWriter::new(
                game,
                workspace,
                index,
                maps.as_ref(),
                &known,
                *s,
                out,
                options,
            )?;
            for &r in resources {
                writer.resource(r);
                progress(done.fetch_add(1, Ordering::Relaxed) + 1, total);
            }
            Ok(writer.output)
        })
        .collect();

    let mut report = UnpackReport::default();
    let mut entries: BTreeMap<String, FileEntry> = manifest
        .files
        .drain(..)
        .map(|e| (e.path.clone(), e))
        .collect();
    let mut failure = None;
    for result in results {
        // The other streams are written: the manifest must tell so.
        let output = match result {
            Ok(output) => output,
            Err(error) => {
                failure.get_or_insert(error);
                continue;
            }
        };
        report.kept.extend(output.kept);
        report.resources += output.resources;
        report.bytes += output.bytes;
        report.failed.extend(output.failed);
        report.cancelled |= output.cancelled;
        for mut entry in output.entries {
            report.files += 1;
            // What was packed from the file before is still the author's.
            entry.packed = entries
                .get(&entry.path)
                .filter(|old| old.keys == entry.keys)
                .and_then(|old| old.packed.clone());
            entries.insert(entry.path.clone(), entry);
        }
    }
    manifest.files = entries.into_values().collect();
    manifest.write(out)?;
    report.kept.sort();
    match failure {
        Some(error) => Err(error),
        None => Ok(report),
    }
}

/// The files earlier exports wrote into the directory.
struct Known {
    /// Path, lower case → the entry.
    files: HashMap<String, FileEntry>,
    /// `<stream>/<type>/<name>` without the extension, lower case → the
    /// resources whose files have that name. A bank's folder of sounds is
    /// its name.
    names: HashMap<String, HashSet<ResourceKey>>,
}

impl Known {
    fn new(manifest: &Manifest) -> Self {
        let mut files = HashMap::new();
        let mut names: HashMap<String, HashSet<ResourceKey>> = HashMap::new();
        for entry in &manifest.files {
            let path = entry.path.to_ascii_lowercase();
            // The files next to a model are named by it.
            let below = entry
                .keys
                .first()
                .filter(|_| entry.kind != FileKind::ModelFile)
                .and_then(|key| Some((path.strip_prefix(&key.stream.to_ascii_lowercase())?, key)));
            if let Some((below, key)) = below {
                let mut parts = below.trim_start_matches('/').splitn(3, '/');
                if let (Some(tag), Some(name)) = (parts.next(), parts.next()) {
                    let stem = match parts.next() {
                        Some(_) => name,
                        None => name.rsplit_once('.').map_or(name, |(stem, _)| stem),
                    };
                    names
                        .entry(format!("{}/{tag}/{stem}", key.stream.to_ascii_lowercase()))
                        .or_default()
                        .insert(key.clone());
                }
            }
            files.insert(path, entry.clone());
        }
        Self { files, names }
    }

    /// Whether the file `<stem>.<ext>` is free for `key`: no other resource
    /// has it, or its name with another extension.
    fn is_free(&self, stem: &str, ext: &str, key: &ResourceKey) -> bool {
        let stem = stem.to_ascii_lowercase();
        let own = |entry: &FileEntry| entry.keys.contains(key);
        self.files.get(&format!("{stem}.{ext}")).is_none_or(own)
            && self.names.get(&stem).is_none_or(|keys| keys.contains(key))
    }
}

#[derive(Default)]
struct StreamOutput {
    entries: Vec<FileEntry>,
    resources: usize,
    bytes: u64,
    failed: Vec<String>,
    kept: Vec<String>,
    cancelled: bool,
}

/// Writes the files of one stream.
struct StreamWriter<'a> {
    game: &'a GameInstance,
    workspace: Option<&'a Workspace>,
    stream: StreamFile,
    stream_index: usize,
    name: String,
    index: Option<&'a GameIndex>,
    assets: Option<IndexAssets<'a>>,
    out: &'a Path,
    options: UnpackOptions,
    known: &'a Known,
    used: HashSet<String>,
    done: HashSet<usize>,
    output: StreamOutput,
}

impl<'a> StreamWriter<'a> {
    #[allow(clippy::too_many_arguments)]
    fn new(
        game: &'a GameInstance,
        workspace: Option<&'a Workspace>,
        index: Option<&'a GameIndex>,
        maps: Option<&'a AssetMaps>,
        known: &'a Known,
        stream_index: usize,
        out: &'a Path,
        options: UnpackOptions,
    ) -> Result<Self> {
        let stream = game.open_stream(stream_index)?;
        let assets = index
            .zip(maps)
            .map(|(index, maps)| IndexAssets::new(game, index, maps).with_edits(workspace));
        Ok(Self {
            game,
            workspace,
            stream,
            stream_index,
            name: game.streams()[stream_index].stream_name(),
            index,
            assets,
            out,
            options,
            known,
            used: HashSet::new(),
            done: HashSet::new(),
            output: StreamOutput::default(),
        })
    }

    /// The data of a resource, with the edits of the workspace.
    fn data(&self, resource: usize) -> Result<Vec<u8>> {
        edited_data(
            self.game,
            self.workspace,
            &self.stream,
            self.stream_index,
            resource,
        )
    }

    fn key(&self, resource: usize) -> ResourceKey {
        ResourceKey::new(&self.name, &self.stream.layout().resources[resource].header)
    }

    /// A path `<stream>/<tag>/<name>.<ext>` for resource `resource` that no
    /// other resource has, neither in this export nor from earlier ones.
    fn path_for(&mut self, resource: usize, ext: &str) -> String {
        let header = self.stream.layout().resources[resource].header;
        let tag = sanitize(&type_tags().display(header.type_id)).unwrap_or_else(|| "type".into());
        let name = self
            .index
            .and_then(|index| index.locate(self.stream_index, resource))
            .and_then(|id| self.index.and_then(|index| index.record(id).name()))
            .and_then(sanitize);
        let id = ids_text(&header.ids);
        let candidates = [
            name.clone().unwrap_or_else(|| id.clone()),
            format!("{}_{id}", name.unwrap_or_default()),
            format!("{resource:05}_{id}"),
        ];
        let key = self.key(resource);
        // The last one is unique in the stream; after the game changed,
        // earlier exports may have given it to another resource.
        let numbered = (2..).map(|n| format!("{resource:05}_{id}_{n}"));
        for base in candidates.into_iter().chain(numbered) {
            let stem = format!("{}/{tag}/{base}", self.name);
            if !self.known.is_free(&stem, ext, &key) {
                continue;
            }
            let path = format!("{stem}.{ext}");
            if self.used.insert(path.to_ascii_lowercase()) {
                return path;
            }
        }
        unreachable!("the numbers do not end")
    }

    /// Whether the file `path` must stay: it is neither what an earlier
    /// export wrote nor what this one would write.
    fn keeps(&self, path: &str, bytes: &[u8]) -> bool {
        if self.options.overwrite {
            return false;
        }
        let full = self.out.join(path);
        let current = match std::fs::read(&full) {
            Ok(current) => current,
            // Nothing there; what cannot be read is told as changed.
            Err(e) => return e.kind() != std::io::ErrorKind::NotFound,
        };
        current != bytes
            && self
                .known
                .files
                .get(&path.to_ascii_lowercase())
                .is_none_or(|entry| entry.sha256 != sha256_hex(&current))
    }

    fn write(
        &mut self,
        path: String,
        kind: FileKind,
        resources: &[usize],
        sources: &[&[u8]],
        bytes: &[u8],
    ) -> Result<()> {
        if self.keeps(&path, bytes) {
            self.output.kept.push(path);
            return Ok(());
        }
        let full = self.out.join(&path);
        if let Some(dir) = full.parent() {
            std::fs::create_dir_all(dir).map_err(|e| Error::io(dir, e))?;
        }
        std::fs::write(&full, bytes).map_err(|e| Error::io(&full, e))?;
        self.output.bytes += bytes.len() as u64;
        self.output.entries.push(FileEntry {
            path,
            kind,
            keys: resources.iter().map(|&r| self.key(r)).collect(),
            sha256: sha256_hex(bytes),
            sources: sources.iter().map(|d| sha256_hex(d)).collect(),
            packed: None,
        });
        Ok(())
    }

    fn resource(&mut self, r: usize) {
        if self.done.contains(&r) {
            return;
        }
        self.output.resources += 1;
        if let Err(error) = self.try_resource(r) {
            let message = format!("{}: {error}", self.key(r));
            self.output.failed.push(message);
        }
    }

    fn try_resource(&mut self, r: usize) -> Result<()> {
        let header = self.stream.layout().resources[r].header;
        let data = self.data(r)?;
        let ext = match header.type_id {
            lua::TYPE_LUA => "luac",
            TYPE_APX => "apx",
            _ => "bin",
        };
        match header.type_id {
            TYPE_TG4H | TYPE_TG4D => {
                if let Some(pair) = texture::pair_of(self.stream.layout(), r) {
                    match self.texture(pair) {
                        Ok(()) => return Ok(()),
                        Err(error) => self
                            .output
                            .failed
                            .push(format!("{}: {error}; written raw", self.key(pair.header))),
                    }
                }
            }
            TYPE_LH2 => match strings_json(&self.name, r, &header.ids, &data) {
                Ok(json) => {
                    let path = self.path_for(r, "json");
                    return self.write(path, FileKind::Strings, &[r], &[&data], &json);
                }
                Err(error) => self
                    .output
                    .failed
                    .push(format!("{}: {error}; written raw", self.key(r))),
            },
            _ => {
                if self.options.views {
                    match self.views(r, header.type_id, &data) {
                        Ok(true) if !self.options.raw => return Ok(()),
                        Ok(_) => {}
                        Err(error) => self.output.failed.push(format!("{}: {error}", self.key(r))),
                    }
                }
            }
        }
        let path = self.path_for(r, ext);
        self.write(path, FileKind::Raw, &[r], &[&data], &data)
    }

    fn texture(&mut self, pair: TexturePair) -> Result<()> {
        let header_data = self.data(pair.header)?;
        let tex = Texture::from_data(&header_data, self.data(pair.data)?)?;
        let use_png = !self.options.dds && tex.header.layer_count() == 1;
        let (kind, ext, bytes) = match use_png.then(|| tex.to_png(0)) {
            Some(Ok(png)) => (FileKind::TexturePng, "png", png),
            _ => (FileKind::TextureDds, "dds", tex.to_dds()?),
        };
        let path = self.path_for(pair.header, ext);
        self.write(
            path,
            kind,
            &[pair.header, pair.data],
            &[&header_data, &tex.data],
            &bytes,
        )?;
        self.done.insert(pair.header);
        // The other resource of the pair counts as unpacked too.
        self.output.resources += 1;
        self.done.insert(pair.data);
        Ok(())
    }

    /// Writes the views of a resource; returns whether it has any.
    fn views(&mut self, r: usize, type_id: u32, data: &[u8]) -> Result<bool> {
        if let Some(json) = logic::to_json(type_id, data) {
            let text = serde_json::to_string_pretty(&json?)
                .map_err(|e| Error::InvalidArgument(e.to_string()))?;
            let path = self.path_for(r, "json");
            self.write(
                path,
                FileKind::View,
                &[r],
                &[data],
                (text + "\n").as_bytes(),
            )?;
            return Ok(true);
        }
        match type_id {
            TYPE_MESH => {
                let volatile = match mesh::volatile_for(self.stream.layout(), r) {
                    Some(v) => self.data(v)?,
                    None => Vec::new(),
                };
                let model = Model::parse(data, &volatile)?;
                let built = match &mut self.assets {
                    Some(assets) => scene::game::model_scene(&model, assets)?,
                    None => scene::game::model_scene(&model, &mut crate::export::gltf::NoAssets)?,
                };
                let format = self.options.model_format;
                let path = self.path_for(r, format.extension());
                let (dir, file) = path.rsplit_once('/').unwrap_or(("", path.as_str()));
                let stem = file
                    .strip_suffix(&format!(".{}", format.extension()))
                    .unwrap_or(file)
                    .to_owned();
                let dir = dir.to_owned();
                let files = scene::write_with_textures(
                    &built,
                    format,
                    &stem,
                    &format!("{stem}_textures/"),
                )?;
                let files: Vec<(String, Vec<u8>)> = files
                    .into_iter()
                    .enumerate()
                    .map(|(k, f)| match k {
                        0 => (path.clone(), f.bytes),
                        _ => (format!("{dir}/{}", f.name), f.bytes),
                    })
                    .collect();
                // A model and the files next to it stay together.
                let kept: Vec<String> = files
                    .iter()
                    .filter(|(rel, bytes)| self.keeps(rel, bytes))
                    .map(|(rel, _)| rel.clone())
                    .collect();
                if !kept.is_empty() {
                    self.output.kept.extend(kept);
                    return Ok(true);
                }
                for (k, (rel, bytes)) in files.into_iter().enumerate() {
                    let kind = if k == 0 {
                        FileKind::Model
                    } else {
                        FileKind::ModelFile
                    };
                    self.used.insert(rel.to_ascii_lowercase());
                    self.write(rel, kind, &[r], &[data], &bytes)?;
                }
                Ok(true)
            }
            rcb::TYPE_RCB => {
                let rig = rcb::Rig::parse(data)?;
                let text = serde_json::to_string_pretty(&rig)
                    .map_err(|e| Error::InvalidArgument(e.to_string()))?;
                let path = self.path_for(r, "json");
                self.write(
                    path,
                    FileKind::View,
                    &[r],
                    &[data],
                    (text + "\n").as_bytes(),
                )?;
                Ok(true)
            }
            audio::TYPE_SBK => {
                let sounds = audio::parse_sbk(data)?;
                let dir = self.path_for(r, "sounds");
                let dir = dir.trim_end_matches(".sounds").to_owned();
                for sound in &sounds {
                    let (ext, bytes) = if self.options.wav {
                        ("wav", sound.sample.to_wav()?)
                    } else {
                        ("snu", audio::to_snu(data, &sound.sample))
                    };
                    let path = format!("{dir}/{:04}.{ext}", sound.index);
                    self.used.insert(path.to_ascii_lowercase());
                    self.write(path, FileKind::View, &[r], &[data], &bytes)?;
                }
                Ok(true)
            }
            _ => Ok(false),
        }
    }
}

/// `ids[3]`, or all four ids joined by dots when they differ.
fn ids_text(ids: &[u32; 4]) -> String {
    if ids.iter().all(|&i| i == ids[0]) {
        format!("{:08x}", ids[0])
    } else {
        ids.map(|i| format!("{i:08x}")).join(".")
    }
}

/// A file name made of a resource name: letters, digits, `.`, `-` and `_`.
fn sanitize(name: &str) -> Option<String> {
    let cleaned: String = name
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.') {
                c
            } else {
                '_'
            }
        })
        .take(96)
        .collect();
    let cleaned = cleaned.trim_matches(['.', '_']).to_owned();
    (!cleaned.is_empty()).then_some(cleaned)
}

/// A string table as the JSON document of `text-export`.
pub(crate) fn strings_json(
    stream: &str,
    resource: usize,
    ids: &[u32; 4],
    data: &[u8],
) -> Result<Vec<u8>> {
    let table = StringTable::parse(data)?;
    let columns = crate::text::json_columns(&table);
    let entries: Vec<Value> = table
        .hashes
        .iter()
        .enumerate()
        .map(|(entry, hash)| {
            let mut object = Map::new();
            object.insert("hash".into(), json!(format!("{hash:08x}")));
            for (lang, column) in columns.iter().enumerate() {
                object.insert(column.clone(), json!(table.strings[lang][entry]));
            }
            Value::Object(object)
        })
        .collect();
    let document = json!({
        "stream": format!("{stream}.str"),
        "resource": resource,
        "id": format!("{:08x}", ids[3]),
        "languages": columns,
        "entries": entries,
    });
    let text = serde_json::to_string_pretty(&document)
        .map_err(|e| Error::InvalidArgument(e.to_string()))?;
    Ok((text + "\n").into_bytes())
}

/// Applies the entries of a JSON document to `table`. Returns the number of
/// changed strings. An entry whose hash the table does not have is an error.
pub(crate) fn apply_strings(table: &mut StringTable, document: &Value) -> Result<usize> {
    crate::text::import_json(table, document)
}

/// As the import of a `text-export` document, and an entry whose hash the
/// table does not have is added to it, with a text in every language column.
/// Returns the numbers of changed strings and of added entries.
pub fn apply_strings_adding(table: &mut StringTable, document: &Value) -> Result<(usize, usize)> {
    crate::text::import_json_with(table, document, true)
}

// ------------------------------------------------------------------- pack

/// Options of [`pack`].
#[derive(Debug, Clone, Default)]
pub struct PackOptions {
    /// Workspace directory; default `<game>/_doctor_toolkit/workspace`.
    pub workspace_dir: Option<PathBuf>,
    /// Only report what would be recorded.
    pub dry_run: bool,
    /// Record files whose resources were also edited in the workspace since:
    /// those edits are replaced (an undo brings them back). Otherwise such a
    /// file is an error, and nothing is recorded.
    pub take_files: bool,
}

/// One changed file and the resources it changes.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PackedFile {
    pub path: String,
    pub keys: Vec<ResourceKey>,
    /// Whether the workspace changed (an edit that gives the original data back
    /// removes a change instead).
    pub recorded: bool,
}

/// What [`pack`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct PackReport {
    pub changed: Vec<PackedFile>,
    pub unchanged: usize,
    /// Changed files whose resources changed in the game since the unpack,
    /// files packed before whose resources were edited in the workspace
    /// since (left alone), and in a dry run the conflicts.
    pub warnings: Vec<String>,
    /// The workspace the edits went to.
    pub workspace: Option<PathBuf>,
}

/// The entries of the manifest whose files changed, or every problem found.
pub fn changed_files(dir: &Path) -> Result<(Manifest, Vec<FileEntry>, usize)> {
    let manifest = Manifest::read(dir)?;
    let mut problems = Vec::new();
    let mut changed = Vec::new();
    let mut unchanged = 0;
    let mut known: HashSet<String> = HashSet::from([MANIFEST.to_owned()]);
    work::stage(work::Stage::Reading, manifest.files.len());
    for entry in &manifest.files {
        work::check()?;
        work::advance();
        known.insert(entry.path.clone());
        let path = dir.join(&entry.path);
        let bytes = match std::fs::read(&path) {
            Ok(bytes) => bytes,
            Err(_) => {
                problems.push(format!(
                    "{}: missing; restore it, removing resources is not supported",
                    entry.path
                ));
                continue;
            }
        };
        if sha256_hex(&bytes) == entry.sha256 {
            unchanged += 1;
        } else if !entry.kind.is_editable() {
            problems.push(format!(
                "{}: changed, but it is a view for reading only; edit the raw `.bin` file \
                 of the resource instead",
                entry.path
            ));
        } else {
            changed.push(entry.clone());
        }
    }
    let mut files = Vec::new();
    collect_files(dir, "", &mut files)?;
    for file in files {
        if !known.contains(&file) {
            problems.push(format!(
                "{file}: not in the manifest; adding new resources is not supported"
            ));
        }
    }
    if !problems.is_empty() {
        problems.sort();
        return Err(Error::InvalidArgument(format!(
            "cannot pack {}:\n  {}",
            dir.display(),
            problems.join("\n  ")
        )));
    }
    Ok((manifest, changed, unchanged))
}

/// Records the files of an unpacked directory that changed since [`unpack`]
/// in the workspace of `game`. Unchanged files are skipped; see the module
/// documentation for what is an error. The manifest remembers what was
/// recorded, so that a later pack tells its own data in the workspace from
/// an edit made there. The caller holds the lock of the workspace.
///
/// Every file is an undoable operation of its own; they are written
/// together. A file that fails keeps those before it; a cancelled pack
/// ([`crate::work`]) records nothing.
pub fn pack(game: &GameInstance, dir: &Path, options: &PackOptions) -> Result<PackReport> {
    let (mut manifest, mut changed, unchanged) = changed_files(dir)?;
    let mut report = PackReport {
        unchanged,
        ..PackReport::default()
    };
    // A changed side file of a model imports its model again.
    let side: Vec<FileEntry> = changed
        .iter()
        .filter(|e| e.kind == FileKind::ModelFile)
        .cloned()
        .collect();
    changed.retain(|e| e.kind != FileKind::ModelFile);
    for entry in side {
        let main = manifest
            .files
            .iter()
            .find(|m| m.kind == FileKind::Model && m.keys == entry.keys)
            .ok_or_else(|| {
                Error::InvalidArgument(format!(
                    "{}: no model file for it in the manifest",
                    entry.path
                ))
            })?;
        if !changed.iter().any(|c| c.path == main.path) {
            changed.push(main.clone());
        }
    }
    // Model files must read before anything is recorded.
    let mut scenes: HashMap<String, scene::Scene> = HashMap::new();
    for entry in changed.iter().filter(|e| e.kind == FileKind::Model) {
        work::check()?;
        let read = scene::read_file(&dir.join(&entry.path))
            .map_err(|e| Error::InvalidArgument(format!("{}: {e}", entry.path)))?;
        scenes.insert(entry.path.clone(), read);
    }
    // An export may hold the resources as edited in the workspace.
    let edits = options
        .workspace_dir
        .clone()
        .unwrap_or_else(|| Workspace::default_dir(game.root()));
    let edits = Workspace::exists(&edits)
        .then(|| Workspace::open_read_only(&edits).ok())
        .flatten();
    // Resolve every file before recording anything.
    let mut plans: Vec<PackPlan> = Vec::new();
    for entry in changed {
        work::check()?;
        let at = |e: Error| Error::InvalidArgument(format!("{}: {e}", entry.path));
        let mut located = Vec::new();
        for (k, key) in entry.keys.iter().enumerate() {
            let stream = game.find_stream(&key.stream).ok_or_else(|| {
                at(Error::InvalidArgument(format!(
                    "stream {} not in the game",
                    key.stream
                )))
            })?;
            let file = game.open_stream(stream).map_err(at)?;
            let resource = key
                .find_in(file.layout())
                .ok_or_else(|| at(Error::InvalidArgument(format!("{key} not in the game"))))?;
            let current = file.resource_data(resource).map_err(at)?;
            let is_source = |data: &[u8]| entry.sources.get(k) == Some(&sha256_hex(data));
            let edited = || edited_data(game, edits.as_ref(), &file, stream, resource).map_err(at);
            if !is_source(&current) && !is_source(&edited()?) {
                report.warnings.push(format!(
                    "{}: {key} changed in the game since it was unpacked",
                    entry.path
                ));
            }
            located.push((stream, resource));
        }
        let bytes = std::fs::read(dir.join(&entry.path)).map_err(|e| Error::io(&entry.path, e))?;
        plans.push((entry, located, bytes));
    }
    // What somebody edited in the workspace after the file was unpacked (or
    // packed last) is replaced only when that is asked for.
    let ws_dir = options
        .workspace_dir
        .clone()
        .unwrap_or_else(|| Workspace::default_dir(game.root()));
    if Workspace::exists(&ws_dir) {
        let ws = Workspace::open_read_only(&ws_dir)?;
        let mut conflicts = Vec::new();
        let mut kept = Vec::new();
        for (entry, _, bytes) in &plans {
            // The file was exported with that edit in it, or packed into it.
            let made = |sha: &String| {
                entry.sources.contains(sha)
                    || entry.packed.as_ref().is_some_and(|p| p.data.contains(sha))
                    || entry.kind == FileKind::Raw && *sha == sha256_hex(bytes)
            };
            let edited: Vec<String> = entry
                .keys
                .iter()
                .filter_map(|key| Some((key, ws.change(key)?)))
                .filter(|(_, change)| !made(&change.payload.sha256))
                .map(|(key, change)| format!("{key} ({})", change.label))
                .collect();
            if edited.is_empty() || options.take_files {
                continue;
            }
            let edited = edited.join(", ");
            let same = match &entry.packed {
                Some(packed) => packed.file == packed_digest(dir, &manifest, entry)?,
                None => false,
            };
            if same {
                report.warnings.push(format!(
                    "{}: not changed since it was packed, but {edited} was edited in the \
                     workspace; the edit stays",
                    entry.path
                ));
                kept.push(entry.path.clone());
            } else {
                conflicts.push(format!(
                    "{}: conflict: the file changed, and {edited} was edited in the workspace",
                    entry.path
                ));
            }
        }
        plans.retain(|(entry, _, _)| !kept.contains(&entry.path));
        report.unchanged += kept.len();
        if options.dry_run {
            report.warnings.extend(conflicts);
        } else if !conflicts.is_empty() {
            return Err(Error::InvalidArgument(format!(
                "nothing is packed: {} file(s) and the workspace were both changed:\n  {}\nUnpack \
                 into another folder to compare, undo the edits of the workspace, or let the \
                 files replace them (`pack --take-files`; an undo brings the edits back)",
                conflicts.len(),
                conflicts.join("\n  ")
            )));
        }
    }
    if options.dry_run {
        report.changed = plans
            .into_iter()
            .map(|(entry, _, _)| PackedFile {
                path: entry.path,
                keys: entry.keys,
                recorded: false,
            })
            .collect();
        return Ok(report);
    }
    if plans.is_empty() {
        return Ok(report);
    }
    let mut ws = Workspace::for_game(game, options.workspace_dir.as_deref())?;
    report.workspace = Some(ws.dir().to_owned());
    // Model imports are planned before anything is recorded.
    let mut model_plans: HashMap<String, crate::import::model::ImportPlan> = HashMap::new();
    if !scenes.is_empty() {
        let (index, _) = game.build_index(|_| {});
        let mut assets = crate::game::GameAssets::new(std::sync::Arc::new(game.clone()), &index);
        for (entry, located, _) in &plans {
            let Some(model) = scenes.get(&entry.path) else {
                continue;
            };
            work::check()?;
            work::item(&entry.path);
            let (stream, first) = located[0];
            let plan = crate::import::model::plan(
                game,
                &ws,
                &index,
                &mut assets,
                stream,
                first,
                model,
                &crate::import::model::ImportOptions::default(),
            )
            .map_err(|e| Error::InvalidArgument(format!("{}: {e}", entry.path)))?;
            model_plans.insert(entry.path.clone(), plan);
        }
    }
    work::stage(work::Stage::Building, plans.len());
    ws.begin_batch()?;
    let result = plans.into_iter().try_for_each(|plan| {
        work::check()?;
        work::advance();
        work::item(&plan.0.path);
        record(game, &mut ws, &model_plans, plan, &mut report)
    });
    // Given up: as if it was not begun.
    if let Err(error) = work::no_return() {
        ws.cancel_batch();
        return Err(error);
    }
    ws.end_batch()?;
    // Also after an error: the files before it are recorded.
    for file in &report.changed {
        let digest = manifest
            .files
            .iter()
            .find(|e| e.path == file.path)
            .map(|e| packed_digest(dir, &manifest, e));
        let entry = manifest.files.iter_mut().find(|e| e.path == file.path);
        if let (Some(entry), Some(digest)) = (entry, digest) {
            let packed = entry.packed.get_or_insert_default();
            packed.file = digest?;
            for change in entry.keys.iter().filter_map(|key| ws.change(key)) {
                let sha = &change.payload.sha256;
                packed.data.retain(|old| old != sha);
                packed.data.push(sha.clone());
            }
            let old = packed.data.len().saturating_sub(PACKED_KEPT);
            packed.data.drain(..old);
        }
    }
    if let Err(error) = manifest.write(dir) {
        report.warnings.push(format!(
            "the manifest cannot be written, a later pack will take what this one recorded for an \
             edit of the workspace: {error}"
        ));
    }
    result?;
    Ok(report)
}

/// How many hashes [`Packed::data`] keeps.
const PACKED_KEPT: usize = 32;

/// SHA-256 over the file of `entry`, and of a model over the files next to
/// it too.
fn packed_digest(dir: &Path, manifest: &Manifest, entry: &FileEntry) -> Result<String> {
    let sha = |path: &str| -> Result<String> {
        let full = dir.join(path);
        let bytes = std::fs::read(&full).map_err(|e| Error::io(&full, e))?;
        Ok(sha256_hex(&bytes))
    };
    let main = sha(&entry.path)?;
    if entry.kind != FileKind::Model {
        return Ok(main);
    }
    let mut text = main;
    for side in &manifest.files {
        if side.kind == FileKind::ModelFile && side.keys == entry.keys {
            text += &format!("\n{} {}", side.path, sha(&side.path)?);
        }
    }
    Ok(sha256_hex(text.as_bytes()))
}

/// A changed file of [`pack`]: its entry, the resources (stream, position)
/// and its bytes.
type PackPlan = (FileEntry, Vec<(usize, usize)>, Vec<u8>);

/// Records one changed file in the workspace.
fn record(
    game: &GameInstance,
    ws: &mut Workspace,
    model_plans: &HashMap<String, crate::import::model::ImportPlan>,
    (entry, located, bytes): PackPlan,
    report: &mut PackReport,
) -> Result<()> {
    let at = |e: Error| Error::InvalidArgument(format!("{}: {e}", entry.path));
    let (stream, first) = located[0];
    let before = ws.head();
    match entry.kind {
        FileKind::TexturePng | FileKind::TextureDds => {
            let &[(_, header), (_, data)] = located.as_slice() else {
                return Err(at(Error::InvalidArgument(
                    "a texture needs two resources".into(),
                )));
            };
            let pair = TexturePair { header, data };
            let is_png = entry.kind == FileKind::TexturePng;
            ws.import_texture(game, stream, pair, &bytes, is_png)
                .map_err(at)?;
        }
        FileKind::Strings => {
            let document: Value = serde_json::from_slice(&bytes)
                .map_err(|e| at(Error::InvalidArgument(format!("not valid JSON: {e}"))))?;
            let key = &entry.keys[0];
            let data = match ws.data(key)? {
                Some(data) => data,
                None => game.open_stream(stream)?.resource_data(first)?,
            };
            let mut table = StringTable::parse(&data)?;
            apply_strings(&mut table, &document).map_err(at)?;
            ws.set_string_table(game, stream, first, &table)
                .map_err(at)?;
        }
        FileKind::Raw => {
            let label = format!("Pack {}", entry.path);
            ws.set_resources(
                game,
                &label,
                stream,
                &[ResourceEdit {
                    index: first,
                    data: bytes,
                    storage: StorageChoice::Keep,
                }],
            )
            .map_err(at)?;
        }
        FileKind::Model => {
            let plan = &model_plans[&entry.path];
            for warning in &plan.summary.warnings {
                report.warnings.push(format!("{}: {warning}", entry.path));
            }
            plan.commit(ws, game).map_err(at)?;
        }
        FileKind::View | FileKind::ModelFile => {
            unreachable!("views are rejected by changed_files, side files resolved above")
        }
    }
    report.changed.push(PackedFile {
        path: entry.path,
        keys: entry.keys,
        recorded: ws.head() != before,
    });
    Ok(())
}

/// Relative paths of every file below `dir`, with forward slashes.
fn collect_files(dir: &Path, rel: &str, out: &mut Vec<String>) -> Result<()> {
    for entry in std::fs::read_dir(dir).map_err(|e| Error::io(dir, e))? {
        let entry = entry.map_err(|e| Error::io(dir, e))?;
        let name = entry.file_name().to_string_lossy().into_owned();
        // Hidden files and editor backups are not resources.
        if name.starts_with('.') || name.ends_with('~') {
            continue;
        }
        let rel_path = if rel.is_empty() {
            name
        } else {
            format!("{rel}/{name}")
        };
        if entry.path().is_dir() {
            collect_files(&entry.path(), &rel_path, out)?;
        } else {
            out.push(rel_path);
        }
    }
    Ok(())
}

/// The data of resource `resource` of the open `stream`, with the edits of
/// `workspace`.
fn edited_data(
    game: &GameInstance,
    workspace: Option<&Workspace>,
    stream: &StreamFile,
    stream_index: usize,
    resource: usize,
) -> Result<Vec<u8>> {
    let Some(ws) = workspace else {
        return stream.resource_data(resource);
    };
    let name = game.streams()[stream_index].stream_name();
    // The file of a stream the workspace wrote may hold a change that was
    // removed since.
    if ws.wrote_stream(&name) {
        return ws.current_data(game, stream_index, resource);
    }
    let header = &stream.layout().resources[resource].header;
    match ws.data(&ResourceKey::new(&name, header))? {
        Some(data) => Ok(data),
        None => stream.resource_data(resource),
    }
}

// ----------------------------------------------------------- model assets

/// Where the materials, textures and rigs of the game are, for glTF export.
pub struct AssetMaps {
    textures: HashMap<u32, RecordId>,
    materials: HashMap<u32, RecordId>,
    /// Bone table of a model → the rig its skeleton reference resolves to.
    rigs: HashMap<Box<[(u32, u32)]>, RecordId>,
}

impl AssetMaps {
    pub fn new(index: &GameIndex) -> Self {
        let mut maps = Self {
            textures: HashMap::new(),
            materials: HashMap::new(),
            rigs: HashMap::new(),
        };
        for r in index.ids() {
            let record = index.record(r);
            if record.header.type_id == TYPE_TG4H {
                maps.textures.entry(record.header.ids[3]).or_insert(r);
            }
            for anchor in &record.anchors {
                if let Anchor::Material(h) = anchor {
                    maps.materials.entry(*h).or_insert(r);
                }
            }
            for (reference, targets) in index.uses(r) {
                if let (Target::Bones(bones), Some(&rig)) = (&reference.target, targets.first()) {
                    maps.rigs.entry(bones.clone()).or_insert(rig);
                }
            }
        }
        maps
    }
}

/// Materials, textures and skeletons for glTF export, found through the index.
pub struct IndexAssets<'a> {
    game: &'a GameInstance,
    workspace: Option<&'a Workspace>,
    index: &'a GameIndex,
    maps: &'a AssetMaps,
    open: HashMap<usize, StreamFile>,
}

/// Streams kept open by [`IndexAssets`]; all are closed beyond this.
const OPEN_STREAMS: usize = 32;

impl<'a> IndexAssets<'a> {
    pub fn new(game: &'a GameInstance, index: &'a GameIndex, maps: &'a AssetMaps) -> Self {
        Self {
            game,
            workspace: None,
            index,
            maps,
            open: HashMap::new(),
        }
    }

    /// The assets as they are with the edits of `workspace`.
    pub fn with_edits(mut self, workspace: Option<&'a Workspace>) -> Self {
        self.workspace = workspace;
        self
    }

    /// The data of a record whose stream [`Self::locate`] opened.
    fn data(&self, id: RecordId) -> Option<Vec<u8>> {
        let s = self.index.stream_of(id);
        let r = self.index.record(id).resource as usize;
        edited_data(self.game, self.workspace, self.open.get(&s)?, s, r).ok()
    }

    /// The open stream and resource index of a record.
    fn locate(&mut self, id: RecordId) -> Option<(&StreamFile, usize)> {
        let stream = self.index.stream_of(id);
        if !self.open.contains_key(&stream) {
            if self.open.len() >= OPEN_STREAMS {
                self.open.clear();
            }
            self.open
                .insert(stream, self.game.open_stream(stream).ok()?);
        }
        Some((&self.open[&stream], self.index.record(id).resource as usize))
    }
}

impl AssetSource for IndexAssets<'_> {
    fn material(&mut self, hash: u32) -> Option<Material> {
        let id = *self.maps.materials.get(&hash)?;
        self.locate(id)?;
        Material::parse(&self.data(id)?).ok()
    }

    fn texture(&mut self, hash: u32) -> Option<Texture> {
        let id = *self.maps.textures.get(&hash)?;
        let (stream, r) = self.locate(id)?;
        let pair = texture::pair_of(stream.layout(), r)?;
        let s = self.index.stream_of(id);
        let data = |r| edited_data(self.game, self.workspace, self.open.get(&s)?, s, r).ok();
        Texture::from_data(&data(pair.header)?, data(pair.data)?).ok()
    }

    fn skeleton(&mut self, bones: &[(u32, u32)]) -> Option<Skeleton> {
        let mut rigs = match self.maps.rigs.get(bones) {
            Some(&rig) => vec![rig],
            None => Vec::new(),
        };
        // A bone table no game model has (an imported model binds only the
        // bones it uses): any rig whose skeleton has these bones.
        if rigs.is_empty() {
            let mut all: Vec<RecordId> = self.maps.rigs.values().copied().collect();
            all.sort_unstable();
            all.dedup();
            rigs = all;
        }
        rigs.into_iter().find_map(|rig| {
            self.locate(rig)?;
            let data = self.data(rig)?;
            rcb::Rig::parse(&data).ok()?.skeleton_for(bones).cloned()
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn names_are_sanitized() {
        assert_eq!(sanitize("Car Body/LOD1").as_deref(), Some("Car_Body_LOD1"));
        assert_eq!(sanitize("..").as_deref(), None);
        assert_eq!(sanitize("").as_deref(), None);
        assert_eq!(ids_text(&[1; 4]), "00000001");
        assert_eq!(
            ids_text(&[0, 1, 2, 3]),
            "00000000.00000001.00000002.00000003"
        );
    }

    #[test]
    fn string_documents_round_trip() {
        let table = StringTable {
            version: 1,
            flags: 0x4000,
            languages: vec![],
            hashes: vec![1, 2],
            strings: vec![vec!["one".into(), "two".into()]],
        };
        let json = strings_json("gf2/text/x", 0, &[2; 4], &table.to_bytes().unwrap()).unwrap();
        let mut document: Value = serde_json::from_slice(&json).unwrap();
        let mut copy = table.clone();
        assert_eq!(apply_strings(&mut copy, &document).unwrap(), 0);
        document["entries"][1]["text"] = json!("deux");
        assert_eq!(apply_strings(&mut copy, &document).unwrap(), 1);
        assert_eq!(copy.strings[0][1], "deux");
        document["entries"][1]["hash"] = json!("00000009");
        assert!(apply_strings(&mut copy, &document).is_err());
        // The same document adds the entry when adding is asked for.
        let before = copy.clone();
        assert_eq!(apply_strings_adding(&mut copy, &document).unwrap(), (0, 1));
        assert_eq!(copy.hashes, [1, 2, 9]);
        assert_eq!(copy.texts(9).unwrap(), ["deux"]);
        assert_eq!(copy.texts(2).unwrap(), ["deux"]);
        assert_eq!(apply_strings_adding(&mut copy, &document).unwrap(), (0, 0));
        // A new entry needs a text in every column.
        document["entries"][1] = json!({ "hash": "0000000a" });
        let mut copy = before.clone();
        assert!(apply_strings_adding(&mut copy, &document).is_err());
        assert_eq!(copy, before);
    }
}
