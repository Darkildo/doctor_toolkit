//! `Project`: a mod as a folder of source files, built into the workspace
//! when they change (`docs/project.md`).

use std::path::PathBuf;
use std::sync::Arc;
use std::sync::atomic::AtomicBool;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::navigation::unpack;
use doctor_toolkit::project::{self as lib, BuildOptions, CreateOptions, config::BuildSettings};
use doctor_toolkit::workspace::Workspace;
use pyo3::prelude::*;
use pyo3::types::PyDict;

use crate::error::{ResultExt, invalid};
use crate::game::Game;
use crate::navigation::Index;
use crate::util;

/// A project: `project.toml`, source files by stream under `src/`, common
/// ones under `shared/`, the author's object patches under `patches/`.
///
/// `Project(path)` opens one; `Project.create(game, path, ...)` makes one.
/// Builds go into the workspace of `project.toml` (default: the game's).
#[pyclass(module = "doctor_toolkit")]
pub struct Project {
    project: lib::Project,
    game: Arc<GameInstance>,
    workspace_dir: Option<PathBuf>,
}

impl Project {
    fn workspace(&self, py: Python<'_>) -> PyResult<Workspace> {
        let (game, dir, project) = (&self.game, &self.workspace_dir, &self.project);
        py.detach(|| match dir {
            Some(dir) => Workspace::for_game(game, Some(dir)),
            None => project.workspace(game),
        })
        .py()
    }
}

#[pymethods]
impl Project {
    /// Opens the project in `path`. `game` overrides the game of
    /// `project.toml`, `workspace_dir` its workspace.
    #[new]
    #[pyo3(signature = (path, game = None, workspace_dir = None))]
    fn new(
        py: Python<'_>,
        path: PathBuf,
        game: Option<PyRef<'_, Game>>,
        workspace_dir: Option<PathBuf>,
    ) -> PyResult<Self> {
        let project = py.detach(|| lib::Project::open(&path)).py()?;
        let game = match game {
            Some(game) => game.game.clone(),
            None => Arc::new(py.detach(|| project.game(None)).py()?),
        };
        Ok(Self {
            project,
            game,
            workspace_dir,
        })
    }

