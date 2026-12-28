//! An editable draft and two independent sources of evidence. A save is
//! immutable, even when used as the starting point of a new draft.
mod diagram;
mod equipment;
mod influence;
mod references;

use super::BrowserApp;
use doctor_toolkit::{
    npc::{
        BaseKind, SPECIALTIES,
        families::{self, Catalog, Kind, PLACES, Problem, Tree},
    },
    save::{CORLEONE, Families},
};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Button, ComboBox, RichText, ScrollArea, Ui};
use std::sync::mpsc::{self, Receiver};

struct Loaded {
    catalog: Catalog,
    venue_names: std::collections::BTreeMap<i32, String>,
    journal: Result<Option<doctor_toolkit::level::city::campaign::Journal>, String>,
    map: Result<families::influence::Map, String>,
    roads: [families::influence::roads::Roads; 3],
    stamp: (usize, u64),
}

#[derive(Default)]
pub(super) struct FamilyWindow {
    open: bool,
    pending: Option<Receiver<Result<Loaded, String>>>,
    catalog: Catalog,
    save: Option<Families>,
    saved_view: bool,
    original: Option<Tree>,
    draft: Option<Tree>,
    undo: Vec<Tree>,
    redo: Vec<Tree>,
    selected: Option<usize>,
    target: Option<u32>,
    query: String,
    other: bool,
    error: Option<String>,
    preview: Option<families::recruit::Preview>,
    action: Option<equipment::Action>,
    references: references::View,
    map: influence::View,
}

impl BrowserApp {
    fn family_reader(&self) -> Result<doctor_toolkit::workspace::Workspace, String> {
        self.workspace
            .as_ref()
            .map(|w| Ok(w.reader()))
            .unwrap_or_else(|| self.workspace_for_reading())
    }

    pub(super) fn open_family_tree(&mut self) {
        let (Some(game), Some(index)) = (self.game.clone(), self.index.clone()) else {
            return;
        };
        let ws = match self.family_reader() {
            Ok(ws) => ws,
            Err(e) => {
                self.notify(super::Level::Error, e);
                return;
            }
        };
        let stamp = self.history_place();
        let window = &mut self.family_tree;
        window.open = true;
        window.preview = None;
        window.references = Default::default();
        window.map.reset_defense();
        if window.pending.is_some() {
            return;
        }
        let (tx, rx) = mpsc::channel();
        let language = doctor_toolkit_mods::i18n::language();
        std::thread::spawn(move || {
            let map = families::influence::Map::read(&game, &ws).map_err(|e| e.to_string());
            let _ = tx.send(
                Catalog::read(&game, &index, &ws, language)
                    .map(|catalog| Loaded {
                        catalog,
                        journal: doctor_toolkit::level::city::campaign::Journal::read(
                            &game, &index, &ws,
                        )
                        .map_err(|e| e.to_string()),
                        roads: families::influence::roads::read(&game, &index, &ws),
                        venue_names: map
                            .as_ref()
                            .map(|map| map.localized_names(&game, &index, &ws, language))
                            .unwrap_or_default(),
                        map,
                        stamp,
                    })
                    .map_err(|e| e.to_string()),
            );
        });
        window.pending = Some(rx);
    }

