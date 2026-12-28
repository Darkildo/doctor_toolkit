//! Project-specific play configuration. Editing a profile never changes
//! global Play options, the active game or the installed mod registry.
mod builds;
mod pipeline;
mod preparation;
mod rebase;
mod sessions;
mod space;
mod story;
mod timing;

use builds::Builds;
use doctor_toolkit::play::profiles::{StorageOptions, restore::Archive};
use preparation::Preparation;
pub(super) use sessions::Observation;
use sessions::{Goal, Plan, SavedRuns};
use space::SpacePlan;
pub(in crate::app) use timing::Timing;

use super::{
    BrowserApp, Ended, GameInstance, LaunchMethod, Level, PathBuf, Touches,
    diagnostic::{copy, method_for},
    play, tr, trf,
};
use crate::app::{gametab, shell::Phase};
use doctor_toolkit::{
    Error, Result,
    play::profiles::{AvailableMod, Profiles, Review, TestProfile},
    project::Project,
};
use std::path::Path;

pub(super) struct Panel {
    project: Project,
    settings: PathBuf,
    profiles: Profiles,
    runs: SavedRuns,
    builds: Builds,
    available: Option<(PathBuf, Vec<AvailableMod>)>,
    review: Option<Checked>,
    rebase: Option<Box<rebase::Decisions>>,
    preparation: Option<Preparation>,
    cancelled: bool,
    levels: Vec<String>,
    story: story::Setup,
    error: Option<String>,
    dirty: bool,
    /// The profile the window made by itself, and the storage options then:
    /// nothing is lost with them.
    made: Option<(TestProfile, StorageOptions)>,
    closing: bool,
}

struct Checked {
    plan: Plan,
    profile: TestProfile,
    storage: StorageOptions,
    space: SpacePlan,
    inventory: copy::Inventory,
    method: LaunchMethod,
}

enum Action {
    Refresh,
    CompareBase,
    ApplyBase,
    CancelBase,
    Recheck,
    Repeat,
    Restore(String),
    Confirm(String),
    Clear,
    InspectCache,
    ClearCache,
    ForgetCache,
    /// Lists the build archives, after removing the one with this name.
    Builds(Option<String>),
    Save,
    Check,
    Run,
    Close,
}

impl Panel {
    fn new(
        project: Project,
        settings: PathBuf,
        game: &GameInstance,
        initial: play::start::StartOptions,
    ) -> Result<Self> {
        let profiles = Profiles::load(&project, &settings)?;
        let mut panel = Self {
            project,
            settings,
            profiles,
            runs: SavedRuns::default(),
            builds: Builds::default(),
            story: story::Setup::default(),
            available: None,
            review: None,
            rebase: None,
            preparation: None,
            cancelled: false,
            levels: play::start::level_streams(game),
            error: None,
            dirty: false,
            made: None,
            closing: false,
        };
        if panel.profiles.active().is_none() {
            panel.add(Some(initial));
            panel.made = (panel.profiles.active().cloned()).map(|p| (p, panel.profiles.storage()));
        }
        panel.reload_runs();
        Ok(panel)
    }

    fn add(&mut self, initial: Option<play::start::StartOptions>) {
        let number = (1..)
            .find(|i| {
                !self
                    .profiles
                    .list()
                    .iter()
                    .any(|p| p.name == format!("{} {i}", tr("profiles.profile")))
            })
            .unwrap();
        let name = format!("{} {number}", tr("profiles.profile"));
        let mut profile = self
            .profiles
            .active()
            .cloned()
            .unwrap_or_else(|| TestProfile {
                story: None,
                name: String::new(),
                installation: if self.project.config.game.database_sha256.is_empty() {
                    self.project.game_path().unwrap_or_default()
                } else {
                    PathBuf::new()
                },
                mods: Vec::new(),
                start: initial.unwrap_or_default(),
            });
        profile.name = name;
        if let Some(binding) = &mut profile.story {
            binding.live = Default::default();
        }
        self.profiles.add(profile);
        self.story = Default::default();
        self.dirty = true;
    }

    fn remove(&mut self) {
        self.profiles.remove_active();
        self.story = Default::default();
        self.dirty = true;
        self.builds.deleted = true;
    }

    fn save(&mut self) -> Result<()> {
        self.profiles.save()?;
        self.dirty = false;
        self.reload_runs();
        self.error = None;
        Ok(())
    }

    /// Whether the user changed something that is not saved.
    fn edited(&self) -> bool {
        let as_made = self.made.as_ref().is_some_and(|(profile, storage)| {
            self.profiles.list() == std::slice::from_ref(profile)
                && self.profiles.storage() == *storage
        });
        self.dirty && !as_made
    }

