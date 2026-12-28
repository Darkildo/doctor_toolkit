//! A point-in-time comparison of the stored base and the resource a project
//! produces. No payloads or open database handles are retained by the window.
mod overlaps;
use std::path::PathBuf;
use std::sync::{Arc, Weak};

use doctor_toolkit::{
    Error, Result,
    game::GameInstance,
    mods::{
        layers::{Layers, Origin, Resolved},
        manager::Conflict,
    },
    play::profiles::Profiles,
    project::Project,
    workspace::{ResourceKey, Workspace, store::sha256_hex},
};
use doctor_toolkit_mods::i18n::{tr, trf};

use super::{
    BrowserApp, Level,
    document::{OpenDocument, same_folder},
    human_size,
    tasks::{Ended, Touches},
};

#[derive(Clone)]
struct Selection {
    game: Weak<GameInstance>,
    document: Option<OpenDocument>,
    workspace: Option<PathBuf>,
    key: ResourceKey,
}

struct Version {
    origin: Origin,
    bytes: Option<(u64, String)>,
}

pub(super) struct Report {
    selection: Selection,
    base: Version,
    result: Version,
    contributors: Vec<String>,
    conflicts: Vec<Conflict>,
    world: Option<doctor_toolkit::mods::layers::overlaps::Report>,
    profile: Option<String>,
    first_change: Option<usize>,
    removed_with: Option<ResourceKey>,
}

fn origin_label(origin: &Origin) -> String {
    match origin {
        Origin::Installation => tr("layers.install").into(),
        Origin::Snapshot(id) => trf(
            "layers.snapshot",
            &[("id", &id.chars().take(12).collect::<String>())],
        ),
        Origin::Mod(id) => trf("layers.mod", &[("id", id)]),
        Origin::Project(id) => trf("layers.project", &[("id", id)]),
        Origin::Workspace => tr("layers.workspace").into(),
        Origin::Missing => tr("layers.absent").into(),
    }
}

impl Version {
    fn new(resolved: &Resolved) -> Self {
        Self {
            origin: resolved.origin.clone(),
            bytes: resolved
                .data
                .as_deref()
                .map(|b| (b.len() as u64, sha256_hex(b))),
        }
    }

    fn ui(&self, ui: &mut egui::Ui, title: &str) {
        ui.group(|ui| {
            ui.strong(title);
            ui.label(origin_label(&self.origin));
            match &self.bytes {
                Some((size, sha)) => {
                    ui.label(human_size(*size));
                    ui.horizontal_wrapped(|ui| {
                        ui.monospace(&sha[..16]).on_hover_text(sha);
                        if ui.small_button(tr("layers.copy_hash")).clicked() {
                            ui.ctx().copy_text(sha.clone());
                        }
                    });
                }
                None if self.origin != Origin::Missing => {
                    ui.label(tr("layers.removed"));
                }
                None => {}
            }
        });
    }
}

impl Selection {
    fn matches(&self, app: &BrowserApp) -> bool {
        self.document == app.document
            && self.workspace == app.workspace_dir()
            && app
                .game
                .as_ref()
                .is_some_and(|game| self.game.ptr_eq(&Arc::downgrade(game)))
    }

    fn read(
        self,
        game: &GameInstance,
        settings: Option<PathBuf>,
        use_profile: bool,
        scan_world: bool,
    ) -> Result<Report> {
        let project = self
            .document
            .as_ref()
            .filter(|d| d.own_workspace)
            .map(|d| {
                let p = Project::open(&d.root)?;
                if p.config.project.id != d.id || !same_folder(p.game(None)?.root(), game.root()) {
                    return Err(Error::InvalidArgument(tr("layers.changed").into()));
                }
                Ok(p)
            })
            .transpose()?;
        let ws = self
            .workspace
            .as_deref()
            .map(|dir| {
                if Workspace::exists(dir) {
                    Workspace::open_read_only(dir)
                } else {
                    Workspace::for_game(game, Some(dir))
                }
            })
            .transpose()?;
        let profile = match (project.as_ref(), settings, use_profile) {
            (Some(p), Some(dir), true) => Profiles::load(p, &dir)?.active().cloned(),
            _ => None,
        };
        if use_profile && profile.is_none() {
            return Err(Error::InvalidArgument(tr("layers.no_profile").into()));
        }
        let layers = match &profile {
            Some(p) if game.is_database() => Layers::with_snapshot_mods(
                game,
                ws.as_ref(),
                project.as_ref(),
                &GameInstance::open(&p.installation)?,
                &p.mods,
            )?,
            Some(p) => {
                if !same_folder(game.root(), &p.installation) {
                    return Err(Error::InvalidArgument(tr("layers.changed").into()));
                }
                Layers::with_mods(game, ws.as_ref(), project.as_ref(), &p.mods)?
            }
            None => Layers::open(game, ws.as_ref(), project.as_ref())?,
        };
        let before = layers.base(&self.key)?;
        let after = layers.read(&self.key)?;
        let first_change = before
            .data
            .as_deref()
            .zip(after.data.as_deref())
            .and_then(|(a, b)| {
                a.iter()
                    .zip(b)
                    .position(|(x, y)| x != y)
                    .or_else(|| (a.len() != b.len()).then_some(a.len().min(b.len())))
            });
        Ok(Report {
            selection: self,
            base: Version::new(&before),
            result: Version::new(&after),
            removed_with: after.removed_with,
            contributors: after.contributors,
            conflicts: after.conflicts,
            world: scan_world
                .then(|| {
                    layers.world_overlaps_in(
                        project.as_ref().map_or(&[], |p| p.config.zones.as_slice()),
                    )
                })
                .transpose()?,
            profile: profile.map(|p| p.name),
            first_change,
        })
    }
}

