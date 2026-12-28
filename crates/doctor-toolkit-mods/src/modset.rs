//! Taking a set of mods to another computer: saving the mods as they are
//! arranged now as one file, and setting up such a file.

use std::path::{Path, PathBuf};

use egui::RichText;

use doctor_toolkit::mods::collection::{
    CollectionFile, CollectionMod, CollectionOptions, CollectionPlan, EXTENSION, Origin,
};

use crate::i18n::{tr, trf, trn};
use crate::widgets::{Prominence, action_button};
use crate::{BAD, GOOD, JobKind, ModsPanel, Outcome, WARN, dialogs};

/// The file of a set, compared with the mods of this computer.
pub(crate) struct SetOffer {
    path: PathBuf,
    /// Where the mods are looked for.
    folders: Vec<PathBuf>,
    plan: CollectionPlan,
    /// The installed versions of mods the set brings in another version.
    replaced: Vec<(String, String)>,
}

/// What a button of the window of a set asked for.
pub(crate) enum SetAnswer {
    Look(Box<SetOffer>, PathBuf),
    SetUp(Box<SetOffer>, bool),
}

/// Whether `path` names the file of a set.
pub(crate) fn is_set_file(path: &Path) -> bool {
    path.extension()
        .and_then(|e| e.to_str())
        .is_some_and(|e| e.eq_ignore_ascii_case(EXTENSION))
}

/// A name of a file for the set `name`.
fn file_name(name: &str) -> String {
    let safe = |c: char| match c {
        '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|' => '_',
        c if c.is_control() => '_',
        c => c,
    };
    format!("{}.{EXTENSION}", name.chars().map(safe).collect::<String>())
}

fn origin_words(m: &CollectionMod, origin: &Origin, offer: &SetOffer) -> (String, egui::Color32) {
    let replaced = offer.replaced.iter().find(|(id, _)| *id == m.id);
    match (origin, replaced) {
        (Origin::Installed, _) => (tr("modset.origin_installed").into(), GOOD),
        (Origin::Missing { installed: None }, _) => (tr("modset.origin_missing").into(), BAD),
        (Origin::Missing { installed: Some(v) }, _) => {
            (trf("modset.origin_other", &[("version", v)]), BAD)
        }
        (_, Some((_, old))) => (trf("modset.origin_replaces", &[("version", old)]), WARN),
        (Origin::Inside, None) => (tr("modset.origin_inside").into(), GOOD),
        (Origin::Found { .. }, None) => (tr("modset.origin_found").into(), GOOD),
    }
}

/// The question before a set is set up. Returns the answer and whether the
/// window stays.
pub(crate) fn offer_ui(ui: &mut egui::Ui, offer: &SetOffer, idle: bool) -> (Option<SetWish>, bool) {
    let plan = &offer.plan;
    ui.label(
        RichText::new(trf("modset.offer_title", &[("name", &plan.name)]))
            .size(18.0)
            .strong(),
    );
    ui.add_space(6.0);
    if !plan.description.is_empty() {
        ui.add(egui::Label::new(&plan.description).wrap());
    }
    ui.add(egui::Label::new(tr("modset.offer_text")).wrap());
    ui.add_space(6.0);
    let missing = plan.missing().len();
    egui::ScrollArea::vertical()
        .max_height(320.0)
        .show(ui, |ui| {
            for (i, (m, origin)) in plan.mods.iter().enumerate() {
                let (words, color) = origin_words(m, origin, offer);
                ui.horizontal_wrapped(|ui| {
                    ui.weak(format!("{}.", i + 1));
                    let mut name = RichText::new(format!("{} {}", m.name, m.version)).strong();
                    if !m.enabled {
                        name = name.weak();
                    }
                    ui.label(name);
                    ui.colored_label(color, words);
                });
                let chosen: Vec<String> = m
                    .choice
                    .iter()
                    .filter(|(_, ids)| !ids.is_empty())
                    .map(|(group, ids)| format!("{group}: {}", ids.join(", ")))
                    .collect();
                if !chosen.is_empty() {
                    ui.weak(format!("    {}", chosen.join("; ")));
                }
                // What to look for: the very build.
                if matches!(origin, Origin::Missing { .. }) {
                    let text = trf("modset.checksum", &[("id", &m.id), ("sum", &m.sha256)]);
                    ui.add(egui::Label::new(RichText::new(text).small().monospace()).wrap());
                    if let Some(url) = &m.url {
                        ui.hyperlink(url);
                    }
                }
            }
            if !plan.switched_off.is_empty() {
                ui.add_space(4.0);
                let list = plan.switched_off.join(", ");
                let text = trf("modset.switched_off", &[("mods", &list)]);
                ui.add(egui::Label::new(RichText::new(text).weak()).wrap());
            }
        });
    if missing > 0 {
        ui.add_space(6.0);
        ui.colored_label(
            crate::theme::status(ui, BAD),
            trn("modset.missing", missing as u64, &[]),
        );
    }
    ui.add_space(10.0);
    let mut wish = None;
    let mut keep = true;
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        let label = match missing {
            0 => tr("modset.set_up"),
            _ => tr("modset.set_up_without"),
        };
        let kind = match missing {
            0 => Prominence::Main,
            _ => Prominence::Normal,
        };
        let some = missing < plan.mods.len();
        if action_button(ui, idle && some, label, kind).clicked() {
            wish = Some(SetWish::SetUp(missing > 0));
        }
        if missing > 0
            && action_button(ui, idle, tr("modset.look"), Prominence::Main)
                .on_hover_text(tr("modset.look_hint"))
                .clicked()
        {
            wish = Some(SetWish::Look);
        }
        if ui.button(tr("mods.cancel")).clicked() {
            keep = false;
        }
    });
    (wish, keep)
}

