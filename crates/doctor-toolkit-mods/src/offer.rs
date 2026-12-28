//! The question before installing a mod: what an update changes of the
//! installed version, and the variants to choose from; and the choice of
//! an installed mod, which can be changed at any time.

use std::path::Path;

use egui::RichText;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::mods::info::{VariantGroupInfo, variants_of};
use doctor_toolkit::mods::manager::InstalledMod;
use doctor_toolkit::mods::places::PlaceClash;
use doctor_toolkit::mods::update::{Direction, Update};
use doctor_toolkit::mods::variants::{Choice, Pick};
use doctor_toolkit::mods::{FileInfo, ModArchive, ModManager};

use crate::i18n::{tr, trf};
use crate::{BAD, ModsPanel, WARN};

/// A mod file offered for installation.
#[derive(Debug, Clone)]
pub(crate) struct Offer {
    pub info: FileInfo,
    /// What it changes of the installed mod of the same id.
    pub update: Option<Update>,
    /// The variants to install it with.
    pub choice: Choice,
}

impl Offer {
    /// Reads the mod file `path` and compares it with what `game` has
    /// (worker thread).
    pub fn read(path: &Path, game: Option<&GameInstance>) -> Result<Self, String> {
        let info = doctor_toolkit::mods::info::file_info_for(path, game.map(|g| g.root()))
            .map_err(|e| e.to_string())?;
        // Mods that do not open are told by the window itself.
        let update = game
            .and_then(|game| ModManager::open(game).ok())
            .map(|manager| manager.review_update(path))
            .transpose()
            .map_err(|e| e.to_string())?
            .flatten();
        let choice = match &update {
            // The choice of the installed version, as far as it holds.
            Some(update) => update.choice.clone(),
            None => chosen(&info.variants),
        };
        Ok(Self {
            info,
            update,
            choice,
        })
    }
}

/// The choice marked in `groups`.
fn chosen(groups: &[VariantGroupInfo]) -> Choice {
    let of = |g: &VariantGroupInfo| {
        let on = g.variants.iter().filter(|v| v.chosen);
        (g.id.clone(), on.map(|v| v.id.clone()).collect())
    };
    groups.iter().map(of).collect()
}

/// Whether the player is asked before the mod file `path` is installed, also
/// when it is dropped on the window: it has variants, or it replaces an
/// installed version. Reads the manifest alone.
pub(crate) fn asks(manager: &ModManager, path: &Path) -> bool {
    ModArchive::open(path).is_ok_and(|archive| {
        let m = archive.manifest();
        !m.variants.is_empty() || manager.get(&m.id).is_some()
    })
}

/// The groups of variants with a mark at each chosen one; returns whether
/// `choice` was changed.
pub(crate) fn pick_ui(
    ui: &mut egui::Ui,
    salt: &str,
    groups: &[VariantGroupInfo],
    choice: &mut Choice,
    enabled: bool,
) -> bool {
    let mut changed = false;
    for group in groups {
        ui.push_id((salt, &group.id), |ui| {
            ui.add_space(4.0);
            ui.horizontal_wrapped(|ui| {
                ui.label(RichText::new(&group.name).strong());
                if group.pick == Pick::Any {
                    ui.weak(tr("modset.pick_any"));
                }
            });
            if !group.description.is_empty() {
                ui.add(egui::Label::new(RichText::new(&group.description).weak()).wrap());
            }
            let list = choice.entry(group.id.clone()).or_default();
            for v in &group.variants {
                let mut on = list.contains(&v.id);
                let response = ui
                    .add_enabled_ui(enabled, |ui| match group.pick {
                        Pick::One => ui.radio(on, &v.name),
                        Pick::Any => ui.checkbox(&mut on, &v.name),
                    })
                    .inner;
                if response.clicked() {
                    match group.pick {
                        Pick::One if on => {}
                        Pick::One => {
                            *list = vec![v.id.clone()];
                            changed = true;
                        }
                        // In the order of the mod, whatever the clicks were.
                        Pick::Any => {
                            let was = std::mem::take(list);
                            let kept = group.variants.iter().filter(|x| match x.id == v.id {
                                true => on,
                                false => was.contains(&x.id),
                            });
                            *list = kept.map(|x| x.id.clone()).collect();
                            changed = true;
                        }
                    }
                }
                if !v.description.is_empty() {
                    ui.indent(&v.id, |ui| {
                        ui.add(egui::Label::new(RichText::new(&v.description).weak()).wrap());
                    });
                }
            }
        });
    }
    changed
}

/// A text of the author under a heading of the program.
fn author_text(ui: &mut egui::Ui, title: &str, text: &str) {
    if !text.is_empty() {
        ui.add_space(4.0);
        ui.label(RichText::new(title).strong());
        ui.add(egui::Label::new(text).wrap());
    }
}

/// The first `limit` of `list`, joined by commas.
fn some(list: impl ExactSizeIterator<Item = String>, limit: usize) -> String {
    let more = list.len().saturating_sub(limit);
    let mut names: Vec<String> = list.take(limit).collect();
    if more > 0 {
        names.push(trf("mods.and_more", &[("count", &more)]));
    }
    names.join(", ")
}

