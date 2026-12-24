//! Functions on files outside of a workspace: the installed copies of the
//! game, finished mods before a release, the saves of the player (read only).

use std::path::PathBuf;

use doctor_toolkit::install::{SearchRoots, detect};
use doctor_toolkit::release::{self, Params, Source};
use doctor_toolkit::save::{Chunk, SaveFile, view};
use pyo3::prelude::*;
use serde_json::json;

use crate::error::{ResultExt, invalid};
use crate::game::Game;
use crate::mods::silent;
use crate::util::to_python;

/// The installed copies of the game (Steam, Proton, Wine, Lutris, Heroic,
/// Bottles, the registry of Windows): dicts `path`, `profile`, `found_by`,
/// `launch`.
#[pyfunction]
fn find_games(py: Python<'_>) -> PyResult<Bound<'_, PyAny>> {
    let found = py.detach(|| detect(&SearchRoots::from_env()));
    to_python(py, &found)
}

/// Checks a finished mod file before it is released, as
/// `Workspace.release_check` checks changes. `dir` is where the temporary
/// copy of the game is made for the `trial`.
#[pyfunction]
#[pyo3(signature = (game, path, trial = true, dir = None))]
fn release_check<'py>(
    py: Python<'py>,
    game: &Game,
    path: PathBuf,
    trial: bool,
    dir: Option<PathBuf>,
) -> PyResult<Bound<'py, PyAny>> {
    let game = game.game.clone();
    let params = Params {
        preview: None,
        trial,
        dir,
    };
    let report = py
        .detach(|| release::check(&game, Source::Package(&path), &params, &mut silent))
        .py()?;
    to_python(py, &report)
}

/// Reads a save of the game; nothing is written. A dict with the profile,
/// the city, the time played, the chunks of the file; `chunks` names those to
/// decode (`["*"]`: all), `summary` is a text. A folder gives a list of the
/// saves in it.
#[pyfunction]
#[pyo3(signature = (path, chunks = Vec::new()))]
fn read_save<'py>(
    py: Python<'py>,
    path: PathBuf,
    chunks: Vec<String>,
) -> PyResult<Bound<'py, PyAny>> {
    if path.is_dir() {
        let rows: Vec<_> = view::save_files(&path)
            .py()?
            .iter()
            .filter_map(|file| {
                let save = SaveFile::open(file).ok()?;
                Some(json!({
                    "file": file,
                    "name": save.description,
                    "play_seconds": save.play_seconds,
                    "checksums_ok": save.checksums.ok(),
                }))
            })
            .collect();
        return to_python(py, &rows);
    }
    let save = SaveFile::open(&path).py()?;
    let decoded: Vec<&Chunk> = if chunks.iter().any(|c| c == "*") {
        save.chunks.iter().collect()
    } else {
        chunks
            .iter()
            .map(|name| {
                save.chunk_named(name).ok_or_else(|| {
                    let names: Vec<_> = save.chunks.iter().map(Chunk::name).collect();
                    invalid(format!(
                        "the save has no chunk `{name}`; chunks: {}",
                        names.join(", ")
                    ))
                })
            })
            .collect::<PyResult<_>>()?
    };
    let mut out = view::to_json(&save, &decoded);
    out["summary"] = view::summary(&save).into();
    out["loads_in_game"] = save.checksums.ok().into();
    to_python(py, &out)
}

pub fn register(m: &Bound<'_, PyModule>) -> PyResult<()> {
    m.add_function(wrap_pyfunction!(find_games, m)?)?;
    m.add_function(wrap_pyfunction!(read_save, m)?)?;
    m.add_function(wrap_pyfunction!(release_check, m)?)?;
    Ok(())
}
