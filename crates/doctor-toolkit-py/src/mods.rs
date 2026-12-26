//! `ModManager` and `mod_info`: thin wrappers of the library's mod manager.

use std::path::PathBuf;
use std::sync::Arc;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::collection::{CollectionFile, CollectionOptions};
use doctor_toolkit::mods::manager::{Clash, InstallReport, ModApplyOptions};
use doctor_toolkit::mods::native::NativeSpec;
use doctor_toolkit::mods::vpat::{self, VpatPatch};
use doctor_toolkit::mods::{self, Choice, ModArchive, ModInfo, ModManager as LibModManager};
use doctor_toolkit::workspace::ResourceKey;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::error::{ResultExt, to_py};
use crate::params::{ModRelations, structure_or_default};
use crate::util;
use crate::workspace::{Workspace, match_keys, report_dict, state_name, stream_state_name};

/// What the arguments of a method say about a mod being built.
pub struct ModAbout<'a> {
    pub name: &'a str,
    pub id: Option<String>,
    pub version: &'a str,
    pub author: &'a str,
    pub description: &'a str,
    pub url: Option<String>,
    pub deltas: bool,
}

impl ModAbout<'_> {
    /// The description of the mod with its relations and its executable
    /// code, and what its author should hear about the code.
    pub fn info(
        self,
        relations: Option<&Bound<'_, PyAny>>,
        native: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<(ModInfo, Vec<String>)> {
        let relations: ModRelations = structure_or_default(relations, "relations")?;
        let native: NativeSpec = structure_or_default(native, "native")?;
        let (native, notes) = native.read().py()?;
        let mut relations = relations.into_relations();
        relations.native = native;
        let info = ModInfo {
            id: self.id.unwrap_or_else(|| mods::id_from_name(self.name)),
            name: self.name.to_owned(),
            version: self.version.to_owned(),
            author: self.author.to_owned(),
            description: self.description.to_owned(),
            url: self.url,
            relations,
            whole_resources: !self.deltas,
            script_texts: false,
            variants: Vec::new(),
            changes: String::new(),
            saves: String::new(),
        };
        Ok((info, notes))
    }
}

/// A long operation that tells nobody how far it is.
pub fn silent(_: &str) {}

/// The installed mods of a game (`<game>/_doctor_toolkit/mods`), in load
/// order; later mods win. Nothing is written into the game until `apply`.
///
/// Opened by `Game.mods()`.
#[pyclass(module = "doctor_toolkit")]
pub struct ModManager {
    game: Arc<GameInstance>,
    manager: LibModManager,
}

impl ModManager {
    pub fn open(py: Python<'_>, game: Arc<GameInstance>) -> PyResult<Self> {
        let manager = py.detach(|| LibModManager::open(&game)).py()?;
        Ok(Self { game, manager })
    }
}

fn install_dict<'py>(py: Python<'py>, report: &InstallReport) -> PyResult<Bound<'py, PyDict>> {
    let dict = PyDict::new(py);
    dict.set_item("id", &report.id)?;
    dict.set_item("name", &report.name)?;
    dict.set_item("replaced_version", &report.replaced_version)?;
    dict.set_item("resources", report.resources)?;
    dict.set_item("added", report.added)?;
    dict.set_item("new_streams", report.new_streams)?;
    dict.set_item("variants", &report.choice)?;
    dict.set_item("warnings", &report.warnings)?;
    let issues: Vec<String> = report.issues.iter().map(|i| i.describe()).collect();
    dict.set_item("issues", issues)?;
    Ok(dict)
}

#[pymethods]
impl ModManager {
    /// The mod manager directory.
    #[getter]
    fn dir(&self) -> PathBuf {
        self.manager.dir().to_owned()
    }