/// A button of [`offer_ui`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SetWish {
    /// Look for the missing mods in a folder.
    Look,
    /// Set it up; `true`: without the missing mods.
    SetUp(bool),
}

impl ModsPanel {
    /// The menu items: save the set as a file, set up a set from one.
    pub(crate) fn set_file_buttons(&mut self, ui: &mut egui::Ui, idle: bool, frame: bool) {
        let button = |ui: &mut egui::Ui, on: bool, key: &str, hint: &str| {
            let mut text = RichText::new(tr(key));
            if !frame {
                text = text.color(crate::skin::BONE_DIM);
            }
            ui.add_enabled(on, egui::Button::new(text).frame(frame))
                .on_hover_text(tr(hint))
                .clicked()
        };
        let some = self.manager.as_ref().is_some_and(|m| !m.mods().is_empty());
        if button(ui, idle && some, "modset.save", "modset.save_hint") {
            let name = self.overview.current_set.clone();
            let name = name.unwrap_or_else(|| tr("modset.default_name").to_owned());
            self.dialog = Some(dialogs::Dialog::SaveSetFile(name, false));
            ui.close();
        }
        if button(ui, idle, "modset.open", "modset.open_hint") {
            ui.close();
            if let Some(path) = rfd::FileDialog::new()
                .set_title(tr("modset.open"))
                .add_filter(tr("modset.filter"), &[EXTENSION])
                .pick_file()
            {
                self.offer_set(ui.ctx(), &path, Vec::new());
            }
        }
    }

    /// Asks where to save the set `name` and saves it.
    pub(crate) fn save_set_file(&mut self, ctx: &egui::Context, name: &str, with_mods: bool) {
        if let Some(out) = rfd::FileDialog::new()
            .set_title(tr("modset.save"))
            .set_file_name(file_name(name))
            .add_filter(tr("modset.filter"), &[EXTENSION])
            .save_file()
        {
            self.export_set(ctx, name, with_mods, out);
        }
    }

    /// Writes the enabled mods with their order, versions and variants as
    /// the file `out` of a set, `with_mods` with the mods themselves.
    pub fn export_set(&mut self, ctx: &egui::Context, name: &str, with_mods: bool, out: PathBuf) {
        let name = name.to_owned();
        self.run_job(
            ctx,
            tr("mods.job_exporting"),
            false,
            JobKind::Installing,
            move |_, manager, _| {
                let set = manager.collection(&name, "", false);
                let count = set.mods.len() as u64;
                let bytes = manager
                    .export_collection(set, with_mods, &out)
                    .map_err(|e| e.to_string())?;
                Ok(Outcome::message(trf(
                    "modset.saved",
                    &[
                        ("mods", &trn("modset.count", count, &[])),
                        ("file", &out.display()),
                        ("bytes", &trn("count.bytes", bytes, &[])),
                    ],
                )))
            },
        );
    }

