//! What interrupted cleanups and imports left beside a library: the library
//! itself when a cleanup had moved it aside, and copies nobody needs.
use doctor_toolkit::asset_db::library::{Remnant, State};

use super::*;

pub(in crate::app::asset_database) struct Leftovers {
    dir: PathBuf,
    found: Vec<Remnant>,
}

/// The library `picked` stands for. A cleanup that was cut short leaves only
/// the previous generation, so that is the folder the user finds and picks.
pub(super) fn meant(picked: PathBuf) -> PathBuf {
    let library = (picked.file_name().and_then(|name| name.to_str()))
        .and_then(|name| name.strip_suffix(".before-gc"))
        .filter(|name| !name.is_empty())
        .map(|name| picked.with_file_name(name));
    match library {
        Some(library) if library.symlink_metadata().is_err() => library,
        _ => picked,
    }
}

fn state(state: &State) -> String {
    match state {
        State::Restorable => tr("library_recovery.restorable").into(),
        State::Disposable => tr("library_recovery.disposable").into(),
        State::Kept(why) => trf("library_recovery.kept", &[("why", why)]),
    }
}

impl Leftovers {
    pub(super) fn read(dir: PathBuf) -> Result<Self> {
        let found = storage::remnants(&dir)?;
        Ok(Self { dir, found })
    }

    /// Whether [`Leftovers::recover`] has something to do.
    fn actionable(&self) -> bool {
        (self.found.iter()).any(|r| !matches!(r.state, State::Kept(_)))
    }

    /// The library again, with what was done to it.
    pub(super) fn recover(dir: PathBuf) -> Result<Reply> {
        let done = storage::recover(&dir)?;
        let count = |state: State| done.iter().filter(|r| r.state == state).count();
        let back = count(State::Restorable) != 0;
        let message = trf(
            match back {
                true => "library_recovery.restored",
                false => "library_recovery.removed",
            },
            &[("count", &count(State::Disposable))],
        );
        Ok(Reply::Listed(List::read(dir)?, Some(message)))
    }

    pub(super) fn ui(&self, ui: &mut egui::Ui) -> Option<Action> {
        ui.strong(tr("library_recovery.title"));
        ui.label(self.dir.display().to_string());
        ui.label(tr("library_recovery.hint"));
        ui.separator();
        for remnant in &self.found {
            ui.monospace(remnant.path.display().to_string());
            ui.label(format!(
                "{} · {}",
                human_size(remnant.bytes),
                state(&remnant.state)
            ));
            ui.add_space(6.0);
        }
        if !self.actionable() {
            ui.weak(tr("library_recovery.manual"));
            return None;
        }
        ui.button(tr("library_recovery.apply"))
            .clicked()
            .then(|| Request::Recover(self.dir.clone()).action())
    }
}