    pub(super) fn show_family_tree(&mut self, ctx: &egui::Context) {
        if !self.family_tree.open {
            return;
        }
        let stamp = self.history_place();
        let w = &mut self.family_tree;
        if w.references.stale(stamp) {
            w.references = Default::default();
            w.preview = None;
        }
        let mut open = true;
        let mut refresh = false;
        let mut recruit = false;
        crate::app::theme::window(ctx, tr("cmd.family_tree"))
            .open(&mut open)
            .default_size([1050., 620.])
            .resizable(true)
            .show(ctx, |ui| {
                if let Some(rx) = w.pending.take() {
                    match rx.try_recv() {
                        Ok(Ok(loaded)) => {
                            w.catalog = loaded.catalog;
                            w.map.roads = loaded.roads;
                            w.map.journal = loaded.journal.transpose();
                            w.map.venue_names = loaded.venue_names;
                            w.map.loaded = Some((loaded.stamp, loaded.map));
                            w.error = None;
                            if w.draft.is_none() {
                                w.set_draft(w.catalog.draft(CORLEONE));
                            }
                        }
                        Ok(Err(e)) => w.error = Some(e),
                        Err(mpsc::TryRecvError::Disconnected) => {
                            w.error = Some(tr("family.failed").to_owned())
                        }
                        Err(mpsc::TryRecvError::Empty) => {
                            w.pending = Some(rx);
                            ui.spinner();
                            ctx.request_repaint_after(std::time::Duration::from_millis(100));
                            return;
                        }
                    }
                }
                ui.horizontal_wrapped(|ui| {
                    ui.selectable_value(&mut w.map.open, false, tr("family.tree"));
                    ui.selectable_value(&mut w.map.open, true, tr("influence.map"));
                    refresh = ui.button(tr("project.refresh")).clicked();
                    recruit = ui
                        .button(tr("family.recruit"))
                        .on_hover_text(tr("family.recruit_hint"))
                        .clicked();
                    w.files(ui);
                });
                if let Some(error) = &w.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if w.map.open {
                    w.map.show(ui, &w.catalog, stamp, w.draft.as_ref());
                    w.handle_curator();
                } else if w.draft.is_some() {
                    w.show(ui);
                }
            });
        let mission = w.map.mission.take();
        w.open = open && !recruit && mission.is_none();
        let action = w.action.take();
        if refresh {
            self.open_family_tree();
        }
        if recruit {
            self.start_family_recruit();
        } else if let Some(spec) = mission {
            self.start_mission_draft(spec);
        } else if let Some(action) = action {
            self.equipment_action(action);
        } else {
            self.family_reference_action();
            self.family_defense_action();
        }
    }
}

impl FamilyWindow {
    fn set_draft(&mut self, t: Tree) {
        self.preview = None;
        self.original = Some(t.clone());
        self.draft = Some(t);
        self.undo.clear();
        self.redo.clear();
        self.selected = None;
        self.target = None;
        self.saved_view = false;
        self.query.clear();
        self.error = None;
    }

    pub(super) fn dirty(&self) -> bool {
        self.original != self.draft
    }
    pub(super) fn discard(&mut self) {
        if let Some(t) = self.original.clone() {
            self.set_draft(t);
        }
    }

    pub(super) fn export(&mut self) -> Result<(), String> {
        let Some(t) = &self.draft else {
            return Ok(());
        };
        let path = rfd::FileDialog::new()
            .add_filter("JSON", &["json"])
            .set_file_name("family.json")
            .save_file()
            .ok_or_else(|| tr("family.cancelled").to_owned())?;
        t.export(&path).map_err(|e| e.to_string())?;
        self.original = Some(t.clone());
        Ok(())
    }

