//! One ordinary, optional mod per city. Preview and packaging run in the same
//! worker as file installs. Neither operation deploys mods into game files.

mod ui;

pub(crate) use ui::profile_details;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::level::quality::CITIES;
use doctor_toolkit::mods::{InstalledMod, ModManager, version::parse_version};
use doctor_toolkit::world_settings::{self, Report, Request};

use crate::dialogs::Dialog;
use crate::i18n::{tr, trf, trn};
use crate::{JobKind, ModsPanel, Outcome, Progress};

#[derive(PartialEq, Eq, Debug)]
struct Profile {
    request: Request,
    version: String,
    installed: u64,
    enabled: bool,
}

fn recipe(m: &InstalledMod) -> Option<Request> {
    if m.problem.is_some() || m.workspace.is_some() {
        return None;
    }
    world_settings::installed_request(m.package())
}

impl Profile {
    /// A matching id alone does not make an unrelated mod safe to update.
    fn read(manager: &ModManager, city: &str) -> Result<Option<Self>, String> {
        let id = world_settings::mod_id(city).map_err(|e| e.to_string())?;
        let Some(m) = manager.get(&id) else {
            return Ok(None);
        };
        if let Some(request) = recipe(m)
            && request.city == city
        {
            return Ok(Some(Self {
                request,
                version: m.manifest.version.clone(),
                installed: m.installed,
                enabled: m.enabled,
            }));
        }
        Err(trf(
            "player_world.occupied",
            &[("id", &id), ("name", &m.manifest.name)],
        ))
    }
}

fn next_version(previous: Option<&str>) -> Result<String, String> {
    let Some(previous) = previous else {
        return Ok("1.0.0".to_owned());
    };
    let version = parse_version(previous).map_err(|e| e.to_string())?;
    let patch = version
        .patch
        .checked_add(1)
        .ok_or_else(|| tr("player_world.version").to_owned())?;
    Ok(format!("{}.{}.{patch}", version.major, version.minor))
}

struct Draft {
    existing: Result<Option<Profile>, String>,
    request: Request,
}

impl Draft {
    fn new(manager: &ModManager, city: &str) -> Self {
        let existing = Profile::read(manager, city);
        let request = match &existing {
            Ok(Some(p)) => p.request.clone(),
            _ => Request {
                city: city.to_owned(),
                ..Default::default()
            },
        };
        Self { existing, request }
    }

    fn check(&self, manager: &ModManager) -> Result<(), String> {
        let profile = Profile::read(manager, &self.request.city)?;
        if self.existing.as_ref().ok() != Some(&profile) {
            return Err(tr("player_world.stale").to_owned());
        }
        Ok(())
    }

    fn version(&self) -> Result<String, String> {
        next_version(
            self.existing
                .as_ref()
                .map_err(Clone::clone)?
                .as_ref()
                .map(|p| p.version.as_str()),
        )
    }
}

pub(crate) struct Window {
    city: usize,
    drafts: [Draft; CITIES.len()],
    report: Option<Report>,
    error: Option<String>,
}

enum Action {
    Close,
    Restore,
    Toggle(String, bool),
    Preview,
    Install,
}

impl Window {
    fn new(manager: &ModManager, selected: Option<&str>) -> Box<Self> {
        let city = CITIES
            .iter()
            .position(|city| {
                world_settings::mod_id(city).is_ok_and(|id| Some(id.as_str()) == selected)
            })
            .unwrap_or(0);
        Box::new(Self {
            city,
            drafts: CITIES.map(|city| Draft::new(manager, city)),
            report: None,
            error: None,
        })
    }

    fn install(
        &self,
        game: &GameInstance,
        manager: &mut ModManager,
        work: &Progress,
    ) -> Result<Outcome, String> {
        let draft = &self.drafts[self.city];
        let report = self
            .report
            .as_ref()
            .filter(|r| r.request == draft.request && r.resources != 0)
            .ok_or_else(|| tr("player_world.stale").to_owned())?;
        let version = draft.version()?;
        let id = world_settings::mod_id(&draft.request.city).map_err(|e| e.to_string())?;
        let dir = tempfile::tempdir().map_err(|e| e.to_string())?;
        let zip = dir.path().join(format!("{id}-{version}.zip"));
        world_settings::build(game, report, &version, &zip).map_err(|e| e.to_string())?;
        if work.is_cancelled() {
            return Err(tr("player_world.cancelled").to_owned());
        }
        // Preserve the registry snapshot from the start of this job. The
        // manager compares it under the install lock after building the ZIP.
        let installed = manager
            .install_file_if_current(game, &zip, true)
            .map_err(|e| e.to_string())?;
        let enabled = manager.get(&installed.id).is_some_and(|m| m.enabled);
        let mut lines = vec![
            trf(
                "player_world.installed",
                &[("name", &installed.name), ("version", &version)],
            ),
            tr(if enabled {
                "player_world.play"
            } else {
                "player_world.disabled"
            })
            .to_owned(),
        ];
        if !installed.issues.is_empty() {
            lines.push(trn(
                "mods.misfit_resources",
                installed.issues.len() as u64,
                &[],
            ));
        }
        lines.extend(installed.warnings);
        Ok(Outcome {
            warning: lines.len() > 2,
            message: lines.join("\n"),
            select: Some(installed.id),
            ..Default::default()
        })
    }