    /// Makes a project in `path` (new or empty) from the resources of
    /// `streams` (all when `None`) of types `types`, or with
    /// `from_workspace` from what the workspace changes: the resources it
    /// replaces and adds, the streams it creates. Streams come with what
    /// the workspace adds to them. `index` names the files and gives models
    /// their materials and textures.
    ///
    /// With `empty` nothing is exported: the project gets a workspace of
    /// its own (`<path>/workspace`) and is filled by editing — the document
    /// of the editor; `sources()` writes its edits as files later.
    #[staticmethod]
    #[pyo3(signature = (game, path, *, name = None, id = None, author = "", streams = None, types = None, from_workspace = false, workspace_dir = None, index = None, dds = false, model_format = "glb", shared = true, empty = false))]
    #[allow(clippy::too_many_arguments)]
    fn create<'py>(
        py: Python<'py>,
        game: PyRef<'py, Game>,
        path: PathBuf,
        name: Option<String>,
        id: Option<String>,
        author: &str,
        streams: Option<Vec<String>>,
        types: Option<Vec<Bound<'py, PyAny>>>,
        from_workspace: bool,
        workspace_dir: Option<PathBuf>,
        index: Option<PyRef<'py, Index>>,
        dds: bool,
        model_format: &str,
        shared: bool,
        empty: bool,
    ) -> PyResult<Self> {
        let name = name.unwrap_or_else(|| {
            path.file_name()
                .map_or_else(|| "Project".into(), |n| n.to_string_lossy().into_owned())
        });
        if empty {
            if streams.is_some() || types.is_some() || from_workspace || workspace_dir.is_some() {
                return Err(invalid(
                    "an empty project takes no streams, types or workspace: it has its own \
                     workspace and is filled by editing",
                ));
            }
            let instance = game.game.clone();
            let new = lib::NewDocument {
                name,
                id,
                author: author.to_owned(),
            };
            let project = py
                .detach(|| lib::create_document(&instance, &path, &new))
                .py()?;
            return Ok(Self {
                project,
                game: instance,
                workspace_dir: None,
            });
        }
        let types = types
            .unwrap_or_default()
            .iter()
            .map(util::resolve_type)
            .collect::<PyResult<Vec<_>>>()?;
        let streams = streams.unwrap_or_default();
        let instance = game.game.clone();
        let ws = py
            .detach(|| Workspace::for_game(&instance, workspace_dir.as_deref()))
            .py()?;
        let mut selection = if from_workspace {
            py.detach(|| lib::workspace_selection(&instance, &ws))
                .py()?
        } else {
            py.detach(|| unpack::select(&instance, &streams, &types))
                .py()?
        };
        if from_workspace && !types.is_empty() {
            for (s, list) in &mut selection {
                let file = instance.open_stream(*s).py()?;
                list.retain(|&r| types.contains(&file.layout().resources[r].header.type_id));
            }
            selection.retain(|(_, l)| !l.is_empty());
        }
        // What the workspace adds: all of it with its new streams, or what
        // it adds to the chosen streams.
        let mut additions = lib::workspace_additions(&ws);
        if !from_workspace {
            let chosen: Vec<String> = selection
                .iter()
                .map(|(s, _)| instance.streams()[*s].stream_name())
                .collect();
            additions.resources.retain(|k| chosen.contains(&k.stream));
            additions.streams.clear();
            additions.removed.retain(|k| chosen.contains(&k.stream));
        }
        if !types.is_empty() {
            additions.resources.retain(|k| types.contains(&k.type_id));
            additions.removed.retain(|k| types.contains(&k.type_id));
        }
        if selection.is_empty() && additions.is_empty() {
            return Err(invalid("nothing to put into the project"));
        }
        let options = CreateOptions {
            name,
            id,
            author: author.to_owned(),
            selection,
            settings: BuildSettings {
                workspace: workspace_dir.clone(),
                textures: if dds { "dds" } else { "png" }.into(),
                models: model_format.to_owned(),
                shared,
                deltas: true,
                script_texts: false,
            },
        };
        let idx = index.as_ref().map(|i| i.game_index());
        let cancel = AtomicBool::new(false);
        let (project, _) = py
            .detach(|| {
                lib::create_with(
                    &instance,
                    &ws,
                    idx,
                    &path,
                    &options,
                    &additions,
                    &|_, _| {},
                    &cancel,
                )
            })
            .py()?;
        Ok(Self {
            project,
            game: instance,
            workspace_dir,
        })
    }

    /// The project folder.
    #[getter]
    fn root(&self) -> PathBuf {
        self.project.root().to_owned()
    }

    /// The name of the project, as `project.toml` has it.
    #[getter]
    fn name(&self) -> String {
        self.project.config.project.name.clone()
    }

    /// The mod id.
    #[getter]
    fn id(&self) -> String {
        self.project.config.project.id.clone()
    }

    /// Every entry: dicts `id` (main file from the root), `kind`, `type`,
    /// `name`, `ids`, `files`, `keys`.
    fn entries<'py>(&self, py: Python<'py>) -> PyResult<Vec<Bound<'py, PyDict>>> {
        self.project
            .entries()
            .map(|(id, e, dir)| {
                let d = PyDict::new(py);
                d.set_item("id", id)?;
                d.set_item("kind", e.kind.label())?;
                d.set_item("type", &e.type_tag)?;
                d.set_item("name", &e.name)?;
                d.set_item("ids", &e.ids)?;
                d.set_item(
                    "files",
                    e.files
                        .iter()
                        .map(|f| format!("{dir}/{f}"))
                        .collect::<Vec<_>>(),
                )?;
                d.set_item(
                    "keys",
                    e.keys.iter().map(ToString::to_string).collect::<Vec<_>>(),
                )?;
                Ok(d)
            })
            .collect()
    }

    /// The state of each entry against the last build and the workspace:
    /// dicts `id`, `state` (`unchanged`, `built`, `modified`, `out of
    /// sync`, `conflict`, `missing`, `view changed`, `removed`, `not built`), `kind`,
    /// `type`, `name`, `patch`.
    fn status<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyDict>> {
        let ws = self.workspace(py)?;
        let project = &self.project;
        let status = py.detach(|| project.status(&ws)).py()?;
        let entries = status
            .entries
            .iter()
            .map(|e| {
                let d = PyDict::new(py);
                d.set_item("id", &e.id)?;
                d.set_item("state", e.state.label())?;
                d.set_item("kind", e.kind.label())?;
                d.set_item("type", &e.type_tag)?;
                d.set_item("name", &e.name)?;
                d.set_item("patch", &e.patch)?;
                Ok(d)
            })
            .collect::<PyResult<Vec<_>>>()?;
        let dict = PyDict::new(py);
        dict.set_item("entries", entries)?;
        dict.set_item("unknown_files", &status.unknown_files)?;
        // Streams the project creates (name, whether the workspace has
        // them as described) and streams whose folder is gone.
        dict.set_item(
            "new_streams",
            status
                .new_streams
                .iter()
                .map(|s| (s.stream.clone(), s.built))
                .collect::<Vec<_>>(),
        )?;
        dict.set_item(
            "removed_streams",
            status
                .removed_streams
                .iter()
                .map(|(_, s)| s.clone())
                .collect::<Vec<_>>(),
        )?;
        // Resources of the game taken out of their streams (key, state).
        dict.set_item(
            "removals",
            status
                .removals
                .iter()
                .map(|r| (r.key.to_string(), r.state.label()))
                .collect::<Vec<_>>(),
        )?;
        dict.set_item("warnings", &status.warnings)?;
        dict.set_item("to_build", status.to_build())?;
        Ok(dict)
    }

    /// Builds the changed entries (all with `force`; those starting with
    /// `only`) into the workspace as one operation. Returns `built` (dicts
    /// `id`, `changed`, `notes`), `up_to_date`, `errors`, `conflicts`,
    /// `warnings`, `seq`. An entry changed both in its file and in the
    /// workspace is a conflict and is not built, unless `take_files`.
    /// An entry of a resource the project adds whose file was removed is
    /// taken out of its manifest; the project is read again after a build.
    #[pyo3(signature = (*, only = None, force = false, dry_run = false, take_files = false))]
    fn build<'py>(
        &mut self,
        py: Python<'py>,
        only: Option<Vec<String>>,
        force: bool,
        dry_run: bool,
        take_files: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        let mut ws = self.workspace(py)?;
        let _lock = match dry_run {
            true => None,
            false => Some(crate::workspace::lock_open(&mut ws).py()?),
        };
        let options = BuildOptions {
            dry_run,
            force,
            only: only.unwrap_or_default(),
            take_files,
            verify: false,
        };
        let (project, game) = (&self.project, &self.game);
        let report = py.detach(|| project.build(game, &mut ws, &options)).py()?;
        if !dry_run {
            let root = self.project.root().to_owned();
            self.project = py.detach(|| lib::Project::open(root)).py()?;
        }
        let built = report
            .built
            .iter()
            .map(|b| {
                let d = PyDict::new(py);
                d.set_item("id", &b.id)?;
                d.set_item(
                    "changed",
                    b.changed
                        .iter()
                        .map(ToString::to_string)
                        .collect::<Vec<_>>(),
                )?;
                d.set_item("notes", &b.notes)?;
                Ok(d)
            })
            .collect::<PyResult<Vec<_>>>()?;
        let dict = PyDict::new(py);
        dict.set_item("built", built)?;
        dict.set_item("up_to_date", report.up_to_date)?;
        dict.set_item("errors", &report.errors)?;
        dict.set_item("conflicts", &report.conflicts)?;
        dict.set_item("warnings", &report.warnings)?;
        dict.set_item("seq", report.seq)?;
        Ok(dict)
    }

    /// Writes the workspace's version of out-of-sync entries (whose id
    /// starts with one of `only`, or all) into their files. Returns their ids.
    /// An entry that cannot be written, or whose file was changed too, is an
    /// error and nothing is written; with `take_workspace` the workspace's
    /// version replaces changed files.
    #[pyo3(signature = (only = None, take_workspace = false))]
    fn pull(
        &mut self,
        py: Python<'_>,
        only: Option<Vec<String>>,
        take_workspace: bool,
    ) -> PyResult<Vec<String>> {
        let ws = self.workspace(py)?;
        let only = only.unwrap_or_default();
        let (project, game) = (&mut self.project, &self.game);
        let options = lib::PullOptions {
            only,
            take_workspace,
        };
        py.detach(|| project.pull_all(game, &ws, &options)).py()
    }

    /// Writes entries (whose id starts with one of `only`, or all) as
    /// documents, or as raw data with `to="raw"`. What they build does not
    /// change. Returns `converted` (pairs of ids: before, now) and `kept`
    /// (`id: why`).
    #[pyo3(signature = (only = None, to = "document"))]
    fn convert<'py>(
        &mut self,
        py: Python<'py>,
        only: Option<Vec<String>>,
        to: &str,
    ) -> PyResult<Bound<'py, PyDict>> {
        let form: lib::SourceForm = to.parse().py()?;
        let only = only.unwrap_or_default();
        let (project, game) = (&mut self.project, &self.game);
        let report = py
            .detach(|| project.convert(Some(game), form, &only))
            .py()?;
        let dict = PyDict::new(py);
        dict.set_item("converted", &report.converted)?;
        dict.set_item("kept", &report.kept)?;
        Ok(dict)
    }

    /// Writes sources for everything the project's own workspace holds:
    /// new entries for the changes that have none yet (resources replaced
    /// and added, the streams the workspace creates), the workspace's
    /// version of out-of-sync entries (models too, with `index`), and
    /// nothing left of what the workspace no longer adds. Returns `added`,
    /// `pulled`, `removed` (entry ids), `streams`, `files`, `bytes`, `notes`.
    #[pyo3(signature = (index = None))]
    fn sources<'py>(
        &mut self,
        py: Python<'py>,
        index: Option<PyRef<'py, Index>>,
    ) -> PyResult<Bound<'py, PyDict>> {
        let ws = self.workspace(py)?;
        let idx = index.as_ref().map(|i| i.game_index());
        let (project, game) = (&mut self.project, &self.game);
        let report = py
            .detach(|| project.export_workspace(game, &ws, idx))
            .py()?;
        let dict = PyDict::new(py);
        dict.set_item("added", &report.added)?;
        dict.set_item("pulled", &report.pulled)?;
        dict.set_item("removed", &report.removed)?;
        dict.set_item("streams", &report.streams)?;
        dict.set_item("files", report.files)?;
        dict.set_item("bytes", report.bytes)?;
        dict.set_item("notes", &report.notes)?;
        Ok(dict)
    }

    /// Writes a mod of the project's changes in the workspace to `out`,
    /// with the mods of the project's base as its dependencies. Returns
    /// `resources`, `added`, `file_size`. Sources that are not built are an
    /// error (the mod would lack them), unless `stale_ok`.
    #[pyo3(signature = (out, preview = None, stale_ok = false))]
    fn build_mod<'py>(
        &self,
        py: Python<'py>,
        out: PathBuf,
        preview: Option<PathBuf>,
        stale_ok: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        let ws = self.workspace(py)?;
        if !stale_ok {
            let project = &self.project;
            let left = py.detach(|| project.unbuilt(&ws)).py()?;
            if !left.is_empty() {
                return Err(invalid(format!(
                    "{} source(s) of the project are not in the workspace, and the mod would \
                     lack them; call `build()` first, or pass `stale_ok=True`:\n{}",
                    left.len(),
                    lib::listed(&left)
                )));
            }
        }
        let preview = match preview {
            Some(path) => Some(
                doctor_toolkit::mods::Preview::from_image(
                    std::fs::read(&path)
                        .map_err(|e| invalid(format!("{}: {e}", path.display())))?,
                )
                .py()?,
            ),
            None => None,
        };
        let (project, game) = (&self.project, &self.game);
        let report = py
            .detach(|| project.build_mod_on(game, &ws, &out, preview.as_ref()))
            .py()?;
        let dict = PyDict::new(py);
        dict.set_item("resources", report.resources)?;
        dict.set_item("added", report.added)?;
        dict.set_item("file_size", report.file_size)?;
        Ok(dict)
    }

    /// Checks whether the project can be released as a mod: its sources
    /// against the workspace, the edits, the manifest, the files and, with
    /// `trial`, an installation into a temporary copy of the game (in `dir`).
    /// The report is that of `Workspace.release_check`.
    #[pyo3(signature = (preview = None, trial = true, dir = None))]
    fn release_check<'py>(
        &self,
        py: Python<'py>,
        preview: Option<Vec<u8>>,
        trial: bool,
        dir: Option<PathBuf>,
    ) -> PyResult<Bound<'py, PyAny>> {
        use doctor_toolkit::release::{self, Params, Source};
        let ws = self.workspace(py)?;
        let preview = preview
            .map(doctor_toolkit::mods::Preview::from_image)
            .transpose()
            .py()?;
        let params = Params {
            preview,
            trial,
            dir,
        };
        let (project, game) = (&self.project, &self.game);
        let report = py
            .detach(|| {
                let source = Source::Project { project, ws: &ws };
                release::check(game, source, &params, &mut crate::mods::silent)
            })
            .py()?;
        util::to_python(py, &report)
    }

    /// The groups of variants of the project's mod and what each variant
    /// changes, as dicts.
    fn variants<'py>(&self, py: Python<'py>) -> PyResult<Bound<'py, PyAny>> {
        util::to_python(py, &self.project.variants_view().py()?)
    }

    /// The mods the project is made on, or `None`: a dict `exclusive`, `mod`
    /// (dicts `id`, `version`, `built_on`, `sha256`).
    #[getter]
    fn base<'py>(&self, py: Python<'py>) -> PyResult<Option<Bound<'py, PyAny>>> {
        let config = lib::config::ProjectConfig::read(self.project.root()).py()?;
        config
            .base
            .as_ref()
            .map(|base| util::to_python(py, base))
            .transpose()
    }

    /// Takes the base from the mods the game holds and writes it into
    /// `project.toml`. Returns the ids of enabled mods that are left out
    /// because they are not written into the game.
    fn record_base(&mut self, py: Python<'_>) -> PyResult<Vec<String>> {
        let (root, game) = (self.project.root().to_owned(), &self.game);
        let (project, left_out) = py
            .detach(|| {
                let recorded = lib::config::ProjectConfig::record_base(&root, game)?;
                doctor_toolkit::Result::Ok((lib::Project::open(&root)?, recorded.not_written))
            })
            .py()?;
        self.project = project;
        Ok(left_out)
    }

    /// How the mods of the game differ from the base, in words; empty when
    /// the game holds it.
    fn check_base(&self, py: Python<'_>) -> PyResult<Vec<String>> {
        let (root, game) = (self.project.root(), &self.game);
        py.detach(|| {
            let differences = lib::config::ProjectConfig::read(root)?.check_base(game)?;
            Ok(differences.iter().map(|d| d.describe()).collect())
        })
        .py()
    }

    /// Brings the mods of the game to the base: switches them, orders them
    /// and writes them into the game. A dict `set` (the set of the mod
    /// manager with the arrangement before, or `None`), `written`,
    /// `warnings`.
    #[pyo3(signature = (force = false, ignore_compatibility = false))]
    fn bring_base<'py>(
        &self,
        py: Python<'py>,
        force: bool,
        ignore_compatibility: bool,
    ) -> PyResult<Bound<'py, PyDict>> {
        use doctor_toolkit::mods::{ModManager, manager::ModApplyOptions};
        let config = lib::config::ProjectConfig::read(self.project.root()).py()?;
        let base = config
            .base
            .as_ref()
            .ok_or_else(|| invalid("the project names no base: `record_base` takes it"))?;
        let (game, name) = (&self.game, &config.project.name);
        let options = ModApplyOptions {
            force,
            ignore_compatibility,
        };
        let brought = py
            .detach(|| {
                let mut mods = ModManager::open(game)?;
                base.bring(game, &mut mods, name, options, &mut |_| {})
            })
            .py()?;
        let dict = PyDict::new(py);
        dict.set_item("set", &brought.set)?;
        dict.set_item("written", &brought.report.written)?;
        dict.set_item("warnings", &brought.report.warnings)?;
        Ok(dict)
    }

    fn __repr__(&self) -> String {
        format!(
            "Project({:?}, {} entries)",
            self.project.root(),
            self.project.entries().count()
        )
    }
}

/// The GUID a project gives the new object `name` in `scope`
/// (`<mod id>:simgroup:<ids>`), as 32 hexadecimal digits.
#[pyfunction]
fn project_object_guid(scope: &str, name: &str) -> String {
    lib::guid::derived(scope, name, |_| false).to_string()
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_class::<Project>()?;
    m.add_function(wrap_pyfunction!(project_object_guid, m)?)?;
    Ok(())
}
