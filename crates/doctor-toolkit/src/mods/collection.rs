//! A set of mods to take to another computer: one file with the mods in
//! their order, each with its version, its checksum and the variants chosen
//! in it, and — when asked for — the mods themselves.
//!
//! ```text
//! my-mods.modset            ZIP
//! ├── set.json              the list
//! └── mods/<id>.zip         the mods, as mod files (optional)
//! ```
//!
//! Setting it up installs the mods of the file and those found in the
//! folders the player names, chooses the variants, and puts the mods into
//! the order of the set; other installed mods are switched off. A mod that
//! is nowhere is named with its version and checksum, and nothing is changed
//! unless the player wants the set without it. The answer about the
//! executable code of a mod is this computer's: it does not travel.

use std::collections::HashMap;
use std::fs::File;
use std::io::{BufReader, Read, Write};
use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};
use zip::read::ZipArchive;
use zip::write::{SimpleFileOptions, ZipWriter};
use zip::{CompressionMethod, DateTime};

use super::manager::{ArrangementChange, InstallReport, SetEntry};
use super::{Choice, MAX_DESCRIPTION, MAX_NAME, ModArchive, ModManager, check_text, validate_id};
use crate::game::GameInstance;
use crate::{Error, Result, work};

/// Name of the list in the file.
pub const LIST_NAME: &str = "set.json";
/// Usual extension of the file.
pub const EXTENSION: &str = "modset";
const FORMAT: &str = "doctor-toolkit-modset";
/// Version of the list.
pub const VERSION: u32 = 1;
const MODS_DIR: &str = "mods";
/// Most mods in one set, and the largest list.
const MAX_MODS: usize = 1000;
const MAX_LIST: u64 = 4 << 20;
/// Largest mod file inside a set.
const MAX_MOD_FILE: u64 = 8 << 30;

/// The list of a set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Collection {
    pub format: String,
    pub version: u32,
    /// Shown to the player.
    pub name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub description: String,
    /// The program that wrote it.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub program: String,
    /// In load order.
    pub mods: Vec<CollectionMod>,
}

/// A mod of a set.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct CollectionMod {
    pub id: String,
    pub name: String,
    pub version: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub author: String,
    /// Home page of the mod: where to look for one that is missing.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub url: Option<String>,
    /// SHA-256 of its `mod.json` ([`super::ModManifest::sha256`]), which
    /// names the checksum of every payload: it tells one build of a version
    /// from another, however the file was packed.
    pub sha256: String,
    #[serde(default = "yes")]
    pub enabled: bool,
    /// The chosen variants.
    #[serde(default, skip_serializing_if = "Choice::is_empty")]
    pub choice: Choice,
    /// The mod inside the file.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub file: Option<String>,
}

fn yes() -> bool {
    true
}

impl CollectionMod {
    /// `Name 1.2 (id), checksum …`: what to look for.
    pub fn describe(&self) -> String {
        let mut text = format!(
            "{} {} ({}), checksum {}",
            self.name, self.version, self.id, self.sha256
        );
        if let Some(url) = &self.url {
            text += &format!(", {url}");
        }
        text
    }
}

impl Collection {
    fn validate(&self) -> Result<()> {
        let bad = |why: String| Err(Error::mod_error(format!("{LIST_NAME}: {why}")));
        if self.format != FORMAT {
            return bad("not a set of mods".into());
        }
        if self.version > VERSION {
            return bad(format!(
                "version {} of a set of mods; this program reads up to {VERSION}: update it",
                self.version
            ));
        }
        check_text("name", &self.name, MAX_NAME, true)?;
        check_text("description", &self.description, MAX_DESCRIPTION, true)?;
        if self.mods.len() > MAX_MODS {
            return bad(format!("more than {MAX_MODS} mods"));
        }
        let mut seen = std::collections::HashSet::new();
        for m in &self.mods {
            validate_id(&m.id)?;
            check_text("name", &m.name, MAX_NAME, true)?;
            check_text("version", &m.version, MAX_NAME, true)?;
            check_text("author", &m.author, MAX_NAME, true)?;
            if !super::is_sha256(&m.sha256) {
                return bad(format!("the checksum of `{}` is not a SHA-256", m.id));
            }
            if !seen.insert(&m.id) {
                return bad(format!("the mod `{}` is listed twice", m.id));
            }
            let web = |url: &String| url.starts_with("http://") || url.starts_with("https://");
            if m.url.as_ref().is_some_and(|url| !web(url)) {
                return bad(format!("the page of `{}` is not a web address", m.id));
            }
            if m.file
                .as_ref()
                .is_some_and(|f| *f != format!("{MODS_DIR}/{}.zip", m.id))
            {
                return bad(format!("the file of `{}` has an unexpected name", m.id));
            }
        }
        Ok(())
    }
}