    fn run(
        &mut self,
        game: &GameInstance,
        manager: &mut ModManager,
        work: &Progress,
        install: bool,
    ) -> Result<Option<Outcome>, String> {
        let draft = &self.drafts[self.city];
        draft.check(manager)?;
        if install {
            return self.install(game, manager, work).map(Some);
        }
        self.report =
            Some(world_settings::preview(game, &draft.request).map_err(|e| e.to_string())?);
        Ok(None)
    }

    fn process(
        mut self: Box<Self>,
        game: &GameInstance,
        manager: &mut ModManager,
        work: &Progress,
        install: bool,
    ) -> Outcome {
        self.error = None;
        let result = self.run(game, manager, work, install);
        match result {
            Ok(Some(outcome)) => return outcome,
            _ if work.is_cancelled() => self.error = Some(tr("player_world.cancelled").to_owned()),
            Err(error) => self.error = Some(error),
            Ok(None) => {}
        }
        if self.error.is_some() {
            self.report = None;
        }
        Outcome {
            world: Some(self),
            ..Default::default()
        }
    }
}

impl ModsPanel {
    /// Open the shared city settings window in the standalone manager or editor.
    pub fn open_world_settings(&mut self) {
        if let Some(manager) = &self.manager
            && self.dialog.is_none()
        {
            self.dialog = Some(Dialog::World(Window::new(
                manager,
                self.selected.as_deref(),
            )));
        }
    }