    fn files(&mut self, ui: &mut Ui) {
        if ui.button(tr("save_view.open")).clicked()
            && let Some(path) = rfd::FileDialog::new().pick_file()
        {
            match families::read_snapshot(&path) {
                Ok(save) => {
                    self.save = Some(save.roster);
                    self.map.flags = Some(save.variables.map_err(|e| e.to_string()));
                    self.map.load_owners(save.owners.map_err(|e| e.to_string()));
                    self.saved_view = true;
                    self.selected = None;
                    self.target = None;
                    self.error = None;
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        if self.map.open {
            if self.dirty() && ui.button(tr("family.export")).clicked() {
                self.error = self.export().err();
            }
            return;
        }
        if ui
            .add_enabled(!self.dirty(), Button::new(tr("family.import")))
            .clicked()
            && let Some(path) = rfd::FileDialog::new()
                .add_filter("JSON", &["json"])
                .pick_file()
        {
            match Tree::load(&path) {
                Ok(tree) => self.set_draft(tree),
                Err(e) => self.error = Some(e.to_string()),
            }
        }
        if ui
            .add_enabled(
                self.draft.is_some() && !self.saved_view,
                Button::new(tr("family.export")),
            )
            .clicked()
        {
            self.error = self.export().err();
        }
    }

    fn changed(&mut self, next: Tree) {
        self.preview = None;
        if let Some(old) = self.draft.replace(next) {
            if self.undo.len() >= 64 {
                self.undo.remove(0);
            }
            self.undo.push(old);
            self.redo.clear();
        }
    }

    fn toolbar(&mut self, ui: &mut Ui) {
        let current = self.draft.as_ref().unwrap().family.0;
        ui.horizontal_wrapped(|ui| {
            let mut family = current;
            ui.add_enabled_ui(!self.dirty(), |ui| {
                let title = self
                    .catalog
                    .family(current)
                    .map_or_else(|| format!("{current:08x}"), |f| f.name.clone());
                ComboBox::from_id_salt("family")
                    .selected_text(title)
                    .show_ui(ui, |ui| {
                        for f in &self.catalog.families {
                            let kind = match f.kind {
                                Kind::Player => "family.player",
                                Kind::Rival => "family.rival",
                                Kind::Other => "family.other",
                            };
                            ui.selectable_value(
                                &mut family,
                                f.hash,
                                format!("{} · {}", tr(kind), f.name),
                            );
                        }
                    });
            });
            if family != current {
                let mode = self.saved_view;
                self.set_draft(self.catalog.draft(family));
                self.saved_view = mode;
            }
            let old = self.saved_view;
            ui.selectable_value(&mut self.saved_view, false, tr("family.draft"));
            if let Some(save) = &self.save {
                ui.selectable_value(&mut self.saved_view, true, tr("family.snapshot"));
                ui.weak(trf("family.level", &[("n", &save.crew_value)]));
            }
            if old != self.saved_view {
                self.selected = None;
                self.target = None;
            }
            if !self.saved_view {
                if ui
                    .add_enabled(!self.undo.is_empty(), Button::new(tr("cmd.undo")))
                    .clicked()
                {
                    self.redo.push(self.draft.take().unwrap());
                    self.draft = self.undo.pop();
                    self.selected = None;
                    self.target = None;
                }
                if ui
                    .add_enabled(!self.redo.is_empty(), Button::new(tr("cmd.redo")))
                    .clicked()
                {
                    self.undo.push(self.draft.take().unwrap());
                    self.draft = self.redo.pop();
                    self.selected = None;
                    self.target = None;
                }
            }
            if self.dirty() {
                if ui.button(tr("recovery.discard")).clicked() {
                    self.discard();
                }
                ui.label(RichText::new(tr("family.dirty")).color(ui.visuals().warn_fg_color));
            }
        });
    }

    fn show(&mut self, ui: &mut Ui) {
        let old_selection = self.selected;
        self.toolbar(ui);
        if self.selected.is_none() || self.saved_view {
            self.preview = None;
        }
        let draft = self.draft.as_ref().unwrap();
        let editable = !self.saved_view;
        let mut tree = if editable {
            draft.clone()
        } else {
            let Some(copy) = self
                .save
                .as_ref()
                .and_then(|s| self.catalog.snapshot(s, draft.family.0))
            else {
                ui.label(tr("family.absent"));
                return;
            };
            if ui.button(tr("family.copy")).clicked() {
                self.changed(copy);
                self.saved_view = false;
                self.selected = None;
                self.target = None;
                return;
            }
            copy
        };
        let story = self.save.as_ref().map(|s| s.crew_value);
        ui.weak(tr(if editable {
            "family.warning"
        } else {
            "save_view.read_only"
        }));
        ui.separator();
        let height = ui.available_height().max(260.);
        ui.horizontal_top(|ui| {
            let left = (ui.available_width() * 0.65).max(280.);
            ui.allocate_ui_with_layout(
                egui::vec2(left, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(left);
                    ui.horizontal(|ui| {
                        ui.strong(tr("family.tree"));
                        if editable {
                            ui.add(doctor_toolkit_mods::theme::line_edit(&mut tree.label));
                        } else {
                            ui.label(&tree.label);
                        }
                    });
                    ScrollArea::both()
                        .id_salt("hierarchy")
                        .max_height(height * 0.68)
                        .show(ui, |ui| {
                            diagram::show(
                                ui,
                                &mut tree,
                                story,
                                &mut self.selected,
                                &mut self.target,
                                editable,
                            );
                        });
                    ui.separator();
                    ScrollArea::vertical()
                        .id_salt("diagnostics")
                        .max_height((height * 0.25).max(60.))
                        .show(ui, |ui| {
                            let issues = tree.check(&self.catalog, story);
                            if issues.is_empty() {
                                ui.weak(tr("family.clear"));
                            }
                            for finding in issues {
                                let reason = tr(problem(finding.problem));
                                let text = finding.member.map_or_else(
                                    || reason.to_owned(),
                                    |i| format!("{} · {reason}", tree.members[i].label),
                                );
                                if ui.link(text).clicked() {
                                    self.selected = finding.member;
                                    self.target = None;
                                }
                            }
                        });
                },
            );
            if self.selected != old_selection {
                self.preview = None;
            }
            ui.separator();
            let width = ui.available_width().max(234.);
            ui.allocate_ui_with_layout(
                egui::vec2(width, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(width);
                    ScrollArea::vertical()
                        .id_salt("inspector")
                        .max_height(height)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width().max(234.));
                            self.inspector(ui, &mut tree, editable);
                            if editable {
                                self.candidates(ui, &mut tree);
                            }
                        });
                },
            );
        });
        if editable && self.draft.as_ref() != Some(&tree) {
            self.changed(tree);
        }
    }