/// An opened file of a set.
#[derive(Debug)]
pub struct CollectionFile {
    pub collection: Collection,
    path: PathBuf,
}

/// Whether `path` is the file of a set of mods and not a mod.
pub fn is_collection(path: &Path) -> bool {
    File::open(path)
        .ok()
        .and_then(|f| ZipArchive::new(BufReader::new(f)).ok())
        .is_some_and(|zip| zip.index_for_name(LIST_NAME).is_some())
}

fn zip_error(path: &Path, e: &dyn std::fmt::Display) -> Error {
    Error::mod_error(format!("{}: {e}", path.display()))
}

impl CollectionFile {
    pub fn open(path: &Path) -> Result<Self> {
        let mut zip = open_zip(path)?;
        let mut data = Vec::new();
        {
            let entry = zip.by_name(LIST_NAME).map_err(|_| {
                zip_error(path, &format!("no {LIST_NAME}: this is not a set of mods"))
            })?;
            entry
                .take(MAX_LIST + 1)
                .read_to_end(&mut data)
                .map_err(|e| Error::io(path, e))?;
        }
        if data.len() as u64 > MAX_LIST {
            return Err(zip_error(path, &"the list of mods is too large"));
        }
        let collection: Collection = serde_json::from_slice(&data)
            .map_err(|e| zip_error(path, &format!("{LIST_NAME}: {e}")))?;
        collection.validate()?;
        for m in &collection.mods {
            if let Some(file) = &m.file
                && zip.index_for_name(file).is_none()
            {
                return Err(zip_error(path, &format!("{file} is missing")));
            }
        }
        Ok(Self {
            collection,
            path: path.to_owned(),
        })
    }

    /// Writes the mod inside the file to `to`.
    fn unpack(&self, m: &CollectionMod, to: &Path) -> Result<()> {
        let name = m.file.as_deref().expect("a mod inside the file");
        let mut zip = open_zip(&self.path)?;
        let entry = zip.by_name(name).map_err(|e| zip_error(&self.path, &e))?;
        let mut limited = entry.take(MAX_MOD_FILE + 1);
        let mut out = File::create(to).map_err(|e| Error::io(to, e))?;
        let size = std::io::copy(&mut limited, &mut out).map_err(|e| Error::io(to, e))?;
        match size > MAX_MOD_FILE {
            true => Err(zip_error(&self.path, &format!("{name} is too large"))),
            false => Ok(()),
        }
    }
}

fn open_zip(path: &Path) -> Result<ZipArchive<BufReader<File>>> {
    let file = File::open(path).map_err(|e| Error::io(path, e))?;
    let zip = ZipArchive::new(BufReader::new(file))
        .map_err(|e| zip_error(path, &format!("not a valid ZIP file: {e}")))?;
    if zip.len() > MAX_MODS + 1 {
        return Err(zip_error(path, &"too many files for a set of mods"));
    }
    Ok(zip)
}

/// Where a mod of a set comes from on this computer.
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
#[serde(rename_all = "snake_case", tag = "from")]
pub enum Origin {
    /// Installed already, the same build.
    Installed,
    /// Inside the file of the set.
    Inside,
    /// A mod file in one of the folders.
    Found { path: PathBuf },
    /// Nowhere. `installed`: the version that is installed instead.
    Missing {
        #[serde(skip_serializing_if = "Option::is_none")]
        installed: Option<String>,
    },
}