    /// Installed mods in load order, as dicts: `id`, `name`, `version`,
    /// `author`, `description`, `enabled`, `resources` (replaced and added),
    /// `added`, `new_streams` (names), `source`, `installed` (Unix seconds),
    /// `problem` (why a damaged mod cannot be used, or `None`), `variants`
    /// (the chosen variants: group → ids).
    #[getter]
    fn mods<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDict>>> {
        self.manager
            .mods()
            .iter()
            .map(|m| {
                let dict = PyDict::new(py);
                dict.set_item("id", &m.id)?;
                dict.set_item("name", &m.manifest.name)?;
                dict.set_item("version", &m.manifest.version)?;
                dict.set_item("author", &m.manifest.author)?;
                dict.set_item("description", &m.manifest.description)?;
                dict.set_item("enabled", m.enabled)?;
                dict.set_item("resources", m.manifest.resources.len())?;
                dict.set_item("added", m.manifest.added().count())?;
                let streams: Vec<&str> =
                    m.manifest.streams.iter().map(|s| s.name.as_str()).collect();
                dict.set_item("new_streams", streams)?;
                dict.set_item("source", &m.source)?;
                dict.set_item("installed", m.installed)?;
                dict.set_item("problem", &m.problem)?;
                dict.set_item("variants", util::to_python(py, &m.choice)?)?;
                Ok(dict)
            })
            .collect()
    }

