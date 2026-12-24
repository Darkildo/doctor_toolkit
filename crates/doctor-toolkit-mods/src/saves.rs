//! The copies of the player's saves (`doctor_toolkit::save::snapshot`) in
//! the launch settings of the editor and of Open Mod Manager: whether they
//! are made before a launch with mods, how many are kept, where the saves
//! are, and the list of copies with "Put back".

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use egui::RichText;

use doctor_toolkit::play::LaunchMethod;
use doctor_toolkit::save::snapshot::{self, Reason, Snapshot, SnapshotOptions};

use crate::i18n::{tr, trf};

const INTERVAL: Duration = Duration::from_secs(2);

/// What the list shows, read from the disk every two seconds.
#[derive(Default)]
pub struct SavesPanel {
    read: Option<(Instant, PathBuf, LaunchMethod, SnapshotOptions)>,
    folders: Vec<PathBuf>,
    copies: Vec<Snapshot>,
    /// The folder of the settings as it is typed.
    folder: Option<String>,
    /// The copy whose "Put back" waits for the answer.
    asked: Option<String>,
    /// The last action: whether it went well, and its text.
    pub message: Option<(bool, String)>,
}

impl SavesPanel {
    fn refresh(&mut self, root: &Path, method: &LaunchMethod, options: &SnapshotOptions) {
        let fresh = self.read.as_ref().is_some_and(|(at, r, m, o)| {
            at.elapsed() < INTERVAL && r == root && m == method && o == options
        });
        if !fresh {
            self.folders = snapshot::save_folders(root, method, options);
            self.copies = snapshot::list(root);
            self.read = Some((
                Instant::now(),
                root.to_path_buf(),
                method.clone(),
                options.clone(),
            ));
        }
    }

    fn done(&mut self, result: Result<String, String>) {
        self.read = None;
        self.message = Some(match result {
            Ok(text) => (true, text),
            Err(error) => (false, trf("saves.failed", &[("error", &error)])),
        });
    }

    /// The settings and the list; `options` are changed in place.
    pub fn ui(
        &mut self,
        ui: &mut egui::Ui,
        root: &Path,
        method: &LaunchMethod,
        options: &mut SnapshotOptions,
    ) {
        ui.strong(tr("saves.title"));
        ui.checkbox(&mut options.enabled, tr("saves.enabled"))
            .on_hover_text(tr("saves.hint"));
        ui.horizontal(|ui| {
            ui.label(tr("saves.keep"));
            ui.add(egui::DragValue::new(&mut options.keep).range(1..=100));
        });
        ui.horizontal(|ui| {
            ui.label(tr("saves.folder"));
            let text = self.folder.get_or_insert_with(|| {
                let folder = options.folder.as_ref();
                folder.map_or_else(String::new, |f| f.display().to_string())
            });
            let edited = ui.add(
                egui::TextEdit::singleline(text)
                    .hint_text(tr("saves.folder_auto"))
                    .desired_width(280.0),
            );
            if edited.changed() {
                let text = text.trim();
                options.folder = (!text.is_empty()).then(|| PathBuf::from(text));
            }
        });
        self.refresh(root, method, options);
        for folder in &self.folders {
            let text = trf("saves.where", &[("folder", &folder.display())]);
            ui.label(RichText::new(text).weak().small());
        }
        if self.folders.is_empty() {
            ui.label(RichText::new(tr("saves.none_found")).weak().small());
        }
        if ui.button(tr("saves.make")).clicked() {
            self.make(root, method, options);
        }
        if self.copies.is_empty() {
            ui.label(RichText::new(tr("saves.no_copies")).weak());
        }
        let mut restore = None;
        let mut delete = None;
        egui::ScrollArea::vertical()
            .id_salt("saves-copies")
            .max_height(180.0)
            .show(ui, |ui| {
                for copy in &self.copies {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(copy.time());
                        let why = tr(match copy.reason {
                            Reason::Launch => "saves.reason_launch",
                            Reason::Manual => "saves.reason_manual",
                            Reason::Restore => "saves.reason_restore",
                        });
                        ui.label(RichText::new(why).weak());
                        if ui
                            .small_button(tr("saves.restore"))
                            .on_hover_text(tr("saves.restore_hint"))
                            .clicked()
                        {
                            self.asked = Some(copy.id.clone());
                        }
                        if ui.small_button(tr("saves.delete")).clicked() {
                            delete = Some(copy.id.clone());
                        }
                    });
                    if self.asked.as_ref() == Some(&copy.id) {
                        ui.horizontal_wrapped(|ui| {
                            ui.label(trf("saves.sure", &[("time", &copy.time())]));
                            if ui.button(tr("saves.yes")).clicked() {
                                restore = Some(copy.id.clone());
                            }
                            if ui.button(tr("saves.no")).clicked() {
                                self.asked = None;
                            }
                        });
                    }
                }
            });
        if let Some(id) = restore {
            self.restore(root, &id, options);
        }
        if let Some(id) = delete {
            let done = snapshot::delete(root, &id);
            self.done(done.map(|()| String::new()).map_err(|e| e.to_string()));
        }
        if let Some((good, text)) = &self.message
            && !text.is_empty()
        {
            let color = if *good { crate::GOOD } else { crate::BAD };
            ui.colored_label(color, text);
        }
    }

    pub fn make(&mut self, root: &Path, method: &LaunchMethod, options: &SnapshotOptions) {
        let made = snapshot::snapshot(root, method, options, Reason::Manual, "");
        self.done(match made {
            Ok(Some(s)) => Ok(trf("saves.made", &[("count", &s.file_count())])),
            Ok(None) => Ok(tr("saves.nothing").to_owned()),
            Err(error) => Err(error.to_string()),
        });
    }

    pub fn restore(&mut self, root: &Path, id: &str, options: &SnapshotOptions) {
        self.asked = None;
        let done = snapshot::restore(root, id, options).map_err(|e| e.to_string());
        self.done(done.map(|r| {
            trf(
                "saves.restored",
                &[
                    ("count", &r.files.len()),
                    ("before", &r.before.as_deref().unwrap_or("-")),
                ],
            )
        }));
    }
}