/// What setting up a set would do ([`ModManager::plan_collection`]).
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct CollectionPlan {
    pub name: String,
    pub description: String,
    /// The mods in the order of the set.
    pub mods: Vec<(CollectionMod, Origin)>,
    /// Installed mods that are not in the set and would be switched off.
    pub switched_off: Vec<String>,
}

impl CollectionPlan {
    /// The mods that are nowhere on this computer.
    pub fn missing(&self) -> Vec<(&CollectionMod, Option<&str>)> {
        self.mods
            .iter()
            .filter_map(|(m, origin)| match origin {
                Origin::Missing { installed } => Some((m, installed.as_deref())),
                _ => None,
            })
            .collect()
    }

    /// The missing mods, one per line.
    pub fn missing_lines(&self) -> Vec<String> {
        let line = |(m, installed): (&CollectionMod, Option<&str>)| match installed {
            None => m.describe(),
            Some(version) if version == m.version => format!(
                "{}; another build of this version is installed",
                m.describe()
            ),
            Some(version) => format!("{}; version {version} is installed", m.describe()),
        };
        self.missing().into_iter().map(line).collect()
    }
}

/// How a set is set up.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct CollectionOptions {
    /// Folders to look for mod files in (not below them).
    pub folders: Vec<PathBuf>,
    /// Set it up without the mods that are missing; of one installed in
    /// another version, that version is used.
    pub without_missing: bool,
    /// Refuse a mod whose code is not the one the player agreed to: for a
    /// program that installs without the player, who was not shown it.
    pub agreed_code_only: bool,
}

/// Result of [`ModManager::install_collection`].
#[derive(Debug)]
pub struct CollectionReport {
    pub installed: Vec<InstallReport>,
    /// The mods that were left out ([`CollectionPlan::missing_lines`]).
    pub missing: Vec<String>,
    /// For [`ModManager::undo_arrangement`]; the mods installed for the set
    /// stay installed.
    pub change: ArrangementChange,
}

/// The mod files of `folders` by the checksum of their manifests.
fn files_in(folders: &[PathBuf], wanted: &Collection) -> Result<HashMap<String, PathBuf>> {
    let mut out = HashMap::new();
    for folder in folders {
        for entry in std::fs::read_dir(folder).map_err(|e| Error::io(folder, e))? {
            let path = entry.map_err(|e| Error::io(folder, e))?.path();
            let zip = path
                .extension()
                .is_some_and(|e| e.eq_ignore_ascii_case("zip"));
            if !zip || !path.is_file() {
                continue;
            }
            // A ZIP that is no mod is somebody's file.
            let Ok(archive) = ModArchive::open(&path) else {
                continue;
            };
            let sha = archive.manifest().sha256();
            if wanted.mods.iter().any(|m| m.sha256 == sha) {
                out.entry(sha).or_insert(path);
            }
        }
    }
    Ok(out)
}

impl ModManager {
    /// The list of the installed mods as they are arranged now: the enabled
    /// ones, or with `all` the others too. A damaged mod is left out.
    pub fn collection(&self, name: &str, description: &str, all: bool) -> Collection {
        Collection {
            format: FORMAT.to_owned(),
            version: VERSION,
            name: name.to_owned(),
            description: description.to_owned(),
            program: format!("doctor_toolkit {}", env!("CARGO_PKG_VERSION")),
            mods: self
                .mods()
                .iter()
                .filter(|m| m.problem.is_none() && (all || m.enabled))
                .map(|m| {
                    let package = m.package();
                    CollectionMod {
                        id: m.id.clone(),
                        name: package.name.clone(),
                        version: package.version.clone(),
                        author: package.author.clone(),
                        url: package.url.clone(),
                        sha256: package.sha256(),
                        enabled: m.enabled,
                        choice: m.choice.clone(),
                        file: None,
                    }
                })
                .collect(),
        }
    }