    /// The `mod.json` of an installed mod as a dict.
    fn manifest<'py>(&self, py: Python<'py>, id: &str) -> PyResult<Bound<'py, PyAny>> {
        let m = self.manager.get(id).ok_or_else(|| {
            pyo3::exceptions::PyKeyError::new_err(format!("no mod `{id}` is installed"))
        })?;
        util::to_python(py, &m.manifest)
    }

    /// Installs a mod (`.zip`) or an old toolkit patch (`.vpat`). A mod with
    /// the id of an installed one replaces it. Returns `id`, `name`,
    /// `replaced_version`, `resources`, `warnings`, `issues` (how it fits the
    /// game), `variants` (the chosen ones, in words). `variants` (group →
    /// ids) chooses variants of the mod; groups it does not name keep what
    /// they have, or their defaults.
    #[pyo3(signature = (path, enable = true, variants = None))]
    fn install<'py>(
        &mut self,
        py: Python<'py>,
        path: PathBuf,
        enable: bool,
        variants: Option<Choice>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let game = &self.game;
        let manager = &mut self.manager;
        let choice = variants.unwrap_or_default();
        let report = py
            .detach(|| manager.install_file_with(game, &path, enable, &choice))
            .py()?;
        install_dict(py, &report)
    }

    /// Installs the changes of a workspace (all, or those matching `keys`) as
    /// a mod, enabled and last in the load order. The arguments are those of
    /// `Workspace.build_mod`.
    #[pyo3(signature = (workspace, name, *, id = None, version = "1.0", author = "", description = "", url = None, keys = None, deltas = true, relations = None, native = None))]
    #[allow(clippy::too_many_arguments)]
    fn install_workspace<'py>(
        &mut self,
        py: Python<'py>,
        workspace: PyRef<'_, Workspace>,
        name: &str,
        id: Option<String>,
        version: &str,
        author: &str,
        description: &str,
        url: Option<String>,
        keys: Option<Vec<String>>,
        deltas: bool,
        relations: Option<&Bound<'_, PyAny>>,
        native: Option<&Bound<'_, PyAny>>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let about = ModAbout {
            name,
            id,
            version,
            author,
            description,
            url,
            deltas,
        };
        let (mut info, notes) = about.info(relations, native)?;
        let keys: Option<Vec<ResourceKey>> = match_keys(workspace.inner(), keys)?;
        let game = &self.game;
        let manager = &mut self.manager;
        let ws = workspace.inner();
        let mut report = py
            .detach(|| {
                let keys = keys.as_deref();
                doctor_toolkit::mods::add_suggested_dependencies(&mut info, game, ws, keys)?;
                manager.install_workspace(game, ws, &info, keys)
            })
            .py()?;
        report.warnings.extend(notes);
        install_dict(py, &report)
    }

    /// Removes a mod; the game keeps its data until `apply`.
    fn uninstall(&mut self, id: &str) -> PyResult<()> {
        self.manager.uninstall(id).py()
    }

    /// Enables or disables a mod.
    #[pyo3(signature = (id, enabled = true))]
    fn enable(&mut self, id: &str, enabled: bool) -> PyResult<()> {
        self.manager.set_enabled(id, enabled).py()
    }

    /// Moves a mod to `position` in the load order (0 is applied first).
    #[pyo3(name = "move")]
    fn move_mod(&mut self, id: &str, position: usize) -> PyResult<()> {
        self.manager.move_mod(id, position).map(|_| ()).py()
    }

    /// Sorts the load order by the mods' rules (dependencies first, then
    /// `load_after`/`load_before`), keeping the present order where they
    /// allow. Returns the ids in the sorted order; `dry_run` only tells it.
    #[pyo3(signature = (dry_run = false))]
    fn sort(&mut self, dry_run: bool) -> PyResult<Vec<String>> {
        self.manager.sort(dry_run).map(|r| r.order).py()
    }

    /// The enabled mods that need mod `id`, directly or through others.
    fn dependents(&self, id: &str) -> Vec<String> {
        self.manager.dependents(id)
    }

    /// Resources more than one mod changes so that one of them loses, as
    /// dicts: `key`, `mods` (load order, the last one wins), `same_data`,
    /// `elements` — empty when the last mod replaces the resource whole;
    /// else the mods merge (deltas) and these are the values both set —,
    /// `removed_by` (those that remove the resource), `settled_by` (the
    /// patch above that settles it, or `None`).
    #[pyo3(signature = (enabled_only = true))]
    fn conflicts<'py>(
        &self,
        py: Python<'py>,
        enabled_only: bool,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let game = &self.game;
        let manager = &self.manager;
        py.detach(|| manager.conflicts(game, enabled_only))
            .py()?
            .into_iter()
            .map(|c| {
                let dict = PyDict::new(py);
                dict.set_item("key", c.key.to_string())?;
                dict.set_item("mods", &c.mods)?;
                dict.set_item("same_data", c.same_data)?;
                dict.set_item("elements", &c.elements)?;
                dict.set_item("removed_by", &c.removed_by)?;
                dict.set_item("settled_by", &c.settled_by)?;
                Ok(dict)
            })
            .collect()
    }

    /// The groups of variants of an installed mod, as dicts: `id`, `name`,
    /// `description`, `pick` (`one`, `any`), `variants` (dicts `id`, `name`,
    /// `description`, `chosen`).
    fn variants<'py>(&self, py: Python<'py>, id: &str) -> PyResult<Bound<'py, PyAny>> {
        let m = self.manager.get(id).ok_or_else(|| {
            pyo3::exceptions::PyKeyError::new_err(format!("no mod `{id}` is installed"))
        })?;
        util::to_python(py, &mods::info::variants_of(m.package(), &m.choice))
    }

    /// Chooses variants of an installed mod: group → ids; the other groups
    /// stay. Returns whether the choice is another one now.
    fn choose(&mut self, py: Python<'_>, id: &str, variants: Choice) -> PyResult<bool> {
        let manager = &mut self.manager;
        py.detach(|| manager.choose(id, &variants)).py()
    }

    /// What installing the mod file would change of the installed version:
    /// a dict (`direction`, `changes`, `new_resources`, `removed_resources`,
    /// `code`, …), or `None` when no mod of its id is installed.
    fn review<'py>(&self, py: Python<'py>, path: PathBuf) -> PyResult<Option<Bound<'py, PyAny>>> {
        let manager = &self.manager;
        let update = py.detach(|| manager.review_update(&path)).py()?;
        update.map(|u| util::to_python(py, &u)).transpose()
    }

    /// Pairs of mods that put their own things into one place of the world,
    /// as dicts: `mods`, `names`, `level`, `zone`, `center`, `size` (metres
    /// along X and Z), `area`, `objects`, `more`.
    #[pyo3(signature = (enabled_only = true))]
    fn places<'py>(&self, py: Python<'py>, enabled_only: bool) -> PyResult<Bound<'py, PyAny>> {
        let (game, manager) = (&self.game, &self.manager);
        let found = py
            .detach(|| manager.place_clashes(game, enabled_only))
            .py()?;
        util::to_python(py, &found)
    }

    /// Writes the mods as they are arranged now — order, versions, checksums
    /// and chosen variants, and with `with_mods` the mods themselves — as one
    /// file. Returns its size.
    #[pyo3(signature = (out, name = "Mods", description = "", with_mods = false, all = false))]
    fn export_set(
        &self,
        py: Python<'_>,
        out: PathBuf,
        name: &str,
        description: &str,
        with_mods: bool,
        all: bool,
    ) -> PyResult<u64> {
        let manager = &self.manager;
        py.detach(|| {
            let set = manager.collection(name, description, all);
            manager.export_collection(set, with_mods, &out)
        })
        .py()
    }

    /// Sets up the file of a set: installs its mods, from the file and from
    /// `folders`, chooses their variants and puts them into its order.
    /// Returns `installed` (as `install` gives) and `missing`; mods that are
    /// nowhere are an error unless `without_missing`.
    #[pyo3(signature = (path, folders = Vec::new(), without_missing = false))]
    fn import_set<'py>(
        &mut self,
        py: Python<'py>,
        path: PathBuf,
        folders: Vec<PathBuf>,
        without_missing: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        let options = CollectionOptions {
            folders,
            without_missing,
            agreed_code_only: false,
        };
        let (game, manager) = (&self.game, &mut self.manager);
        let report = py
            .detach(|| {
                let file = CollectionFile::open(&path)?;
                manager.install_collection(game, &file, &options, &mut silent)
            })
            .py()?;
        let installed = report.installed.iter().map(|i| install_dict(py, i));
        let dict = PyDict::new(py);
        dict.set_item("installed", installed.collect::<PyResult<Vec<_>>>()?)?;
        dict.set_item("missing", report.missing)?;
        Ok(dict)
    }

    /// What the installed mods `first` and `second` do to the resources both
    /// change, field by field, as dicts: `key`, `by` (`elements`, `values`,
    /// `bytes`, `whole`), `more` (fields not listed), `fields` — dicts of
    /// `field`, `state` (`first`, `second`, `same`, `differ`), `original`,
    /// `first`, `second` (texts or `None`).
    fn compare<'py>(
        &self,
        py: Python<'py>,
        first: &str,
        second: &str,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let (game, manager) = (&self.game, &self.manager);
        let seen = py
            .detach(|| {
                let keys = manager.shared_keys(first, second)?;
                keys.iter()
                    .map(|key| manager.compare(game, key, first, second))
                    .collect::<doctor_toolkit::Result<Vec<_>>>()
            })
            .py()?;
        seen.into_iter()
            .map(|c| {
                let dict = PyDict::new(py);
                dict.set_item("key", c.key.to_string())?;
                dict.set_item("by", format!("{:?}", c.by).to_lowercase())?;
                dict.set_item("more", c.more)?;
                let fields = c
                    .fields
                    .iter()
                    .map(|f| {
                        let field = PyDict::new(py);
                        field.set_item("field", &f.field)?;
                        field.set_item("state", format!("{:?}", f.state).to_lowercase())?;
                        field.set_item("original", &f.original)?;
                        field.set_item("first", &f.first)?;
                        field.set_item("second", &f.second)?;
                        Ok(field)
                    })
                    .collect::<PyResult<Vec<_>>>()?;
                dict.set_item("fields", fields)?;
                Ok(dict)
            })
            .collect()
    }

    /// The places the installed mods `first` and `second` disagree about, as
    /// dicts: `place` (for `take` of `reconcile`), `first`, `second` (what
    /// each gives), `lost_with_it` (changes of one mod that may be lost
    /// where the resource is taken whole).
    fn disputes<'py>(
        &self,
        py: Python<'py>,
        first: &str,
        second: &str,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        let (game, manager) = (&self.game, &self.manager);
        py.detach(|| manager.disputes(game, first, second))
            .py()?
            .places
            .into_iter()
            .map(|d| {
                let dict = PyDict::new(py);
                dict.set_item("place", d.place)?;
                dict.set_item("first", d.first)?;
                dict.set_item("second", d.second)?;
                dict.set_item("lost_with_it", d.lost_with_it)?;
                Ok(dict)
            })
            .collect()
    }

    /// Makes and installs a patch that depends on both mods and gives each
    /// disputed place the side of `take` (place → mod id), else of `prefer`.
    /// Returns the id of the patch and notes about it.
    #[pyo3(signature = (first, second, prefer = None, take = None))]
    fn reconcile(
        &mut self,
        py: Python<'_>,
        first: &str,
        second: &str,
        prefer: Option<String>,
        take: Option<std::collections::BTreeMap<String, String>>,
    ) -> PyResult<(String, Vec<String>)> {
        let choices = doctor_toolkit::mods::reconcile::Choices {
            prefer,
            places: take.unwrap_or_default(),
        };
        let game = &self.game;
        let manager = &mut self.manager;
        let info = manager.patch_info(first, second);
        py.detach(|| manager.install_patch(game, first, second, &choices, &info))
            .py()
            .map(|(done, report)| (report.id, done.notes))
    }

    /// Clashes between mods that add resources, create streams or carry the
    /// same file of the archives, as dicts: `kind` (`stream`,
    /// `stream_hash`, `guid`, `shared_stream`, `file`, `incompatible`), `mods`
    /// (load order), `fatal` (`apply` refuses while such mods are enabled),
    /// `description`.
    #[pyo3(signature = (enabled_only = true))]
    fn clashes<'py>(
        &self,
        py: Python<'py>,
        enabled_only: bool,
    ) -> PyResult<Vec<Bound<'py, PyDict>>> {
        self.manager
            .clashes(enabled_only)
            .into_iter()
            .map(|c| {
                let dict = PyDict::new(py);
                let kind = match c {
                    Clash::Stream { .. } => "stream",
                    Clash::StreamHash { .. } => "stream_hash",
                    Clash::Guid { .. } => "guid",
                    Clash::SharedStream { .. } => "shared_stream",
                    Clash::File { .. } => "file",
                    Clash::Incompatible { .. } => "incompatible",
                };
                dict.set_item("kind", kind)?;
                dict.set_item("mods", c.mods())?;
                dict.set_item("fatal", c.is_fatal())?;
                dict.set_item("description", c.describe())?;
                Ok(dict)
            })
            .collect()
    }

    /// Checks the enabled mods against the game: descriptions of the
    /// resources that are missing or whose original differs, and of added
    /// resources and new streams that do not fit.
    fn check(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        let game = &self.game;
        let manager = &self.manager;
        let issues = py.detach(|| manager.check(game)).py()?;
        Ok(issues.iter().map(|i| i.describe()).collect())
    }

    /// Compares the enabled mods with the game: `changes` (`(key, state)`),
    /// `streams` (`(stream, state, up_to_date)`), `pending_reverts`.
    fn status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let game = &self.game;
        let manager = &self.manager;
        let status = py.detach(|| manager.status(game)).py()?;
        let dict = PyDict::new(py);
        let changes: Vec<(String, &str)> = status
            .changes
            .iter()
            .map(|(k, s)| (k.to_string(), state_name(*s)))
            .collect();
        dict.set_item("changes", changes)?;
        let streams: Vec<(String, &str, bool)> = status
            .streams
            .iter()
            .map(|s| (s.stream.clone(), stream_state_name(s.state), s.up_to_date))
            .collect();
        dict.set_item("streams", streams)?;
        let reverts: Vec<String> = status
            .pending_reverts
            .iter()
            .map(|k| k.to_string())
            .collect();
        dict.set_item("pending_reverts", reverts)?;
        Ok(dict)
    }

    /// Writes the enabled mods into the game. Refused (`ModError`) while the
    /// editor's workspace has changes in the game, when an enabled mod does
    /// not fit the game (unless `ignore_compatibility` for different
    /// originals), and for streams changed by another program (unless `force`)
    /// — the same checks as `doctor-toolkit mods apply`.
    #[pyo3(signature = (force = false, ignore_compatibility = false))]
    fn apply<'py>(
        &mut self,
        py: Python<'py>,
        force: bool,
        ignore_compatibility: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        let game = &self.game;
        let manager = &mut self.manager;
        let options = ModApplyOptions {
            force,
            ignore_compatibility,
        };
        let report = py.detach(|| manager.apply(game, options)).py()?;
        report_dict(py, &report)
    }

    /// Puts back the original of every stream the mod manager has written;
    /// the mods stay installed.
    #[pyo3(signature = (force = false))]
    fn unapply<'py>(&mut self, py: Python<'py>, force: bool) -> PyResult<Bound<'py, PyDict>> {
        let game = &self.game;
        let manager = &mut self.manager;
        let report = py.detach(|| manager.unapply(game, force)).py()?;
        report_dict(py, &report)
    }

    /// Writes an installed mod back into a package file.
    fn export(&self, py: Python<'_>, id: &str, out: PathBuf) -> PyResult<u64> {
        let manager = &self.manager;
        py.detach(|| manager.export(id, &out)).py()
    }

    fn __repr__(&self) -> String {
        format!("ModManager({} mod(s))", self.manager.mods().len())
    }
}