    fn selected(&self) -> Option<&TestProfile> {
        self.profiles.active()
    }

    fn path(&self) -> Option<&Path> {
        self.selected()
            .map(|p| p.installation.as_path())
            .filter(|p| !p.as_os_str().is_empty())
    }

    fn mods_ui(ui: &mut egui::Ui, profile: &mut TestProfile, available: &[AvailableMod]) {
        ui.strong(tr("profiles.order"));
        let mut remove = None;
        for (i, id) in profile.mods.iter().enumerate() {
            ui.push_id(i, |ui| {
                ui.horizontal_wrapped(|ui| {
                    if ui
                        .add_enabled(i > 0, egui::Button::new("↑"))
                        .on_hover_text(tr("profiles.up"))
                        .clicked()
                    {
                        remove = Some((i, Some(i - 1)));
                    }
                    if ui
                        .add_enabled(i + 1 < profile.mods.len(), egui::Button::new("↓"))
                        .on_hover_text(tr("profiles.down"))
                        .clicked()
                    {
                        remove = Some((i, Some(i + 1)));
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text(tr("profiles.exclude"))
                        .clicked()
                    {
                        remove = Some((i, None));
                    }
                    ui.label(format!("{} · {id}", i + 1));
                    if let Some(item) = available.iter().find(|m| m.id == *id && m.available) {
                        ui.weak(format!("{} {}", item.name, item.version));
                    } else {
                        ui.colored_label(
                            doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                            tr("profiles.missing"),
                        );
                    }
                });
            });
        }
        if let Some((i, to)) = remove {
            if let Some(j) = to {
                profile.mods.swap(i, j);
            } else {
                profile.mods.remove(i);
            }
        }
        ui.weak(tr("profiles.project_last"));
        if available.is_empty() {
            ui.weak(tr("profiles.empty"));
            return;
        }
        egui::ScrollArea::vertical()
            .id_salt("profile-mods")
            .max_height(136.)
            .show(ui, |ui| {
                for item in available {
                    let mut selected = profile.mods.contains(&item.id);
                    let label = format!("{} {} · {}", item.name, item.version, item.id);
                    if ui
                        .add_enabled(item.available, egui::Checkbox::new(&mut selected, label))
                        .on_disabled_hover_text(tr("profiles.missing"))
                        .changed()
                    {
                        if selected {
                            profile.mods.push(item.id.clone());
                        } else {
                            profile.mods.retain(|id| id != &item.id);
                        }
                    }
                }
            });
    }

    fn form(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) -> Option<Action> {
        let mut action = None;
        ui.label(self.project.config.project.name.as_str());
        ui.weak(tr("profiles.hint"));
        let mut index = self.profiles.selected();
        ui.horizontal_wrapped(|ui| {
            if let Some(profile) = self.selected() {
                egui::ComboBox::from_id_salt("profile")
                    .selected_text(&profile.name)
                    .show_ui(ui, |ui| {
                        for (i, item) in self.profiles.list().iter().enumerate() {
                            ui.selectable_value(&mut index, i, &item.name);
                        }
                    });
            }
            if ui.button(tr("profiles.add")).clicked() {
                self.add(None);
                index = self.profiles.selected();
            }
            if self.selected().is_some() && ui.button(tr("profiles.remove")).clicked() {
                self.remove();
                index = self.profiles.selected();
                action = Some(Action::Refresh);
            }
        });
        if index != self.profiles.selected() {
            self.profiles.select(index);
            self.story = Default::default();
            self.dirty = true;
            action = Some(Action::Refresh);
        }
        if let Some(profile) = self.profiles.active_mut() {
            let before = profile.clone();
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("profiles.name"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut profile.name).char_limit(80));
            });
            ui.separator();
            ui.horizontal_wrapped(|ui| {
                if ui.button(tr("profiles.install")).clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title(tr("profiles.install"))
                        .pick_folder()
                {
                    profile.installation = path;
                    self.story = Default::default();
                    action = Some(Action::Refresh);
                }
                if !profile.installation.as_os_str().is_empty() {
                    ui.label(profile.installation.display().to_string());
                    if ui.small_button(tr("profiles.refresh")).clicked() {
                        action = Some(Action::Refresh);
                    }
                }
            });
            if let Some((_, items)) = &self
                .available
                .as_ref()
                .filter(|(dir, _)| dir == &profile.installation)
            {
                Self::mods_ui(ui, profile, items);
            }
            ui.separator();
            let stream = profile.start.streams.first().cloned();
            let points = stream.as_deref().and_then(|s| app.spawns(s)).cloned();
            if gametab::start_editor(
                ui,
                &mut profile.start,
                None,
                &self.levels,
                points.as_ref(),
                &Ok(String::new()),
            ) && let Some(stream) = stream
            {
                app.play.spawns.remove(&stream);
            }
            story::camera(ui, app, profile);
            if let Some(binding) = &profile.story {
                if binding.live.enabled {
                    ui.strong(tr("story.live_active"));
                }
                ui.label(trf(
                    "story.active",
                    &[(
                        "name",
                        &binding
                            .resume
                            .as_ref()
                            .map(|p| p.name.as_str())
                            .unwrap_or_else(|| tr("story.manual")),
                    )],
                ));
            }
            ui.collapsing(tr("story.title"), |ui| {
                self.story.ui(ui, app, profile);
            });
            self.dirty |= *profile != before;
        }
        ui.separator();
        let validation = self.profiles.validate().err();
        if let Some(error) = &validation {
            let message = if self
                .profiles
                .list()
                .iter()
                .any(|p| p.installation.as_os_str().is_empty())
            {
                tr("profiles.choose_first").to_owned()
            } else {
                error.to_string()
            };
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                message,
            );
        }
        let drafts = !app.unsaved_documents().is_empty();
        if let Some(next) = self.storage_ui(ui, app.profile_ready() && !drafts) {
            action = Some(next);
        }
        if !self.dirty
            && let Some(next) = self.builds.ui(ui)
        {
            action = Some(next);
        }
        if drafts {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                tr("profiles.drafts"),
            );
        }
        if !self.project.config.game.database_sha256.is_empty()
            && let Some(profile) = self.selected()
        {
            let offline = profile.installation.as_os_str().is_empty() && profile.mods.is_empty();
            if ui
                .add_enabled(
                    !drafts && app.profile_ready() && (offline || !self.dirty),
                    egui::Button::new(tr("profile_rebase.title")),
                )
                .on_disabled_hover_text(tr("profile_rebase.save"))
                .clicked()
            {
                action = Some(Action::CompareBase);
            }
        }
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    validation.is_none() && self.dirty,
                    egui::Button::new(tr("profiles.save")),
                )
                .clicked()
            {
                action = Some(Action::Save);
            }
            if ui
                .add_enabled(
                    validation.is_none()
                        && self.selected().is_some()
                        && !drafts
                        && app.profile_ready(),
                    egui::Button::new(tr("profiles.check")),
                )
                .clicked()
            {
                action = Some(Action::Check);
            }
        });
        action
    }

    fn ui(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) -> Option<Action> {
        if let Some(error) = &self.error {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                error,
            );
        } else if self.cancelled {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                tr("preparation.cancelled"),
            );
        }
        if self.closing {
            ui.label(tr("profiles.discard"));
            return ui
                .horizontal_wrapped(|ui| {
                    if ui.button(tr("profiles.leave")).clicked() {
                        return Some(Action::Close);
                    }
                    if ui.button(tr("wizard.cancel")).clicked() {
                        self.closing = false;
                    }
                    None
                })
                .inner;
        }
        let ready = app.profile_ready() && app.unsaved_documents().is_empty();
        if let Some(rebase) = &mut self.rebase {
            return rebase.ui(ui, ready);
        }
        if self.review.is_none()
            && (self.error.is_some() || self.cancelled)
            && !self.dirty
            && self.selected().is_some()
            && ready
        {
            if ui.button(tr("preparation.recheck")).clicked() {
                return Some(Action::Recheck);
            }
            ui.weak(tr("preparation.recover"));
        }
        if let Some(checked) = self.review.as_ref() {
            let profile = &checked.profile;
            if matches!(checked.plan, Plan::Restore(..)) {
                ui.colored_label(
                    doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                    tr("pipeline.restoring"),
                );
            }
            ui.strong(&profile.name);
            ui.label(profile.installation.display().to_string());
            ui.label(tr("profiles.order"));
            for (i, id) in profile.mods.iter().enumerate() {
                ui.monospace(format!("{} · {id}", i + 1));
            }
            ui.label(format!("→ {}", self.project.config.project.name));
            ui.label(gametab::describe_start(&profile.start, None));
            ui.label(checked.method.describe());
            checked.space.ui(ui, &self.settings);
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::WARN),
                tr("profiles.limits"),
            );
            let missing = checked.space.shortage();
            if let Some(message) = &missing {
                if self.error.as_ref() != Some(message) {
                    ui.colored_label(
                        doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                        message,
                    );
                }
                ui.label(tr("preparation.cleanup"));
                if ui
                    .add_enabled(ready, egui::Button::new(tr("preparation.recheck")))
                    .clicked()
                {
                    return Some(Action::Recheck);
                }
            }
            if !ready {
                ui.colored_label(
                    doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                    tr("diagnostic.stale"),
                );
            }
            if ui
                .add_enabled(
                    ready && missing.is_none(),
                    egui::Button::new(tr("diagnostic.start")),
                )
                .clicked()
            {
                return Some(Action::Run);
            }
            if ui.button(tr("content.back")).clicked() {
                self.review = None;
                self.error = None;
            }
            None
        } else {
            self.form(ui, app)
        }
    }
}

