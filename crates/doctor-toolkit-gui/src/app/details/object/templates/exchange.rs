//! Preserve the on-disk stream fingerprint and checksum across projects.
//! Import registers a template. Placement still goes through inspection.
use super::{EXT, Folder, GameInstance, LevelView, Library, Path, fs, sha256_hex, tr};

impl Folder {
    pub(super) fn export(
        &self,
        game: &GameInstance,
        name: &str,
        path: &Path,
    ) -> Result<(), String> {
        let unsafe_path = || tr("object_templates.unsafe").to_owned();
        let data = self.read(name).map_err(|e| e.to_string())?;
        let root = fs::canonicalize(game.root()).map_err(|e| e.to_string())?;
        let dir =
            fs::canonicalize(path.parent().ok_or_else(unsafe_path)?).map_err(|e| e.to_string())?;
        let path = dir.join(path.file_name().ok_or_else(unsafe_path)?);
        if path.starts_with(root) || path.extension().is_none_or(|e| e != "dtgroup") {
            return Err(unsafe_path());
        }
        if let Some(db) = game.database() {
            db.check_output(&path).map_err(|e| e.to_string())?;
        }
        self.write(&path, &data).map_err(|e| e.to_string())
    }
}

pub(super) fn import(
    game: &GameInstance,
    project: &Path,
    path: &Path,
    chosen: &str,
) -> Result<(String, String), String> {
    let (prefix, data) = Folder::decode(path).map_err(|e| e.to_string())?;
    let name = if chosen.trim().is_empty() {
        path.file_stem()
            .and_then(|s| s.to_str())
            .unwrap_or_default()
    } else {
        chosen.trim()
    };
    let mut streams = game
        .streams()
        .iter()
        .map(|s| s.stream_name())
        .filter(|s| format!("group-{}-", &sha256_hex(s.as_bytes())[..16]) == prefix);
    let source = streams.next().ok_or(tr("object_templates.unknown"))?;
    if streams.next().is_some() {
        return Err(tr("object_templates.unknown").into());
    }
    Folder::new(game, project, &source)?
        .save(name, &data)
        .map_err(|e| e.to_string())?;
    Ok((source, name.to_owned()))
}

impl Library {
    pub(super) fn exchange_ui(
        &mut self,
        ui: &mut egui::Ui,
        game: &GameInstance,
        project: &Path,
        level: &mut LevelView,
    ) {
        let chooser = || rfd::FileDialog::new().add_filter("Doctor Toolkit", &["dtgroup"]);
        ui.horizontal_wrapped(|ui| {
            if ui
                .button(tr("object_templates.import"))
                .on_hover_text(tr("object_templates.transfer"))
                .clicked()
                && let Some(path) = chooser().pick_file()
            {
                self.preview = None;
                level.clear_template();
                match import(game, project, &path, &self.name) {
                    Ok((stream, name)) => {
                        self.source = stream;
                        self.selected = name;
                        self.name.clear();
                        self.message =
                            format!("{} · {}", tr("object_templates.saved"), self.selected);
                        let folder = Folder::new(game, project, &self.source);
                        if let Ok(ref folder) = folder
                            && let Ok(names) = folder.sources(game)
                        {
                            self.sources = names;
                        }
                        self.refresh(folder);
                    }
                    Err(e) => self.message = e,
                }
            }
            if ui
                .add_enabled(
                    !self.selected.is_empty(),
                    egui::Button::new(tr("object_templates.export")),
                )
                .on_hover_text(tr("object_templates.transfer"))
                .clicked()
                && let Some(mut path) = chooser()
                    .set_file_name(format!("{}{EXT}", self.selected))
                    .save_file()
            {
                if path.extension().is_none() {
                    path.set_extension("dtgroup");
                }
                self.message = match Folder::new(game, project, &self.source)
                    .and_then(|f| f.export(game, &self.selected, &path))
                {
                    Ok(()) => path.display().to_string(),
                    Err(e) => e,
                };
            }
        });
    }
}