    pub(crate) fn world_dialog(&mut self, ctx: &egui::Context, mut window: Box<Window>) {
        let restore = self.has_written() || !self.overview.workspace_held.is_empty();
        let action = window.show(ctx, restore, self.write_lock.as_deref());
        match action {
            None => self.dialog = Some(Dialog::World(window)),
            Some(Action::Close) => {}
            Some(Action::Restore) => self.ask_restore(),
            Some(Action::Toggle(id, on)) => self.set_enabled(ctx, &id, on),
            Some(action @ (Action::Preview | Action::Install)) => {
                let install = matches!(action, Action::Install);
                let label = tr(if install {
                    "player_world.installing"
                } else {
                    "player_world.reading"
                });
                self.run_job(
                    ctx,
                    label,
                    false,
                    JobKind::Installing,
                    move |game, manager, work| Ok(window.process(game, manager, work, install)),
                );
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::testing;

    #[test]
    fn updates_increment_only_the_patch() {
        assert_eq!(next_version(None).unwrap(), "1.0.0");
        assert_eq!(next_version(Some("1.2")).unwrap(), "1.2.1");
        assert_eq!(next_version(Some("3.9.4-rc.2")).unwrap(), "3.9.5");
        assert!(next_version(Some("broken")).is_err());
        assert!(next_version(Some("1.0.18446744073709551615")).is_err());
    }

    #[test]
    fn unavailable_city_and_missing_preview_keep_the_draft_and_install_nothing() {
        let temp = tempfile::tempdir().unwrap();
        testing::write_game(temp.path()).unwrap();
        let game = GameInstance::open(temp.path()).unwrap();
        let mut manager = ModManager::open(&game).unwrap();
        let selected = world_settings::mod_id(CITIES[2]).unwrap();
        let mut window = Window::new(&manager, Some(&selected));
        assert_eq!(window.city, 2);
        window.drafts[2].request.cars = Some(7);
        let work = Progress::new();
        for install in [false, true] {
            let outcome = window.process(&game, &mut manager, &work, install);
            window = outcome.world.unwrap();
            assert!(window.report.is_none());
            assert!(window.error.is_some());
            assert_eq!(window.drafts[2].request.cars, Some(7));
            assert_eq!(window.drafts[1].request.cars, None);
            assert!(manager.mods().is_empty());
            assert!(!manager.has_written());
        }
    }

    #[test]
    #[ignore = "requires a clean PC installation in DOCTOR_TOOLKIT_TEST_GAME"]
    fn city_mod_install_update_export_and_rollback_on_copy() {
        use doctor_toolkit::level::quality::Preset;
        use doctor_toolkit::workspace::store::sha256_hex;
        use std::fs;

        let city = CITIES[0];
        let source =
            GameInstance::open(std::env::var_os("DOCTOR_TOOLKIT_TEST_GAME").unwrap()).unwrap();
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let mut originals = Vec::new();
        // Keep only Queens, its local traffic managers and streams carrying
        // district limits. Large unrelated meshes need not be copied.
        let local = format!("{city}/local");
        let child = format!("{local}/");
        for (index, stream) in source.streams().iter().enumerate() {
            let name = stream.stream_name();
            if name != city && name != local {
                if !name.starts_with(&child) {
                    continue;
                }
                let file = source.open_stream(index).unwrap();
                let has_region = file.layout().resources.iter().enumerate().any(|(i, r)| {
                    r.header.type_id == doctor_toolkit::create::TYPE_SIMGROUP
                        && doctor_toolkit::resource::simgroup::SimGroup::parse(
                            &file.resource_data(i).unwrap(),
                        )
                        .unwrap()
                        .objects
                        .iter()
                        .any(|o| doctor_toolkit::car::density::is_region(o.class))
                });
                if !has_region {
                    continue;
                }
            }
            let path = root.join(format!("{name}.str"));
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::copy(&stream.path, &path).unwrap();
            originals.push((sha256_hex(&fs::read(&path).unwrap()), path));
        }
        fs::copy(
            source.root().join("godfather2.exe"),
            root.join("godfather2.exe"),
        )
        .unwrap();
        // Never open a registry or workspace on the supplied installation.
        let game = GameInstance::open(root).unwrap();
        let mut manager = ModManager::open(&game).unwrap();
        let id = world_settings::mod_id(city).unwrap();
        let mut window = Window::new(&manager, None);
        let first = Request {
            city: city.to_string(),
            quality: Some(Preset::Economy.settings(city)),
            cars: Some(5),
            pedestrians: Some(8),
            range_percent: Some(90),
        };
        window.drafts[0].request = first.clone();
        let work = Progress::new();
        assert!(
            window
                .run(&game, &mut manager, &work, false)
                .unwrap()
                .is_none()
        );
        let report = window.report.as_ref().unwrap();
        assert!(report.resources > 0);
        assert!(manager.mods().is_empty());
        // A proposal can only install exactly what the player saw.
        window.drafts[0].request.cars = Some(6);
        assert!(window.install(&game, &mut manager, &work).is_err());
        window.drafts[0].request = first.clone();
        window.install(&game, &mut manager, &work).unwrap();
        let installed = Profile::read(&manager, city).unwrap().unwrap();
        assert_eq!(installed.version, "1.0.0");
        let text = profile_details(manager.get(&id).unwrap()).unwrap();
        assert!(text.contains("90 %") && text.contains("22 / 18 / 8"));
        assert!(!text.contains('{'));
        assert_eq!(installed.request, first);
        assert!(installed.enabled);

        let backup = root.join("original-profile.zip");
        manager.export(&id, &backup).unwrap();
        manager.set_enabled(&id, false).unwrap();
        let mut update = Window::new(&manager, Some(&id));
        assert_eq!(update.drafts[0].request, first);
        update.drafts[0].request.pedestrians = Some(11);
        assert!(
            update
                .run(&game, &mut manager, &work, false)
                .unwrap()
                .is_none()
        );
        update.install(&game, &mut manager, &work).unwrap();
        let next = Profile::read(&manager, city).unwrap().unwrap();
        assert_eq!(next.version, "1.0.1");
        assert_eq!(next.request.pedestrians, Some(11));
        assert!(!next.enabled);
        assert_eq!(manager.mods().len(), 1);
        manager.install_file(&game, &backup, true).unwrap();
        assert_eq!(
            Profile::read(&manager, city).unwrap().unwrap().request,
            first
        );
        assert!(!manager.has_written());
        for (digest, path) in originals {
            assert_eq!(
                sha256_hex(&fs::read(&path).unwrap()),
                digest,
                "{}",
                path.display()
            );
        }
    }
}