    /// Reads the file `path` of a set, looks for its mods — here, in the
    /// file, next to it and in `folders` — and asks whether to set it up.
    pub fn offer_set(&mut self, ctx: &egui::Context, path: &Path, mut folders: Vec<PathBuf>) {
        let path = path.to_owned();
        if let Some(beside) = path.parent().filter(|p| p.is_dir()).map(Path::to_owned)
            && !folders.contains(&beside)
        {
            folders.push(beside);
        }
        self.run_job(
            ctx,
            tr("modset.job_reading"),
            false,
            JobKind::Quiet,
            move |_, manager, _| {
                let file = CollectionFile::open(&path).map_err(|e| e.to_string())?;
                let plan = manager
                    .plan_collection(&file, &folders)
                    .map_err(|e| e.to_string())?;
                let version = |m: &CollectionMod| {
                    let installed = manager.get(&m.id)?;
                    Some((m.id.clone(), installed.manifest.version.clone()))
                };
                let replaced = plan
                    .mods
                    .iter()
                    .filter(|(_, o)| matches!(o, Origin::Inside | Origin::Found { .. }))
                    .filter_map(|(m, _)| version(m))
                    .collect();
                Ok(Outcome {
                    set: Some(Box::new(SetOffer {
                        path,
                        folders,
                        plan,
                        replaced,
                    })),
                    ..Outcome::default()
                })
            },
        );
    }

    /// Does what the player pressed in the window of a set.
    pub(crate) fn set_answered(&mut self, ctx: &egui::Context, answer: SetAnswer) {
        match answer {
            SetAnswer::Look(offer, folder) => {
                let mut folders = offer.folders;
                folders.push(folder);
                self.offer_set(ctx, &offer.path, folders);
            }
            SetAnswer::SetUp(offer, without) => {
                self.set_up(ctx, offer.path, offer.folders, without);
            }
        }
    }

    /// Installs the mods of the file `path` of a set and arranges the mods
    /// as it says; the arrangement can be undone, the mods stay installed.
    pub fn set_up(
        &mut self,
        ctx: &egui::Context,
        path: PathBuf,
        folders: Vec<PathBuf>,
        without_missing: bool,
    ) {
        self.run_job(
            ctx,
            tr("mods.job_installing"),
            false,
            JobKind::Installing,
            move |game, manager, _| {
                let file = CollectionFile::open(&path).map_err(|e| e.to_string())?;
                let name = file.collection.name.clone();
                let options = CollectionOptions {
                    folders,
                    without_missing,
                    agreed_code_only: false,
                };
                let done = manager
                    .install_collection(game, &file, &options, &mut |_| {})
                    .map_err(|e| e.to_string())?;
                let count = trn("modset.count", done.installed.len() as u64, &[]);
                let mut lines = vec![trf(
                    "modset.was_set_up",
                    &[("name", &name), ("mods", &count)],
                )];
                if !done.missing.is_empty() {
                    lines.push(trn("modset.missing", done.missing.len() as u64, &[]));
                    lines.extend(done.missing.iter().cloned());
                }
                Ok(Outcome {
                    message: lines.join("\n"),
                    warning: !done.missing.is_empty(),
                    undo: Some(crate::Undo {
                        label: trf("mods.undo_set", &[("name", &name)]),
                        kind: std::sync::Arc::new(crate::UndoKind::Arrangement(done.change)),
                    }),
                    ..Outcome::default()
                })
            },
        );
    }
}

/// The question before a set is saved as a file: its name, and whether the
/// mods go into it. Returns whether to save, and whether the window stays.
pub(crate) fn save_ui(
    ui: &mut egui::Ui,
    name: &mut String,
    with_mods: &mut bool,
    idle: bool,
) -> (bool, bool) {
    ui.label(RichText::new(tr("modset.save_title")).size(18.0).strong());
    ui.add_space(6.0);
    ui.add(egui::Label::new(tr("modset.save_text")).wrap());
    ui.add_space(6.0);
    ui.add(
        crate::theme::line_edit(name)
            .hint_text(tr("mods.set_name_hint"))
            .desired_width(f32::INFINITY),
    );
    ui.checkbox(with_mods, tr("modset.with_mods"))
        .on_hover_text(tr("modset.with_mods_hint"));
    ui.add_space(10.0);
    let valid = !name.trim().is_empty() && name.trim().chars().count() <= 64;
    let mut out = (false, true);
    ui.with_layout(egui::Layout::right_to_left(egui::Align::Center), |ui| {
        if action_button(ui, valid && idle, tr("modset.save"), Prominence::Main).clicked() {
            out = (true, false);
        }
        if ui.button(tr("mods.cancel")).clicked() {
            out.1 = false;
        }
    });
    out
}
