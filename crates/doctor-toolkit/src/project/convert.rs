//! Turning entries kept as raw data into documents, and back
//! ([`Project::convert`]): a project made before 1.7 has its materials,
//! collision, effects and cover as raw data, and goes on building them.

use std::collections::{BTreeMap, BTreeSet};

use crate::game::GameInstance;
use crate::resource::doc;
use crate::resource::hkx::collision::CollisionMesh;
use crate::workspace::store::sha256_hex;
use crate::{Error, Result, work};

use super::cache::{self, BuildCache};
use super::paths::Changes;
use super::{Entry, Kind, Project, create, manifest_path, plain};

/// What [`Project::convert`] makes of entries.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum SourceForm {
    /// Text to read and edit.
    Document,
    /// The data of the resource as it is in the stream.
    Raw,
}

impl std::str::FromStr for SourceForm {
    type Err = Error;
    fn from_str(text: &str) -> Result<Self> {
        match text.trim().to_ascii_lowercase().as_str() {
            "document" | "doc" | "json" => Ok(Self::Document),
            "raw" | "bin" => Ok(Self::Raw),
            other => Err(Error::InvalidArgument(format!(
                "`{other}`: entries are converted to `document` or `raw`"
            ))),
        }
    }
}

/// What [`Project::convert`] did.
#[derive(Debug, Clone, Default, PartialEq, Eq, serde::Serialize)]
pub struct ConvertReport {
    /// The converted entries: the id before and the id now.
    pub converted: Vec<(String, String)>,
    /// `id: why` of the entries that stay as they are.
    pub kept: Vec<String>,
}

/// An entry made anew in the other form.
struct Fresh {
    folder: usize,
    at: usize,
    entry: Entry,
    old: String,
    new: String,
    /// Digest of the files before.
    before: String,
}

impl Project {
    /// Writes entries as documents or as raw data. `only` names entries by
    /// the start of their id (path of the main file); without any, all that
    /// can be converted. What an entry builds does not change, nor whether
    /// it is built: a build after the conversion has nothing to do because
    /// of it. All files are put in place together, or none. `game` knows the
    /// textures an edited document names.
    pub fn convert(
        &mut self,
        game: Option<&GameInstance>,
        form: SourceForm,
        only: &[String],
    ) -> Result<ConvertReport> {
        let mut report = ConvertReport::default();
        let mut changes = Changes::default();
        let mut cache = BuildCache::read(&self.root);
        let mut fresh: Vec<Fresh> = Vec::new();
        work::stage(work::Stage::Building, 0);
        let mut files = self.picture_files("", game);
        for (folder, f) in self.folders.iter().enumerate() {
            let mut names: BTreeSet<&str> = f
                .manifest
                .resources
                .iter()
                .flat_map(|e| e.files.iter().map(String::as_str))
                .collect();
            let mut new_names: BTreeSet<String> = BTreeSet::new();
            files.dir.clone_from(&f.dir);
            files.files.clear();
            for (at, entry) in f.manifest.resources.iter().enumerate() {
                let id = format!("{}/{}", f.dir, entry.files[0]);
                let named = only.iter().any(|o| id.starts_with(o.trim_end_matches('/')));
                if !(only.is_empty() || named) {
                    continue;
                }
                let from = match form {
                    SourceForm::Document => Kind::Raw,
                    SourceForm::Raw => Kind::Document,
                };
                let type_id = entry.keys[0].type_id;
                if entry.kind != from
                    || entry.files.len() != 1
                    || !(doc::is_supported(type_id) || create::is_plain_document(type_id))
                {
                    if only.contains(&id) {
                        report.kept.push(format!(
                            "{id}: {} is not converted to {}",
                            entry.kind.label(),
                            match form {
                                SourceForm::Document => "a document",
                                SourceForm::Raw => "raw data",
                            }
                        ));
                    }
                    continue;
                }
                work::check()?;
                work::item(&id);
                match self.convert_entry(&f.dir, entry, &files, &names, &new_names, &mut changes) {
                    Ok((made, before)) => {
                        names.remove(entry.files[0].as_str());
                        new_names.insert(made.files[0].clone());
                        fresh.push(Fresh {
                            folder,
                            at,
                            old: id,
                            new: format!("{}/{}", f.dir, made.files[0]),
                            entry: made,
                            before,
                        });
                    }
                    Err(error) => {
                        let message = plain(&error);
                        report.kept.push(if message.starts_with(&id) {
                            message
                        } else {
                            format!("{id}: {message}")
                        });
                    }
                }
            }
        }
        if fresh.is_empty() {
            return Ok(report);
        }
        let mut folders = self.folders.clone();
        let mut touched: BTreeSet<usize> = BTreeSet::new();
        let mut built: BTreeMap<String, cache::Built> = BTreeMap::new();
        let project = &self.config.project.id;
        for f in &fresh {
            let old = &self.folders[f.folder].manifest.resources[f.at];
            // The record of the last build goes along: the files that were
            // built then are these.
            if let Some(mut record) = cache.entries.remove(&f.old) {
                if record.inputs == f.before {
                    record.inputs = digest_of(&f.entry, &changes, &self.folders[f.folder].dir);
                }
                if cache::matches_params(&record.params, old, false, project) {
                    record.params = cache::params(&f.entry, false, project);
                }
                built.insert(f.new.clone(), record);
            }
            cache.files.remove(&f.old);
            folders[f.folder].manifest.resources[f.at] = f.entry.clone();
            touched.insert(f.folder);
            report.converted.push((f.old.clone(), f.new.clone()));
        }
        cache.entries.extend(built);
        for at in touched {
            let folder = &mut folders[at];
            folder
                .manifest
                .resources
                .sort_by(|a, b| a.files[0].cmp(&b.files[0]));
            folder.manifest.format = folder.manifest.format_needed();
            changes.write(
                manifest_path(&folder.dir),
                folder.manifest.to_text()?.into_bytes(),
            );
        }
        changes.commit(&self.root)?;
        self.folders = folders;
        cache.write(&self.root)?;
        Ok(report)
    }