    fn inspector(&mut self, ui: &mut Ui, tree: &mut Tree, editable: bool) {
        let Some(i) = self.selected.filter(|i| *i < tree.members.len()) else {
            if let Some(slot) = self.target {
                ui.strong(slot_label(slot));
                ui.label(tr("family.fill"));
            } else if editable && tree.family.0 == CORLEONE {
                ui.label(tr("family.how"));
            } else {
                ui.label(tr("family.select"));
            }
            return;
        };
        let member = &tree.members[i];
        if let Some(p) = self.catalog.person(member.sim) {
            ui.strong(&p.name);
            ui.weak(&p.designer);
            ui.label(format!(
                "{} · {}",
                tr("family.source"),
                self.catalog
                    .family(p.family)
                    .map_or("?", |f| f.name.as_str())
            ));
        }
        ui.small(format!("SimNpc {}", member.sim));
        if let Some(weapon) = member.weapon {
            ui.small(format!("{} {weapon}", tr("family.weapon")));
        }
        ui.add_enabled_ui(editable, |ui| {
            ui.add(doctor_toolkit_mods::theme::line_edit(
                &mut tree.members[i].label,
            ));
            if tree.family.0 == CORLEONE {
                let mut place = tree.members[i].place;
                ComboBox::from_id_salt("slot")
                    .selected_text(place.map_or_else(|| "—".into(), slot_label))
                    .show_ui(ui, |ui| {
                        for p in 0..PLACES.len() as u32 {
                            ui.selectable_value(&mut place, Some(p), slot_label(p));
                        }
                    });
                if let Some(to) = place {
                    tree.move_to(i, to);
                }
                ui.checkbox(&mut tree.members[i].active, tr("family.active"));
                ui.horizontal_wrapped(|ui| {
                    for (name, bit, _) in SPECIALTIES {
                        let mut on = tree.members[i].specialties & bit as u32 != 0;
                        if ui.checkbox(&mut on, equipment::skill(name)).changed() {
                            tree.members[i].specialties ^= bit as u32;
                        }
                    }
                });
            } else {
                let rank = &mut tree.members[i].rank;
                ComboBox::from_id_salt("rank")
                    .selected_text(rank_label(*rank))
                    .show_ui(ui, |ui| {
                        for r in 3..=7 {
                            ui.selectable_value(rank, r, rank_label(r));
                        }
                    });
            }
            let mut boss = tree.members[i].superior;
            let name = tree
                .members
                .iter()
                .find(|m| Some(m.sim) == boss)
                .map_or("—", |m| m.label.as_str());
            ComboBox::from_label(tr("family.reports"))
                .selected_text(name)
                .show_ui(ui, |ui| {
                    ui.selectable_value(&mut boss, None, "—");
                    for m in &tree.members {
                        if m.rank > tree.members[i].rank {
                            ui.selectable_value(&mut boss, Some(m.sim), &m.label);
                        }
                    }
                });
            tree.members[i].superior = boss;
            if ui.button(tr("family.remove")).clicked() {
                tree.remove(i);
                self.selected = None;
                self.target = None;
            }
        });
        if editable
            && self.selected == Some(i)
            && (tree.members[i].rank == 4 || !tree.members[i].venues.is_empty())
        {
            self.map.assignments(ui, tree, i);
        }
        if editable
            && tree.family.0 == CORLEONE
            && self.selected == Some(i)
            && self.catalog.person(tree.members[i].sim).is_some_and(|p| {
                p.family == CORLEONE
                    && p.kind == BaseKind::Recruit
                    && p.designer.starts_with("NPC_CRW_")
            })
        {
            self.equipment(ui, &mut tree.members[i]);
        }
        if let Some(m) = self.selected.and_then(|i| tree.members.get(i))
            && let Some(p) = self.catalog.person(m.sim)
        {
            self.references.show(ui, p);
        }
        ui.separator();
    }