impl super::PlayState {
    /// The name of the selected test profile when leaving the project would
    /// lose edits of the profiles.
    pub(in crate::app) fn edited_profiles(&self) -> Option<String> {
        let panel = self.profiles.as_ref().filter(|p| p.edited())?;
        let name = panel.selected().map_or("", |p| p.name.as_str());
        Some(format!("{} · {name}", tr("profiles.title")))
    }

    pub(in crate::app) fn discard_profiles(&mut self) {
        self.profiles = None;
    }
}

impl BrowserApp {
    pub(in crate::app) fn save_profiles(&mut self) -> std::result::Result<(), String> {
        match self.play.profiles.as_mut() {
            Some(panel) => panel.save().map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    pub(in crate::app) fn profile_ready(&self) -> bool {
        self.project_root().is_some()
            && self.job.is_none()
            && !self.tasks.quit
            && !self.play.launched()
            && self.play.running.is_empty()
            && !self.mods.is_busy()
            && !self.play.tasks.iter().any(|t| t.writes_game)
    }

    pub(in crate::app) fn open_profiles(&mut self) {
        if self.play.profiles.is_some() {
            return;
        }
        let (Some(root), Some(game)) = (self.project_root(), self.game.as_ref()) else {
            return;
        };
        let Some(settings) = self.store.dir.clone() else {
            self.notify(Level::Warning, tr("profiles.unavailable").into());
            return;
        };
        let mut initial = self.settings.game(game.root()).play.start;
        if gametab::start_problem(&initial).is_some() {
            initial = Default::default();
        }
        match Project::open_outline(&root).and_then(|p| Panel::new(p, settings, game, initial)) {
            Ok(panel) => {
                self.play.profiles = Some(panel);
                self.refresh_profile_mods();
            }
            Err(error) => self.notify(Level::Error, error.to_string()),
        }
    }

    pub(super) fn profiles_window(&mut self, ctx: &egui::Context) {
        let Some(mut panel) = self.play.profiles.take() else {
            return;
        };
        if self.project_root().as_deref() != Some(panel.project.root()) {
            return;
        }
        let mut open = true;
        let mut action = None;
        let busy =
            self.job.is_some() && (panel.preparation.is_some() || self.play.timing.preparing());
        let mut window = crate::app::theme::window(ctx, tr("profiles.title"))
            .default_width(550.)
            .default_height(580.)
            .vscroll(true);
        if !busy {
            window = window.open(&mut open);
        }
        window.show(ctx, |ui| {
            if busy && let Some(job) = &self.job {
                panel.progress(ui, job);
            } else {
                ui.add_enabled_ui(self.job.is_none(), |ui| action = panel.ui(ui, self));
            }
        });
        if matches!(action, Some(Action::Close)) || !open && (!panel.dirty || panel.closing) {
            return;
        }
        if !open {
            panel.closing = true;
        }
        self.play.profiles = Some(panel);
        match action {
            Some(Action::CompareBase) => self.rebase_profile(false),
            Some(Action::ApplyBase) => self.rebase_profile(true),
            Some(Action::CancelBase) => self.play.profiles.as_mut().unwrap().rebase = None,
            Some(Action::Refresh) => self.refresh_profile_mods(),
            Some(Action::Recheck) => {
                let previous = self.play.profiles.as_mut().and_then(|p| p.review.take());
                let goal = match previous.map(|review| review.plan) {
                    Some(Plan::Restore(_, build)) => Goal::Restore(build.id),
                    _ => Goal::Review,
                };
                self.check_for_launch(goal);
            }
            Some(Action::Repeat) => self.check_for_launch(Goal::Repeat),
            Some(Action::Restore(id)) => self.check_for_launch(Goal::Restore(id)),
            Some(
                action @ (Action::Confirm(_)
                | Action::Clear
                | Action::InspectCache
                | Action::ClearCache
                | Action::ForgetCache),
            ) => self.manage_storage(action),
            Some(Action::Builds(remove)) => self.stored_builds(remove, false),
            Some(Action::Run) => self.run_profile(),
            Some(Action::Save) => {
                self.save_profile_list();
            }
            Some(Action::Check) => {
                let panel = self.play.profiles.as_mut().unwrap();
                match panel.save() {
                    Ok(()) => self.check_profile(),
                    Err(error) => panel.error = Some(error.to_string()),
                }
            }
            _ => (),
        }
    }

    fn refresh_profile_mods(&mut self) {
        let Some(panel) = self.play.profiles.as_mut() else {
            return;
        };
        panel.available = None;
        panel.error = None;
        if panel.path().is_none() {
            return;
        }
        let profile = panel.selected().unwrap().clone();
        let id = panel.project.config.project.id.clone();
        let dir = profile.installation.clone();
        self.run_task(
            tr("profiles.refresh").into(),
            Touches::Nothing,
            move || profile.available_mods(&id),
            move |app, result| {
                if let Some(panel) = app.play.profiles.as_mut()
                    && panel.path() == Some(&dir)
                {
                    match result {
                        Ended::Done(items) => panel.available = Some((dir, items)),
                        Ended::Failed(error) => panel.error = Some(error),
                        Ended::Cancelled => (),
                    }
                }
            },
        );
    }

    fn profile_method(&self, installation: &Path) -> Option<LaunchMethod> {
        // A project stores a resolved path. The Play panel can still use
        // a Windows short name (or a directory alias) for the same game.
        // Never silently fall back to Auto when the configured launcher
        // is unsuitable for an isolated copy.
        let games = &self.settings.games;
        let settings = if let Some(exact) = games.get(installation.to_string_lossy().as_ref()) {
            Some(exact)
        } else if let Ok(path) = std::fs::canonicalize(installation) {
            let mut matching = games.iter().filter_map(|(name, settings)| {
                (std::fs::canonicalize(name).ok().as_ref() == Some(&path)).then_some(settings)
            });
            let first = matching.next();
            if let Some(first) = first
                && matching.any(|other| first.play.method != other.play.method)
            {
                return None;
            }
            first
        } else {
            None
        };
        match settings
            .map(|s| s.play.method.clone())
            .unwrap_or(LaunchMethod::Auto)
        {
            LaunchMethod::Auto => method_for(play::auto_method(installation, &self.installs())),
            method => method_for(method),
        }
    }

    fn check_profile(&mut self) {
        self.check_for_launch(Goal::Review);
    }

    fn check_for_launch(&mut self, goal: Goal) {
        if !self.profile_ready() || !self.unsaved_documents().is_empty() {
            self.play.timing.stop(&mut self.notes, Phase::Check, false);
            return;
        }
        let Some(panel) = self.play.profiles.as_ref() else {
            self.play.timing.stop(&mut self.notes, Phase::Check, false);
            return;
        };
        let Some(profile) = panel.selected().cloned() else {
            self.play.timing.stop(&mut self.notes, Phase::Check, false);
            return;
        };
        let method = match self.test_method(&profile) {
            Ok(method) => method,
            Err(error) => {
                self.profile_error(match error {
                    Error::InvalidArgument(message) => message,
                    error => error.to_string(),
                });
                return;
            }
        };
        let project = panel.project.clone();
        let settings = panel.settings.clone();
        let storage = panel.profiles.storage();
        let automatic = matches!(goal, Goal::Build | Goal::Repeat);
        let timing = self.play.timing.clone();
        self.profile_task(
            Preparation::Checking,
            move || {
                timing.measure(Phase::Check, || {
                    let saved = Profiles::load(&project, &settings)?;
                    if saved.active() != Some(&profile) || saved.storage() != storage {
                        return Err(Error::InvalidArgument(tr("diagnostic.stale").into()));
                    }
                    let game = GameInstance::open(&profile.installation)?;
                    story::verify(&profile)?;
                    let inventory = copy::Inventory::read(&game)?;
                    if !project.config.game.database_sha256.is_empty()
                        && let Some(db) = project.game(None)?.database()
                    {
                        inventory.check_snapshot(db)?;
                    }
                    let plan = Plan::check(
                        goal, &project, &settings, &profile, &method, &inventory, &saved,
                    )?;
                    let space = SpacePlan::read(
                        &inventory,
                        &plan,
                        story::storage(&profile, storage),
                        &project,
                        &settings,
                        &game,
                    )?;
                    Ok(Checked {
                        plan,
                        storage,
                        profile,
                        space,
                        inventory,
                        method,
                    })
                })
            },
            move |app, result| {
                app.play.timing.flush(&mut app.notes);
                match result {
                    Ended::Done(checked) => {
                        if let Some(panel) = app.play.profiles.as_mut()
                            && panel.selected() == Some(&checked.profile)
                            && !panel.dirty
                        {
                            for line in checked.space.lines() {
                                app.notes.metric(Phase::Check, line);
                            }
                            panel.error = None;
                            panel.review = Some(checked);
                            if automatic {
                                app.run_profile();
                            }
                        } else {
                            app.profile_error(tr("diagnostic.stale").into());
                        }
                    }
                    Ended::Failed(error) => app.profile_error(error),
                    Ended::Cancelled => app.play.timing.stop(&mut app.notes, Phase::Check, true),
                }
            },
        );
    }

    fn profile_error(&mut self, error: String) {
        self.play.timing.stop(&mut self.notes, Phase::Check, false);
        self.profile_failure(Phase::Check, error);
    }
    fn profile_failure(&mut self, phase: Phase, error: String) {
        if let Some(panel) = self.play.profiles.as_mut() {
            panel.error = Some(error.clone());
        }
        self.log_step(phase, Level::Error, error);
    }

    fn run_profile(&mut self) {
        if !self.profile_ready() || !self.unsaved_documents().is_empty() {
            self.play
                .timing
                .stop(&mut self.notes, Phase::Prepare, false);
            return;
        }
        let Some(panel) = self.play.profiles.as_mut() else {
            self.play
                .timing
                .stop(&mut self.notes, Phase::Prepare, false);
            return;
        };
        if let Some(missing) = panel
            .review
            .as_ref()
            .and_then(|review| review.space.shortage())
        {
            self.profile_error(missing);
            return;
        }
        let Some(checked) = panel.review.take() else {
            self.play
                .timing
                .stop(&mut self.notes, Phase::Prepare, false);
            return;
        };
        let project = panel.project.clone();
        let settings = panel.settings.clone();
        let list = panel.profiles.clone();
        let Checked {
            plan,
            storage,
            profile,
            inventory,
            space,
            method,
        } = checked;
        if self.test_method(&profile).ok().as_ref() != Some(&method) {
            self.profile_error(tr("diagnostic.stale").into());
            return;
        }
        let root = project.root().to_owned();
        let timing = self.play.timing.clone();
        let parent = space.parent.clone();
        self.profile_task(
            Preparation::Copying(space),
            move || {
                let current = || -> Result<()> {
                    let saved = Profiles::load(&project, &settings)?;
                    if saved.active() != Some(&profile)
                        || saved.storage() != storage
                        || !play::game_processes().is_empty()
                    {
                        return Err(Error::InvalidArgument(tr("diagnostic.stale").into()));
                    }
                    Ok(())
                };
                let (dir, lease) = timing.measure(Phase::Prepare, || {
                    current()?;
                    let game = GameInstance::open(&profile.installation)?;
                    let staged = if story::storage(&profile, storage).reuse {
                        let (dir, lease) = inventory.reuse(&game, &settings)?;
                        (dir, Some(lease))
                    } else {
                        (inventory.build(&game, &parent)?, None)
                    };
                    Ok::<_, Error>(staged)
                })?;
                let observation =
                    plan.stage(&dir, &inventory, list, &timing, &project, &settings)?;
                current()?;
                let target = story::verify(&profile)?;
                let live = story::prepare(&dir, &profile)?;
                Ok((dir, lease, profile, observation, target, live))
            },
            move |app, result| match result {
                Ended::Done((dir, lease, profile, observation, target, live)) => {
                    if app.project_root() != Some(root)
                        || !app.profile_ready()
                        || !app.unsaved_documents().is_empty()
                        || app.play.profiles.as_ref().and_then(Panel::selected) != Some(&profile)
                        || app.test_method(&profile).ok().as_ref() != Some(&method)
                    {
                        app.profile_error(tr("diagnostic.stale").into());
                        return;
                    }
                    app.play.timing.ready(&mut app.notes);
                    let timing = app.play.timing.clone();
                    let result = timing.measure(Phase::Launch, || match lease {
                        Some(lease) => app.start_cached(dir, profile.installation, method, lease),
                        None => app.start_copy(dir, profile.installation, method, true),
                    });
                    match result {
                        Ok(()) => {
                            if let Some(module) = live {
                                app.play.live.connect(module.endpoint(), &app.ctx);
                                app.play.live.module = Some(module);
                                app.notify(Level::Info, tr("story.live_active").into());
                            }
                            app.play.timing.wait(&mut app.notes);
                            app.play.observation = observation;
                            if let Some(target) = target {
                                app.start_resume(target);
                            }
                            app.play.profiles = None;
                        }
                        Err(error) => {
                            app.play.timing.stop(&mut app.notes, Phase::Launch, false);
                            app.profile_failure(Phase::Launch, error.to_string());
                        }
                    }
                }
                Ended::Failed(error) => {
                    let phase = app.play.timing.last_phase();
                    app.play.timing.stop(&mut app.notes, phase, false);
                    app.profile_failure(phase, error);
                }
                Ended::Cancelled => {
                    let phase = app.play.timing.last_phase();
                    app.play.timing.stop(&mut app.notes, phase, true);
                }
            },
        );
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{fixture, frame, seen};
    use crate::app::task_tests::game_files;
    use doctor_toolkit::mods::integrity;

    #[test]
    fn editor_selection_survives_reopen_and_never_changes_play_or_another_project() {
        let mut f = fixture("profile-separation");
        let game = f.game_dir();
        let settings = f.base.join("settings");
        f.app.store.dir = Some(settings.clone());
        let root = f.base.join("one");
        f.app.new_document(&root, false, &f.ctx).unwrap();
        let play = f.app.settings.game(&game).play;
        f.app.open_profiles();
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("profiles.check")).is_empty());
        let panel = f.app.play.profiles.as_mut().unwrap();
        assert!(super::super::same_dir(panel.path().unwrap(), &game));
        assert!(
            Profiles::load(&panel.project, &settings)
                .unwrap()
                .active()
                .is_none()
        );
        panel.add(None);
        let selected = panel.profiles.active_mut().unwrap();
        selected.start.windowed = Some(true);
        selected.name = "Окно".into();
        panel.save().unwrap();
        f.app.play.profiles = None;
        f.app.open_profiles();
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert_eq!(panel.selected().unwrap().name, "Окно");
        assert_eq!(panel.profiles.list().len(), 2);
        assert_eq!(f.app.settings.game(&game).play, play);
        f.app
            .new_document(&f.base.join("two"), false, &f.ctx)
            .unwrap();
        f.frame();
        assert!(f.app.play.profiles.is_none());
        f.app.open_profiles();
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert_eq!(panel.profiles.list().len(), 1);
        assert_eq!(panel.selected().unwrap().start, play.start);
    }

    /// Closing the window of the profiles asked about edits; closing the
    /// project or the editor lost them.
    #[test]
    fn leaving_the_project_asks_about_edited_profiles() {
        use crate::app::unsaved::{Answer, Leave};
        let mut f = fixture("profile-leave");
        f.app.store.dir = Some(f.base.join("settings"));
        let root = f.base.join("one");
        f.app.new_document(&root, false, &f.ctx).unwrap();
        // The profile the window makes by itself is no edit.
        f.app.open_profiles();
        assert!(f.app.play.profiles.as_ref().unwrap().dirty);
        f.app.close_document(&f.ctx.clone());
        assert!(!f.app.asks_about_unsaved() && f.app.project_root().is_none());
        for answer in [Answer::Discard, Answer::Save] {
            f.app.open_document(root.clone(), &f.ctx.clone());
            f.wait();
            f.frame();
            f.app.open_profiles();
            let edit = |f: &mut crate::app::shell_tests::Fixture| {
                let panel = f.app.play.profiles.as_mut().unwrap();
                panel.profiles.active_mut().unwrap().name = "Правка".into();
                panel.dirty = true;
            };
            edit(&mut f);
            f.app.close_document(&f.ctx.clone());
            assert!(f.app.asks_about_unsaved());
            f.app.answer_unsaved(Answer::Cancel, &f.ctx.clone());
            assert!(f.app.project_root().is_some());
            assert!(f.app.play.profiles.as_ref().unwrap().edited());
            f.app.leave(Leave::Quit, &f.ctx.clone());
            assert!(f.app.asks_about_unsaved() && !f.app.quitting);
            f.app.answer_unsaved(Answer::Cancel, &f.ctx.clone());
            f.app.close_document(&f.ctx.clone());
            f.app.answer_unsaved(answer, &f.ctx.clone());
            assert!(f.app.project_root().is_none(), "{}", f.app.status);
            let project = Project::open(&root).unwrap();
            let saved = Profiles::load(&project, &f.base.join("settings")).unwrap();
            assert_eq!(
                saved.active().map(|p| p.name.as_str()),
                (answer == Answer::Save).then_some("Правка")
            );
        }
    }

    #[test]
    fn launcher_checks_follow_the_installation_across_path_spellings() {
        let mut f = fixture("profile-alias");
        let game = f.game_dir();
        let alias = game.join("..").join("game");
        let wine = LaunchMethod::Wine {
            wine: Some("test-wine".into()),
            prefix: None,
            dll_overrides: None,
        };
        f.app.settings.game_mut(&game).play.method = wine.clone();
        assert_eq!(f.app.profile_method(&alias), method_for(wine.clone()));
        f.app.settings.game_mut(&game).play.method = LaunchMethod::Steam { app_id: 1 };
        assert_eq!(f.app.profile_method(&alias), None);
        f.app.settings.game_mut(&alias).play.method = wine.clone();
        assert_eq!(f.app.profile_method(&alias), method_for(wine));
        let ambiguous = alias.join("..").join("game");
        assert_eq!(f.app.profile_method(&ambiguous), None);
    }

    #[test]
    fn profile_launch_refuses_drafts_and_changed_conditions_before_copying() {
        let mut f = fixture("profile-launch");
        let game = f.game_dir();
        f.app.store.dir = Some(f.base.join("settings"));
        f.app
            .new_document(&f.base.join("project"), false, &f.ctx)
            .unwrap();
        integrity::save_reference(f.app.game.as_ref().unwrap(), |_, _| {}).unwrap();
        let before = game_files(&f);
        f.app.settings.game_mut(&game).play.method = LaunchMethod::Wine {
            wine: Some("/bin/true".into()),
            prefix: None,
            dll_overrides: None,
        };
        f.app.open_profiles();
        f.app.play.profiles.as_mut().unwrap().save().unwrap();
        f.app.check_profile();
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert!(panel.review.is_some(), "{:?}", panel.error);
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("diagnostic.start")).is_empty());
        f.app.settings.game_mut(&game).play.method = LaunchMethod::Steam { app_id: 1 };
        f.app.run_profile();
        assert!(!f.app.play.launched());
        assert_eq!(
            f.app.play.profiles.as_ref().unwrap().error.as_deref(),
            Some(tr("diagnostic.stale"))
        );
        let id = f.type_in_tab("draft");
        f.app.check_profile();
        assert!(f.app.play.profiles.as_ref().unwrap().review.is_none());
        assert!(f.unsaved(id));
        assert_eq!(game_files(&f), before);
    }

    #[test]
    fn shortfall_stops_before_copying_and_cancelled_review_can_be_retried() {
        fn contents(root: &Path) -> Vec<(PathBuf, Vec<u8>)> {
            let mut rows = Vec::new();
            for entry in std::fs::read_dir(root).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    rows.extend(contents(&path));
                } else {
                    rows.push((path.clone(), std::fs::read(path).unwrap()));
                }
            }
            rows.sort();
            rows
        }
        let mut f = fixture("profile-space");
        let game = f.game_dir();
        f.app.store.dir = Some(f.base.join("settings"));
        let other = f.base.join("other");
        f.app.new_document(&other, false, &f.ctx).unwrap();
        f.app
            .new_document(&f.base.join("current"), false, &f.ctx)
            .unwrap();
        integrity::save_reference(f.app.game.as_ref().unwrap(), |_, _| {}).unwrap();
        f.app.settings.game_mut(&game).play.method = LaunchMethod::Wine {
            wine: Some("/bin/true".into()),
            prefix: None,
            dll_overrides: None,
        };
        f.app.open_profiles();
        let panel = f.app.play.profiles.as_mut().unwrap();
        panel.profiles.set_storage(StorageOptions {
            reuse: true,
            archive: true,
        });
        panel.save().unwrap();
        let before = (contents(&game), contents(&other));
        f.app.check_profile();
        let panel = f.app.play.profiles.as_mut().unwrap();
        let plan = &mut panel.review.as_mut().unwrap().space;
        plan.free = 0;
        let problem = plan.shortage().unwrap();
        f.app.run_profile();
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert_eq!(panel.error.as_ref(), Some(&problem));
        assert!(panel.review.is_some());
        assert!(!f.app.play.launched());
        assert!(f.app.job.is_none());
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("preparation.plan")).is_empty());

        f.app.tasks.in_background = true;
        f.app.check_profile();
        assert!(f.app.job.as_ref().unwrap().work.cancel());
        f.wait();
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert!(panel.cancelled);
        assert!(panel.preparation.is_none() && panel.review.is_none());
        assert!(!f.app.play.launched());

        f.app.tasks.in_background = false;
        f.app.check_profile();
        let panel = f.app.play.profiles.as_ref().unwrap();
        assert!(!panel.cancelled && panel.error.is_none());
        assert!(panel.review.is_some());
        assert_eq!((contents(&game), contents(&other)), before);
    }
}