    /// Writes the set `collection`, made by [`Self::collection`], to `out`;
    /// `with_mods` puts the mods into the file. Returns its size.
    pub fn export_collection(
        &self,
        mut collection: Collection,
        with_mods: bool,
        out: &Path,
    ) -> Result<u64> {
        if collection.mods.is_empty() {
            return Err(Error::mod_error("there are no mods to put into the set"));
        }
        let options = SimpleFileOptions::default().last_modified_time(DateTime::default());
        let packed = options.compression_method(CompressionMethod::Deflated);
        // The mods are packed already.
        let stored = options
            .compression_method(CompressionMethod::Stored)
            .large_file(true);
        // Exported one by one next to the file, so that the set is not
        // twice on the disk.
        let parent = out.parent().filter(|p| !p.as_os_str().is_empty());
        let temp = tempfile_in(parent.unwrap_or(Path::new(".")))?;
        if with_mods {
            for m in &mut collection.mods {
                m.file = Some(format!("{MODS_DIR}/{}.zip", m.id));
            }
        }
        collection.validate()?;
        let list = serde_json::to_vec_pretty(&collection)
            .map_err(|e| Error::mod_error(format!("{LIST_NAME}: {e}")))?;
        let mut failure = None;
        work::stage(work::Stage::Building, collection.mods.len());
        let written = crate::atomic::write_with(out, |file| {
            let mut zip = ZipWriter::new(file);
            let to_io = |e: zip::result::ZipError| std::io::Error::other(e.to_string());
            zip.start_file(LIST_NAME, packed).map_err(to_io)?;
            zip.write_all(&list)?;
            for m in &collection.mods {
                let Some(name) = &m.file else { continue };
                work::item(&m.name);
                if let Err(error) = work::check().and_then(|()| self.export(&m.id, &temp.0)) {
                    failure = Some(error);
                    return Err(std::io::Error::other("a mod cannot be exported"));
                }
                zip.start_file(name.as_str(), stored).map_err(to_io)?;
                std::io::copy(&mut File::open(&temp.0)?, &mut zip)?;
                work::advance();
            }
            zip.finish().map_err(to_io)?;
            Ok(())
        });
        if let Some(error) = failure {
            return Err(error);
        }
        written?;
        Ok(std::fs::metadata(out).map_err(|e| Error::io(out, e))?.len())
    }

    /// What setting up the set in `file` would do on this computer. Nothing
    /// is changed.
    pub fn plan_collection(
        &self,
        file: &CollectionFile,
        folders: &[PathBuf],
    ) -> Result<CollectionPlan> {
        let list = &file.collection;
        let found = files_in(folders, list)?;
        let mods = list.mods.iter().map(|m| {
            let installed = self.get(&m.id).filter(|i| i.problem.is_none());
            let origin = if installed.is_some_and(|i| i.package().sha256() == m.sha256) {
                Origin::Installed
            } else if m.file.is_some() {
                Origin::Inside
            } else if let Some(path) = found.get(&m.sha256) {
                Origin::Found { path: path.clone() }
            } else {
                Origin::Missing {
                    installed: installed.map(|i| i.manifest.version.clone()),
                }
            };
            (m.clone(), origin)
        });
        let named = |id: &str| list.mods.iter().any(|m| m.id == id);
        Ok(CollectionPlan {
            name: list.name.clone(),
            description: list.description.clone(),
            mods: mods.collect(),
            switched_off: self
                .mods()
                .iter()
                .filter(|m| m.enabled && !named(&m.id))
                .map(|m| m.manifest.name.clone())
                .collect(),
        })
    }