    /// The entry in the other form and the digest its file had before.
    fn convert_entry(
        &self,
        dir: &str,
        entry: &Entry,
        files: &PictureFiles<'_>,
        names: &BTreeSet<&str>,
        new_names: &BTreeSet<String>,
        changes: &mut Changes,
    ) -> Result<(Entry, String)> {
        let file = &entry.files[0];
        let old = format!("{dir}/{file}");
        let path = self.root.join(&old);
        let bytes = std::fs::read(&path).map_err(|e| Error::io(&path, e))?;
        let type_id = entry.keys[0].type_id;
        let mut made = entry.clone();
        let (ext, new) = if entry.kind == Kind::Raw {
            let text = create::document_text(type_id, &bytes)?;
            made.kind = Kind::Document;
            made.base = doc::needs_base(type_id).then(|| {
                let sha = sha256_hex(&bytes);
                changes.write(cache::base_file(&sha), bytes.clone());
                sha
            });
            ("json", text)
        } else {
            let base = match &entry.base {
                Some(sha) => Some(cache::get_base(&self.root, sha)?),
                None => None,
            };
            let data = create::document_data(type_id, &bytes, base.as_deref(), files)?;
            made.kind = Kind::Raw;
            made.base = None;
            (create::raw_ext(type_id), data)
        };
        let stem = file.rsplit_once('.').map_or(file.as_str(), |(s, _)| s);
        let free = |name: &String| {
            !names.contains(name.as_str())
                && !new_names.contains(name)
                && !self.root.join(dir).join(name).exists()
        };
        let name = (1..1000)
            .map(|n| match n {
                1 => format!("{stem}.{ext}"),
                n => format!("{stem}_{n}.{ext}"),
            })
            .find(free)
            .ok_or_else(|| Error::InvalidArgument("no free file name".into()))?;
        let before = cache::digest(&[(file.as_str(), &sha256_hex(&bytes))], None);
        let after = cache::digest(&[(name.as_str(), &sha256_hex(&new))], None);
        if entry.exported == before {
            made.exported = after;
        }
        changes.remove(old);
        changes.write(format!("{dir}/{name}"), new);
        made.files = vec![name];
        Ok((made, before))
    }

    /// The textures a document in the folder `dir` may name.
    pub(super) fn picture_files<'a>(
        &self,
        dir: &str,
        game: Option<&'a GameInstance>,
    ) -> PictureFiles<'a> {
        let mut files = PictureFiles {
            dir: dir.to_owned(),
            root: self.root.clone(),
            files: Vec::new(),
            pictures: BTreeMap::new(),
            names: BTreeMap::new(),
            game: game.map(doc::GameTextures::new),
        };
        for (id, entry, _) in self.entries().filter(|(_, e, _)| e.kind == Kind::Texture) {
            let hash = entry.keys[0].ids[3];
            files.pictures.insert(id, hash);
            // Only those the project adds: a name of the game may be of
            // several textures.
            if entry.is_added() {
                files.names.insert(entry.name.to_ascii_lowercase(), hash);
            }
        }
        files
    }
}

fn digest_of(entry: &Entry, changes: &Changes, dir: &str) -> String {
    let file = &entry.files[0];
    let bytes = changes
        .contents(&format!("{dir}/{file}"))
        .unwrap_or_default();
    cache::digest(&[(file, &sha256_hex(bytes))], None)
}

/// The textures a document of a project may name: the pictures of the
/// project by path, its textures and those of the game by name.
pub(super) struct PictureFiles<'a> {
    /// The folder of the document.
    pub dir: String,
    /// The files of its entry: the models it may name are among them.
    pub files: Vec<String>,
    root: std::path::PathBuf,
    pictures: BTreeMap<String, u32>,
    names: BTreeMap<String, u32>,
    game: Option<doc::GameTextures<'a>>,
}

impl doc::Files for PictureFiles<'_> {
    fn picture(&self, path: &str) -> Option<u32> {
        let path = path.replace('\\', "/");
        let path = path.trim_start_matches("./");
        self.pictures
            .get(&format!("{}/{path}", self.dir))
            // From the root of the project: a picture of another folder.
            .or_else(|| self.pictures.get(path))
            .copied()
    }

    fn texture(&self, name: &str) -> Result<Option<u32>> {
        match (self.names.get(&name.to_ascii_lowercase()), &self.game) {
            (Some(hash), _) => Ok(Some(*hash)),
            (None, Some(game)) => game.texture(name),
            (None, None) => Ok(None),
        }
    }

    fn model(&self, path: &str) -> Result<CollisionMesh> {
        // Only listed files: a change of one is noticed then.
        if !self.files.iter().any(|f| f == path) {
            return Err(Error::InvalidArgument(format!(
                "{path}: add this file to `files` of the entry in stream.toml (the path is from \
                 the folder of the stream)"
            )));
        }
        doc::read_model(&self.root.join(&self.dir).join(path))
    }
}