/// What a mod package (`.zip`) or an old toolkit patch (`.vpat`) contains.
/// A package is verified (sizes, entry names, payload hashes); a damaged one
/// raises `ModError`. Returns the `mod.json` as a dict plus `kind` (`mod`)
/// and `warnings`, or for a patch `kind` (`vpat`), `name`, `author`,
/// `version`, `files` (`path`, `stream`, `resources` keys).
#[pyfunction(name = "mod_info")]
fn mod_info_py<'py>(py: Python<'py>, path: PathBuf) -> PyResult<Bound<'py, PyAny>> {
    let head = {
        use std::io::Read;
        let mut head = [0u8; 4];
        let mut file =
            std::fs::File::open(&path).map_err(|e| to_py(doctor_toolkit::Error::io(&path, e)))?;
        let n = file
            .read(&mut head)
            .map_err(|e| to_py(doctor_toolkit::Error::io(&path, e)))?;
        head[..n].to_vec()
    };
    if vpat::is_vpat(&head) {
        let patch = py.detach(|| VpatPatch::open(&path)).py()?;
        let dict = PyDict::new(py);
        dict.set_item("kind", "vpat")?;
        dict.set_item("name", &patch.name)?;
        dict.set_item("author", &patch.author)?;
        dict.set_item("version", patch.version)?;
        dict.set_item("format_version", patch.format_version)?;
        dict.set_item("patch_id", patch.patch_id)?;
        let files = patch
            .files
            .iter()
            .map(|f| {
                let item = PyDict::new(py);
                item.set_item("path", &f.path)?;
                item.set_item("stream", &f.stream)?;
                let keys: Vec<String> = f
                    .resources
                    .iter()
                    .map(|r| {
                        ResourceKey {
                            stream: f.stream.clone(),
                            type_id: r.type_id,
                            ids: r.ids,
                        }
                        .to_string()
                    })
                    .collect();
                item.set_item("resources", keys)?;
                Ok(item)
            })
            .collect::<PyResult<Vec<_>>>()?;
        dict.set_item("files", files)?;
        return Ok(dict.into_any());
    }
    let (manifest, warnings) = py
        .detach(|| {
            let mut archive = ModArchive::open(&path)?;
            archive.verify()?;
            Ok::<_, doctor_toolkit::Error>((
                archive.manifest().clone(),
                archive.warnings().to_vec(),
            ))
        })
        .py()?;
    let value = util::to_python(py, &manifest)?;
    value.set_item("kind", "mod")?;
    value.set_item("warnings", warnings)?;
    Ok(value)
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<ModManager>()?;
    m.add_function(wrap_pyfunction!(mod_info_py, m)?)?;
    Ok(())
}