    fn candidates(&mut self, ui: &mut Ui, tree: &mut Tree) {
        ui.strong(tr("family.candidates"));
        ui.add(
            doctor_toolkit_mods::theme::line_edit(&mut self.query).hint_text(tr("family.search")),
        );
        ui.checkbox(&mut self.other, tr("family.all"));
        let query = self.query.trim().to_lowercase();
        let family = tree.family.0;
        let mut candidates: Vec<_> = self
            .catalog
            .people
            .iter()
            .filter(|p| {
                (self.other || p.family == family)
                    && (query.is_empty()
                        || p.name.to_lowercase().contains(&query)
                        || p.designer.to_lowercase().contains(&query))
            })
            .collect();
        candidates.sort_by_key(|p| match p.kind {
            BaseKind::Recruit | BaseKind::MadeMan => 0,
            _ if p.rank == Some(7) => 1,
            BaseKind::Other => 2,
            _ => 3,
        });
        let row_height = ui.text_style_height(&egui::TextStyle::Body) * 2. + 10.;
        ScrollArea::vertical()
            .id_salt("family-people")
            .max_height(280.)
            .show_rows(ui, row_height, candidates.len(), |ui, range| {
                for p in &candidates[range] {
                    ui.horizontal(|ui| {
                        ui.set_height(row_height);
                        let used = tree.members.iter().any(|m| m.sim == p.sim);
                        if ui
                            .add_enabled(!used, Button::new("+"))
                            .on_hover_text(tr("family.add"))
                            .clicked()
                        {
                            if let Some(i) = tree.add(p) {
                                if let Some(slot) = self.target.take() {
                                    tree.move_to(i, slot);
                                }
                                self.selected = Some(i);
                                self.error = None;
                            } else {
                                self.error = Some(tr("family.full").into());
                            }
                        }
                        if let Some(i) = self.selected
                            && ui
                                .add_enabled(!used, Button::new("⇄"))
                                .on_hover_text(tr("family.replace"))
                                .clicked()
                        {
                            tree.replace(i, p);
                            self.error = None;
                        }
                        let kind = match p.kind {
                            BaseKind::Recruit => "family.recruit_kind",
                            BaseKind::MadeMan => "family.made",
                            BaseKind::Soldier => "family.guard",
                            _ => "family.template",
                        };
                        ui.vertical(|ui| {
                            ui.add(egui::Label::new(&p.name).truncate())
                                .on_hover_text(&p.name);
                            let info = format!("{} · {}", tr(kind), p.designer);
                            ui.add(egui::Label::new(RichText::new(&info).weak()).truncate())
                                .on_hover_text(info);
                        });
                    });
                }
            });
    }
}

fn slot_label(place: u32) -> String {
    PLACES.get(place as usize).map_or_else(
        || "—".into(),
        |(r, _)| format!("{} · {}", place + 1, rank_label(*r)),
    )
}

fn rank_label(rank: u32) -> String {
    match rank {
        3 => tr("family.soldier").into(),
        4 => tr("family.capo").into(),
        5 => tr("family.underboss").into(),
        6 => tr("family.six").into(),
        7 => tr("family.don").into(),
        _ => format!("#{rank}"),
    }
}

fn problem(p: Problem) -> &'static str {
    use Problem::*;
    match p {
        UnknownFamily => "family.unknown_family",
        UnknownCharacter => "family.unknown_character",
        Transfer => "family.transfer",
        Duplicate => "family.duplicate",
        WrongRank => "family.wrong_rank",
        MissingPlace => "family.missing_place",
        DuplicatePlace => "family.duplicate_place",
        ClosedPlace => "family.closed",
        InvalidCrew => "family.invalid_crew",
        MissingDon => "family.missing_don",
        MultipleDons => "family.multiple_dons",
        MissingSuperior => "family.missing_superior",
        InvalidSuperior => "family.invalid_superior",
        Cycle => "family.cycle",
        CuratorRank => "influence.curator_rank",
        DuplicateVenue => "influence.duplicate",
    }
}

#[cfg(test)]
mod tests;