impl BrowserApp {
    pub(super) fn inspect_layers(&mut self, key: ResourceKey, use_profile: bool) {
        self.inspect_layers_with(key, use_profile, false)
    }

    fn inspect_layers_with(&mut self, key: ResourceKey, use_profile: bool, scan_world: bool) {
        let (Some(game), Some(current)) = (self.base_game(), self.game.as_ref()) else {
            return;
        };
        let selection = Selection {
            game: Arc::downgrade(current),
            document: self.document.clone(),
            workspace: self.workspace_dir(),
            key,
        };
        let settings = self.store.dir.clone();
        if self
            .asset_layers
            .as_ref()
            .is_some_and(|r| r.selection.key != selection.key)
        {
            self.asset_layers = None;
        }
        self.run_task(
            tr("layers.title").to_owned(),
            Touches::Nothing,
            move || selection.read(&game, settings, use_profile, scan_world),
            |app, end| match end {
                Ended::Done(report) if report.selection.matches(app) => {
                    app.asset_layers = Some(report)
                }
                Ended::Failed(err) => app.notify(Level::Error, err),
                _ => {}
            },
        );
    }

    pub(super) fn layers_window(&mut self, ctx: &egui::Context) {
        let Some(report) = self.asset_layers.as_ref() else {
            return;
        };
        if !report.selection.matches(self) {
            self.asset_layers = None;
            return;
        }
        let mut open = true;
        let mut refresh = None;
        let mut scan = false;
        let mut jump = None;
        crate::app::theme::window(ctx, tr("layers.title"))
            .id(egui::Id::unique("asset-layers"))
            .default_width(550.)
            .open(&mut open)
            .vscroll(true)
            .show(ctx, |ui| {
                ui.monospace(report.selection.key.to_string());
                ui.weak(tr("layers.hint"));
                if let Some(profile) = &report.profile {
                    ui.strong(trf("layers.profile", &[("name", profile)]));
                } else {
                    ui.strong(tr(if self.offline() {
                        "layers.offline"
                    } else {
                        "layers.enabled"
                    }));
                }
                ui.columns(2, |cols| {
                    report.base.ui(&mut cols[0], tr("layers.base"));
                    report.result.ui(&mut cols[1], tr("layers.result"));
                });
                if let Some(offset) = report.first_change {
                    ui.label(trf(
                        "layers.offset",
                        &[("offset", &format!("0x{offset:X}"))],
                    ));
                } else if report.base.bytes.is_some() && report.result.bytes.is_some() {
                    ui.label(tr("layers.equal"));
                }
                if let Some(key) = &report.removed_with {
                    ui.label(trf("layers.pair", &[("key", key)]));
                }
                if !report.contributors.is_empty() {
                    ui.strong(tr("layers.order"));
                    ui.monospace(report.contributors.join(" → "));
                }
                for conflict in &report.conflicts {
                    ui.separator();
                    let label = if conflict.same_data {
                        "layers.same"
                    } else if conflict.patch || conflict.settled_by.is_some() {
                        "layers.patch"
                    } else {
                        "layers.overlap"
                    };
                    ui.strong(tr(label));
                    ui.monospace(conflict.mods.join(" → "));
                    if let Some(id) = &conflict.settled_by {
                        ui.label(trf("layers.settled", &[("id", id)]));
                    }
                    if !conflict.removed_by.is_empty() {
                        ui.label(trf(
                            "layers.deleted_by",
                            &[("ids", &conflict.removed_by.join(", "))],
                        ));
                    }
                    if !conflict.elements.is_empty() {
                        ui.collapsing(
                            trf("layers.fields", &[("count", &conflict.elements.len())]),
                            |ui| {
                                for field in conflict.elements.iter().take(100) {
                                    ui.label(field);
                                }
                            },
                        );
                    }
                }
                ui.separator();
                if let Some(world) = &report.world {
                    jump = overlaps::show(ui, world);
                    ui.separator();
                }
                ui.add_enabled_ui(self.job.is_none() && !self.mods.is_writing(), |ui| {
                    ui.horizontal_wrapped(|ui| {
                        if ui
                            .button(tr("world_overlap.check"))
                            .on_hover_text(tr("world_overlap.scope"))
                            .clicked()
                        {
                            refresh = Some(report.profile.is_some());
                            scan = true;
                        }
                        if ui.button(tr("unique.refresh")).clicked() {
                            refresh = Some(report.profile.is_some());
                        }
                        if self.project_root().is_some() && self.store.dir.is_some() {
                            if report.profile.is_some() {
                                if ui.button(tr("layers.without")).clicked() {
                                    refresh = Some(false);
                                }
                            } else if ui.button(tr("layers.with")).clicked() {
                                refresh = Some(true);
                            }
                        }
                    });
                });
            });
        if !open {
            self.asset_layers = None;
        } else if let Some(key) = jump {
            self.inspect_layers(key, report.profile.is_some());
        } else if let Some(use_profile) = refresh {
            self.inspect_layers_with(report.selection.key.clone(), use_profile, scan);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::asset_tab::AssetCmd;
    use crate::app::shell_tests::{fixture, frame_of, seen};
    use doctor_toolkit::play::profiles::TestProfile;

    #[test]
    fn report_shows_only_saved_edits_and_is_dismissed_on_game_switch() {
        let mut f = fixture("layers-view");
        let loc = f.strings();
        let key = f.app.key_of(loc).unwrap();
        f.record_text(loc, 0, "saved");
        let draft = f.type_in_tab("pending");
        let before = f.labels();
        f.app.asset_cmd(loc, AssetCmd::Layers, &f.ctx);
        f.wait();
        let report = f.app.asset_layers.as_ref().unwrap();
        assert_eq!(report.result.origin, Origin::Workspace);
        assert!(report.first_change.is_some());
        assert_eq!(report.base.origin, Origin::Installation);
        let saved = f
            .app
            .workspace
            .as_ref()
            .unwrap()
            .data(&key)
            .unwrap()
            .unwrap();
        assert_eq!(report.result.bytes.as_ref().unwrap().1, sha256_hex(&saved));
        f.frame();
        let shown = frame_of(&f.ctx, &mut f.app, vec![], egui::vec2(740., 480.));
        assert!(!seen(&shown, tr("layers.workspace")).is_empty());
        assert_eq!(f.labels(), before);
        assert!(f.unsaved(draft));
        // Closing the old game (with the normal discard prompt handled by
        // another test) invalidates the report even if the same key exists.
        f.app.game = None;
        f.frame();
        assert!(f.app.asset_layers.is_none());
    }

    #[test]
    fn active_profile_is_only_used_on_request_and_does_not_change_the_project() {
        let mut f = fixture("layers-profile");
        let settings = f.base.join("settings");
        f.app.store.dir = Some(settings.clone());
        let root = f.base.join("first");
        f.app.new_document(&root, false, &f.ctx).unwrap();
        let loc = f.strings();
        let key = f.app.key_of(loc).unwrap();
        f.record_text(loc, 0, "project");
        let p = Project::open(&root).unwrap();
        let mut profiles = Profiles::load(&p, &settings).unwrap();
        profiles.add(TestProfile {
            story: None,
            name: "Тест".into(),
            installation: f.game_dir(),
            mods: vec![],
            start: Default::default(),
        });
        profiles.save().unwrap();
        let before = f.labels();
        for active in [false, true, false] {
            f.app.inspect_layers(key.clone(), active);
            f.wait();
            let report = f.app.asset_layers.as_ref().unwrap();
            assert_eq!(report.profile.as_deref(), active.then_some("Тест"));
            assert_eq!(
                report.result.origin,
                Origin::Project(p.config.project.id.clone())
            );
            assert_eq!(f.labels(), before);
        }
    }
}