/// What the update `u` changes.
fn update_ui(ui: &mut egui::Ui, u: &Update) {
    let versions: [(&str, &dyn std::fmt::Display); 2] =
        [("old", &u.installed_version), ("new", &u.version)];
    let (key, color) = match u.direction {
        Direction::Same => ("modset.update_same", None),
        Direction::Older => ("modset.update_older", Some(WARN)),
        Direction::SameVersion => ("modset.update_rebuilt", Some(WARN)),
        Direction::Newer | Direction::Other => ("modset.update", None),
    };
    let mut title = RichText::new(trf(key, &versions)).strong();
    if let Some(color) = color {
        title = title.color(color);
    }
    ui.add_space(4.0);
    ui.label(title);
    if !u.is_change() {
        return;
    }
    author_text(ui, tr("modset.whats_new"), &u.changes);
    let line = |ui: &mut egui::Ui, text: String| {
        ui.add(egui::Label::new(text).wrap());
    };
    line(
        ui,
        trf(
            "modset.update_resources",
            &[
                ("new", &u.new_resources.len()),
                ("gone", &u.removed_resources.len()),
                ("changed", &u.changed_resources),
                ("same", &u.same_resources),
            ],
        ),
    );
    for (key, keys) in [
        ("modset.update_new", &u.new_resources),
        ("modset.update_gone", &u.removed_resources),
    ] {
        if !keys.is_empty() {
            let names = some(keys.iter().map(ToString::to_string), 5);
            let text = RichText::new(trf(key, &[("list", &names)])).weak().small();
            ui.add(egui::Label::new(text).wrap());
        }
    }
    for (key, list) in [
        ("modset.update_streams", &u.streams),
        ("modset.update_files", &u.files),
        ("modset.update_needs", &u.depends),
        ("modset.update_saved", &u.saved_variables),
    ] {
        if !list.is_empty() {
            line(ui, trf(key, &[("list", &some(list.iter().cloned(), 8))]));
        }
    }
    if !u.variants.is_empty() {
        ui.colored_label(crate::theme::status(ui, WARN), tr("modset.update_variants"));
    }
    if let Some(code) = &u.code {
        let mut files = Vec::new();
        for (sign, list) in [
            ("+", &code.added),
            ("~", &code.changed),
            ("-", &code.removed),
        ] {
            files.extend(list.iter().map(|f| format!("{sign}{f}")));
        }
        if !files.is_empty() {
            ui.colored_label(
                crate::theme::status(ui, BAD),
                trf("modset.update_code", &[("list", &files.join(", "))]),
            );
            if code.agreed {
                line(ui, tr("modset.update_code_agreed").to_owned());
            } else {
                line(ui, tr("modset.update_code_asked").to_owned());
            }
        }
    }
}

/// What is told and asked about an offered mod besides its contents.
pub(crate) fn offer_ui(ui: &mut egui::Ui, salt: &str, offer: &mut Offer) {
    match &offer.update {
        Some(update) => update_ui(ui, update),
        None => author_text(ui, tr("modset.whats_new"), &offer.info.changes),
    }
    author_text(ui, tr("modset.saves"), &offer.info.saves);
    pick_ui(ui, salt, &offer.info.variants, &mut offer.choice, true);
}

/// The part of the selected mod `m` about its variants and saves; the choice
/// when another one was made.
pub(crate) fn installed_ui(ui: &mut egui::Ui, m: &InstalledMod, idle: bool) -> Option<Choice> {
    author_text(ui, tr("modset.whats_new"), &m.manifest.changes);
    author_text(ui, tr("modset.saves"), &m.manifest.saves);
    let groups = variants_of(m.package(), &m.choice);
    if groups.is_empty() || m.problem.is_some() {
        return None;
    }
    ui.add_space(6.0);
    ui.label(RichText::new(tr("modset.variants")).strong());
    let mut choice = m.choice.clone();
    pick_ui(ui, &m.id, &groups, &mut choice, idle).then_some(choice)
}

/// Two mods in one place, in the language of the interface.
pub(crate) fn place_words(c: &PlaceClash) -> String {
    let [a, b] = &c.names;
    trf(
        "modset.place",
        &[
            ("a", a),
            ("b", b),
            ("place", &c.place()),
            ("width", &format!("{:.0}", c.size[0])),
            ("depth", &format!("{:.0}", c.size[1])),
        ],
    )
}

impl ModsPanel {
    /// Chooses variants of the installed mod `id`: the groups `choice`
    /// names. [`Self::undo`] brings the choice before back.
    pub fn choose_variants(&mut self, ctx: &egui::Context, id: &str, choice: Choice) {
        let name = self.name_of(id);
        let label = trf("modset.undo_choice", &[("name", &name)]);
        let id = id.to_owned();
        self.rearrange(ctx, label, move |manager| {
            manager.choose(&id, &choice)?;
            Ok((trf("modset.chosen", &[("name", &name)]), false))
        });
    }

    /// The places the mod `id` shares with other enabled mods.
    pub(crate) fn places_ui(&self, ui: &mut egui::Ui, id: &str) {
        let shares = |c: &&PlaceClash| c.mods.iter().any(|m| m == id);
        for clash in self.overview.places.iter().filter(shares) {
            ui.add_space(4.0);
            let text = RichText::new(place_words(clash)).color(crate::theme::status(ui, WARN));
            ui.add(egui::Label::new(text).wrap());
        }
    }
}