    /// Sets up the set in `file`: installs its mods that are not installed,
    /// chooses the variants and arranges the mods as the set has them
    /// ([`Self::arrange`]). The game is not changed until [`Self::apply`].
    /// With mods missing and without
    /// [`CollectionOptions::without_missing`] nothing is changed and the
    /// error names them.
    pub fn install_collection(
        &mut self,
        game: &GameInstance,
        file: &CollectionFile,
        options: &CollectionOptions,
        progress: &mut dyn FnMut(&str),
    ) -> Result<CollectionReport> {
        let plan = self.plan_collection(file, &options.folders)?;
        let missing = plan.missing_lines();
        if !missing.is_empty() && !options.without_missing {
            return Err(Error::mod_error(format!(
                "{} mod(s) of the set are not on this computer:\n{}\nInstall them, name the \
                 folder their files are in, or set up the set without them",
                missing.len(),
                missing.join("\n")
            )));
        }
        // Every file is looked at before the first mod is installed.
        let temp = tempfile_in(&std::env::temp_dir())?;
        let mut files: Vec<(&CollectionMod, Option<PathBuf>)> = Vec::new();
        for (m, origin) in &plan.mods {
            match origin {
                Origin::Installed | Origin::Missing { .. } => {}
                Origin::Found { path } => files.push((m, Some(path.clone()))),
                Origin::Inside => files.push((m, None)),
            }
        }
        let check = |m: &CollectionMod, path: &Path| -> Result<()> {
            let mut archive = ModArchive::open(path)?;
            if archive.manifest().sha256() != m.sha256 {
                return Err(Error::mod_error(format!(
                    "the file of the mod `{}` is not the one the set names (checksum {})",
                    m.id, m.sha256
                )));
            }
            let code = archive.manifest().native.iter().flat_map(|n| &n.modules);
            let hashes = code.map(|m| m.payload.sha256.as_str());
            if options.agreed_code_only && super::native::replaces_agreed_code(self, &m.id, hashes)?
            {
                return Err(Error::mod_error(format!(
                    "the mod `{}` is installed and the player agreed to its executable code; the \
                     set brings other code, which is for the player to install",
                    m.id
                )));
            }
            archive.manifest().choose(&Choice::new(), &m.choice)?;
            archive.verify()
        };
        work::stage(work::Stage::Checking, files.len());
        for (m, path) in &files {
            work::check()?;
            work::item(&m.name);
            progress(&format!("checking {}", m.name));
            match path {
                Some(path) => check(m, path)?,
                None => {
                    file.unpack(m, &temp.0)?;
                    check(m, &temp.0)?;
                }
            }
            work::advance();
        }
        // Half a set is nothing the player asked for: cancelled here or not
        // at all.
        work::no_return()?;
        let mut installed = Vec::new();
        for (m, path) in &files {
            progress(&format!("installing {}", m.name));
            let path = match path {
                Some(path) => path.as_path(),
                None => {
                    file.unpack(m, &temp.0)?;
                    &temp.0
                }
            };
            // Off until the whole set is there.
            installed.push(self.install_file_with(game, path, false, &m.choice)?);
        }
        let entries: Vec<SetEntry> = plan
            .mods
            .iter()
            .map(|(m, _)| SetEntry {
                id: m.id.clone(),
                enabled: m.enabled,
                choice: (!m.choice.is_empty()).then(|| m.choice.clone()),
            })
            .collect();
        let (_, change) = self.rearranging(|manager| manager.arrange(&entries))?;
        Ok(CollectionReport {
            installed,
            missing,
            change,
        })
    }
}

/// A file that is deleted when it goes out of scope.
struct TempFile(PathBuf);

impl Drop for TempFile {
    fn drop(&mut self) {
        let _ = std::fs::remove_file(&self.0);
    }
}

fn tempfile_in(dir: &Path) -> Result<TempFile> {
    use std::sync::atomic::{AtomicU32, Ordering};
    static NEXT: AtomicU32 = AtomicU32::new(0);
    let number = NEXT.fetch_add(1, Ordering::Relaxed);
    let path = dir.join(format!(".modset-{}-{number}.tmp", std::process::id()));
    File::options()
        .write(true)
        .create_new(true)
        .open(&path)
        .map_err(|e| Error::io(&path, e))?;
    Ok(TempFile(path))
}

#[cfg(test)]
mod tests;
