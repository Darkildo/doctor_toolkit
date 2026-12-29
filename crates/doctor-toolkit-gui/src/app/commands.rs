//! Every action of the editor shell: the menus, the command palette and the
//! keyboard shortcuts are built from [`COMMANDS`], and [`BrowserApp::run`]
//! carries them out.
//!
//! Adding a command: a variant of [`Command`], a row in [`COMMANDS`] with its
//! text key (`cmd.*` in `crates/doctor-toolkit-mods/i18n/en.toml`), menu and
//! shortcut, and an arm in [`BrowserApp::run`]. The tests check that every
//! command has a row, a text and a shortcut no other command uses.

use egui::{Key, KeyboardShortcut, Modifiers};

use doctor_toolkit_mods::i18n::{tr, trf, trn};

use super::dock::{DockOp, Pane};
use super::tasks::{Ended, Touches};
use super::{BrowserApp, Level};
use crate::settings::Theme;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Command {
    // File
    OpenGame,
    OpenStream,
    AssetDatabase,
    ProjectNew,
    ProjectLogic,
    ProjectOpen,
    ProjectFromWorkspace,
    ProjectInstall,
    ProjectBaseRecord,
    ProjectBaseApply,
    ProjectRebase,
    ProjectClose,
    Save,
    SaveActive,
    Export,
    Unpack,
    Pack,
    CloseTab,
    Quit,
    // Edit
    Undo,
    Redo,
    Preferences,
    // View
    Palette,
    Back,
    Forward,
    ToggleFiles,
    ToggleDetails,
    ToggleChanges,
    ToggleLog,
    ToggleOutliner,
    ToggleZones,
    ToggleHistory,
    ToggleTimeline,
    ToggleCutscenePreview,
    NewDetails,
    ContentDrawer,
    NewContentBrowser,
    ShowWelcome,
    ThemeDark,
    ThemeLight,
    ThemeSystem,
    ZoomIn,
    ZoomOut,
    ZoomReset,
    Maximize,
    Fullscreen,
    SaveLayout,
    ResetLayout,
    // Level
    GizmoSelect,
    GizmoMove,
    GizmoRotate,
    GizmoScale,
    GizmoLocal,
    GizmoSnap,
    LevelPlaceFile,
    CutscenePlay,
    CutsceneKeyFromView,
    // Tools
    Search,
    NewSearch,
    LogicSearch,
    AllResources,
    LevelEditor,
    NewLevel,
    LogicEditor,
    ScriptEditor,
    Movies,
    Project,
    Mods,
    IntegrityCheck,
    CheckEdits,
    ReleaseCheck,
    Hashes,
    SaveFile,
    FamilyTree,
    Sounds,
    LineTimes,
    CrashReports,
    RebuildIndex,
    ApplyToGame,
    RevertGame,
    RestoreOriginals,
    Play,
    BuildPlay,
    RepeatPlay,
    PlayOptions,
    FindGames,
    // Tools: new zones (stage 103)
    NewStream,
    NewSimGroup,
    ZoneCell,
    CloneResources,
    AddResource,
    // Wizards
    Tasks,
    WizardRetexture,
    WizardModel,
    WizardOutfit,
    WizardParams,
    WizardTexts,
    WizardPlace,
    WizardVoice,
    WizardSound,
    WizardDialogue,
    WizardZone,
    WizardMission,
    WizardCharacter,
    WizardCar,
    WizardScript,
    WizardVenue,
    WizardDistrict,
    WizardBlock,
    WizardBrooklyn,
    WizardCutscene,
    WizardScreens,
    WizardPackage,
    // Help
    Learn,
    UserGuide,
    KnowledgeBase,
    Balance,
    Shortcuts,
    ShowLog,
    About,
}

/// The menu a command is in.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Menu {
    File,
    Edit,
    View,
    Level,
    Tools,
    Wizards,
    Help,
}

impl Menu {
    pub const ALL: [Menu; 7] = [
        Menu::File,
        Menu::Edit,
        Menu::View,
        Menu::Level,
        Menu::Tools,
        Menu::Wizards,
        Menu::Help,
    ];

    pub fn key(self) -> &'static str {
        match self {
            Self::File => "menu.file",
            Self::Edit => "menu.edit",
            Self::View => "menu.view",
            Self::Level => "menu.level",
            Self::Tools => "menu.tools",
            Self::Wizards => "menu.wizards",
            Self::Help => "menu.help",
        }
    }
}

/// How a shortcut is matched.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Scope {
    /// Always, even while a text field has the keyboard: the key means
    /// nothing to text fields.
    Global,
    /// Only when no text field has the keyboard (text fields use it).
    NotInText,
    /// egui handles it (zoom); listed for the menus and the cheat sheet.
    Egui,
}

pub struct Spec {
    pub command: Command,
    /// Text key of the label.
    pub key: &'static str,
    pub menu: Menu,
    pub shortcuts: &'static [KeyboardShortcut],
    pub scope: Scope,
    /// Starts a group in its menu.
    pub separator: bool,
}

const CTRL: Modifiers = Modifiers::COMMAND;
const CTRL_SHIFT: Modifiers = Modifiers {
    shift: true,
    ..Modifiers::COMMAND
};
const ALT: Modifiers = Modifiers::ALT;
const NONE: Modifiers = Modifiers::NONE;

const fn k(modifiers: Modifiers, key: Key) -> KeyboardShortcut {
    KeyboardShortcut::new(modifiers, key)
}

const fn spec(
    command: Command,
    key: &'static str,
    menu: Menu,
    shortcuts: &'static [KeyboardShortcut],
    scope: Scope,
) -> Spec {
    Spec {
        command,
        key,
        menu,
        shortcuts,
        scope,
        separator: false,
    }
}

const fn group(mut s: Spec) -> Spec {
    s.separator = true;
    s
}

use Command as C;
use Scope::{Egui, Global, NotInText};

/// Every command, in menu order.
pub const COMMANDS: &[Spec] = &[
    spec(
        C::OpenGame,
        "cmd.open_game",
        Menu::File,
        &[k(CTRL, Key::O)],
        Global,
    ),
    spec(
        C::OpenStream,
        "cmd.open_stream",
        Menu::File,
        &[k(CTRL_SHIFT, Key::O)],
        Global,
    ),
    spec(
        C::AssetDatabase,
        "cmd.asset_database",
        Menu::File,
        &[],
        Global,
    ),
    group(spec(
        C::ProjectNew,
        "cmd.project_new",
        Menu::File,
        &[],
        Global,
    )),
    spec(
        C::ProjectLogic,
        "cmd.project_logic",
        Menu::File,
        &[],
        Global,
    ),
    spec(C::ProjectOpen, "cmd.project_open", Menu::File, &[], Global),
    spec(
        C::ProjectFromWorkspace,
        "cmd.project_from_workspace",
        Menu::File,
        &[],
        Global,
    ),
    spec(
        C::ProjectInstall,
        "cmd.project_install",
        Menu::File,
        &[],
        Global,
    ),
    spec(
        C::ProjectBaseRecord,
        "cmd.project_base_record",
        Menu::File,
        &[],
        Global,
    ),
    spec(
        C::ProjectBaseApply,
        "cmd.project_base_apply",
        Menu::File,
        &[],
        Global,
    ),
    spec(
        C::ProjectRebase,
        "cmd.project_rebase",
        Menu::File,
        &[],
        Global,
    ),
    spec(
        C::ProjectClose,
        "cmd.project_close",
        Menu::File,
        &[],
        Global,
    ),
    spec(
        C::SaveActive,
        "cmd.save_active",
        Menu::File,
        &[k(CTRL, Key::S)],
        Global,
    ),
    spec(
        C::Save,
        "cmd.save",
        Menu::File,
        &[k(CTRL_SHIFT, Key::S)],
        Global,
    ),
    group(spec(
        C::Export,
        "cmd.export",
        Menu::File,
        &[k(CTRL, Key::E)],
        Global,
    )),
    spec(C::Unpack, "cmd.unpack", Menu::File, &[], Global),
    spec(C::Pack, "cmd.pack", Menu::File, &[], Global),
    group(spec(
        C::CloseTab,
        "cmd.close_tab",
        Menu::File,
        &[k(CTRL, Key::W)],
        Global,
    )),
    spec(C::Quit, "cmd.quit", Menu::File, &[k(CTRL, Key::Q)], Global),
    spec(
        C::Undo,
        "cmd.undo",
        Menu::Edit,
        &[k(CTRL, Key::Z)],
        NotInText,
    ),
    spec(
        C::Redo,
        "cmd.redo",
        Menu::Edit,
        &[k(CTRL_SHIFT, Key::Z), k(CTRL, Key::Y)],
        NotInText,
    ),
    group(spec(
        C::Preferences,
        "cmd.preferences",
        Menu::Edit,
        &[k(CTRL, Key::Comma)],
        Global,
    )),
    spec(
        C::Palette,
        "cmd.palette",
        Menu::View,
        &[k(CTRL_SHIFT, Key::P)],
        Global,
    ),
    spec(
        C::Back,
        "cmd.back",
        Menu::View,
        &[k(ALT, Key::ArrowLeft)],
        NotInText,
    ),
    spec(
        C::Forward,
        "cmd.forward",
        Menu::View,
        &[k(ALT, Key::ArrowRight)],
        NotInText,
    ),
    group(spec(
        C::ToggleFiles,
        "cmd.toggle_files",
        Menu::View,
        &[k(CTRL, Key::Num1)],
        Global,
    )),
    spec(
        C::ToggleDetails,
        "cmd.toggle_details",
        Menu::View,
        &[k(CTRL, Key::Num2)],
        Global,
    ),
    spec(
        C::ToggleChanges,
        "cmd.toggle_changes",
        Menu::View,
        &[k(CTRL, Key::Num3)],
        Global,
    ),
    spec(
        C::ToggleLog,
        "cmd.toggle_log",
        Menu::View,
        &[k(CTRL, Key::Num4)],
        Global,
    ),
    spec(
        C::ToggleOutliner,
        "cmd.toggle_outliner",
        Menu::View,
        &[k(CTRL, Key::Num5)],
        Global,
    ),
    spec(
        C::ToggleZones,
        "cmd.toggle_zones",
        Menu::View,
        &[k(CTRL, Key::Num6)],
        Global,
    ),
    spec(
        C::ToggleHistory,
        "cmd.toggle_history",
        Menu::View,
        &[k(CTRL, Key::Num7)],
        Global,
    ),
    spec(
        C::ToggleTimeline,
        "cmd.toggle_timeline",
        Menu::View,
        &[k(CTRL, Key::Num8)],
        Global,
    ),
    spec(
        C::ToggleCutscenePreview,
        "cmd.toggle_cutscene_preview",
        Menu::View,
        &[k(CTRL, Key::Num9)],
        Global,
    ),
    spec(C::NewDetails, "cmd.new_details", Menu::View, &[], Global),
    spec(
        C::ContentDrawer,
        "cmd.content_drawer",
        Menu::View,
        &[k(CTRL, Key::Space)],
        Global,
    ),
    spec(
        C::NewContentBrowser,
        "cmd.new_content_browser",
        Menu::View,
        &[],
        Global,
    ),
    spec(C::ShowWelcome, "cmd.welcome", Menu::View, &[], Global),
    group(spec(
        C::ThemeDark,
        "cmd.theme_dark",
        Menu::View,
        &[],
        Global,
    )),
    spec(C::ThemeLight, "cmd.theme_light", Menu::View, &[], Global),
    spec(C::ThemeSystem, "cmd.theme_system", Menu::View, &[], Global),
    group(spec(
        C::ZoomIn,
        "cmd.zoom_in",
        Menu::View,
        &[k(CTRL, Key::Plus), k(CTRL, Key::Equals)],
        Egui,
    )),
    spec(
        C::ZoomOut,
        "cmd.zoom_out",
        Menu::View,
        &[k(CTRL, Key::Minus)],
        Egui,
    ),
    spec(
        C::ZoomReset,
        "cmd.zoom_reset",
        Menu::View,
        &[k(CTRL, Key::Num0)],
        Egui,
    ),
    group(spec(
        C::Maximize,
        "cmd.maximize",
        Menu::View,
        &[k(CTRL, Key::M)],
        Global,
    )),
    spec(
        C::Fullscreen,
        "cmd.fullscreen",
        Menu::View,
        &[k(NONE, Key::F11)],
        Global,
    ),
    group(spec(
        C::SaveLayout,
        "cmd.save_layout",
        Menu::View,
        &[],
        Global,
    )),
    spec(C::ResetLayout, "cmd.reset_layout", Menu::View, &[], Global),
    spec(C::GizmoSelect, "cmd.gizmo_select", Menu::Level, &[], Global),
    spec(C::GizmoMove, "cmd.gizmo_move", Menu::Level, &[], Global),
    spec(C::GizmoRotate, "cmd.gizmo_rotate", Menu::Level, &[], Global),
    spec(C::GizmoScale, "cmd.gizmo_scale", Menu::Level, &[], Global),
    group(spec(
        C::GizmoLocal,
        "cmd.gizmo_local",
        Menu::Level,
        &[],
        Global,
    )),
    spec(C::GizmoSnap, "cmd.gizmo_snap", Menu::Level, &[], Global),
    group(spec(
        C::LevelPlaceFile,
        "cmd.level_place_file",
        Menu::Level,
        &[],
        Global,
    )),
    group(spec(
        C::CutscenePlay,
        "cmd.cutscene_play",
        Menu::Level,
        &[],
        Global,
    )),
    spec(
        C::CutsceneKeyFromView,
        "cmd.cutscene_key_from_view",
        Menu::Level,
        &[],
        Global,
    ),
    spec(
        C::Search,
        "cmd.search",
        Menu::Tools,
        &[k(CTRL, Key::F)],
        Global,
    ),
    spec(C::LogicSearch, "cmd.logic_search", Menu::Tools, &[], Global),
    spec(
        C::NewSearch,
        "cmd.new_search",
        Menu::Tools,
        &[k(CTRL_SHIFT, Key::F)],
        Global,
    ),
    spec(
        C::AllResources,
        "cmd.all_resources",
        Menu::Tools,
        &[k(CTRL_SHIFT, Key::R)],
        Global,
    ),
    spec(
        C::LevelEditor,
        "cmd.level_editor",
        Menu::Tools,
        &[k(CTRL, Key::L)],
        Global,
    ),
    spec(
        C::NewLevel,
        "cmd.new_level",
        Menu::Tools,
        &[k(CTRL_SHIFT, Key::L)],
        Global,
    ),
    spec(
        C::LogicEditor,
        "cmd.logic_editor",
        Menu::Tools,
        &[k(CTRL, Key::G)],
        Global,
    ),
    spec(
        C::ScriptEditor,
        "cmd.script_editor",
        Menu::Tools,
        &[],
        Global,
    ),
    spec(C::Movies, "cmd.movies", Menu::Tools, &[], Global),
    spec(C::Balance, "cmd.balance", Menu::Tools, &[], Global),
    spec(C::Project, "project.cmd", Menu::Tools, &[], Global),
    group(spec(
        C::Mods,
        "cmd.mods",
        Menu::Tools,
        &[k(CTRL_SHIFT, Key::M)],
        Global,
    )),
    spec(C::IntegrityCheck, "cmd.integrity", Menu::Tools, &[], Global),
    spec(C::CheckEdits, "cmd.check_edits", Menu::Tools, &[], Global),
    spec(
        C::ReleaseCheck,
        "cmd.release_check",
        Menu::Tools,
        &[],
        Global,
    ),
    spec(C::Hashes, "cmd.hashes", Menu::Tools, &[], Global),
    spec(C::FamilyTree, "cmd.family_tree", Menu::Tools, &[], Global),
    spec(C::SaveFile, "cmd.save_file", Menu::Tools, &[], Global),
    spec(C::Sounds, "cmd.sounds", Menu::Tools, &[], Global),
    spec(C::LineTimes, "cmd.line_times", Menu::Tools, &[], Global),
    spec(
        C::CrashReports,
        "cmd.crash_reports",
        Menu::Tools,
        &[],
        Global,
    ),
    spec(
        C::RebuildIndex,
        "cmd.rebuild_index",
        Menu::Tools,
        &[],
        Global,
    ),
    group(spec(C::ApplyToGame, "cmd.apply", Menu::Tools, &[], Global)),
    spec(C::RevertGame, "cmd.revert_game", Menu::Tools, &[], Global),
    spec(C::RestoreOriginals, "cmd.restore", Menu::Tools, &[], Global),
    group(spec(
        C::BuildPlay,
        "pipeline.build_play",
        Menu::Tools,
        &[k(NONE, Key::F5)],
        Global,
    )),
    spec(
        C::RepeatPlay,
        "pipeline.repeat",
        Menu::Tools,
        &[k(CTRL, Key::F5)],
        Global,
    ),
    spec(C::Play, "cmd.play", Menu::Tools, &[], Global),
    spec(C::PlayOptions, "cmd.play_options", Menu::Tools, &[], Global),
    spec(C::FindGames, "cmd.find_games", Menu::Tools, &[], Global),
    group(spec(
        C::NewStream,
        "cmd.new_stream",
        Menu::Tools,
        &[],
        Global,
    )),
    spec(C::NewSimGroup, "cmd.new_simgroup", Menu::Tools, &[], Global),
    spec(C::ZoneCell, "cmd.zone_cell", Menu::Tools, &[], Global),
    spec(
        C::CloneResources,
        "cmd.clone_resources",
        Menu::Tools,
        &[],
        Global,
    ),
    spec(C::AddResource, "cmd.add_resource", Menu::Tools, &[], Global),
    spec(
        C::Tasks,
        "cmd.tasks",
        Menu::Wizards,
        &[k(NONE, Key::F2)],
        Global,
    ),
    group(spec(
        C::WizardRetexture,
        "cmd.wizard_retexture",
        Menu::Wizards,
        &[],
        Global,
    )),
    spec(
        C::WizardModel,
        "cmd.wizard_model",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardOutfit,
        "cmd.wizard_outfit",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardParams,
        "cmd.wizard_params",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardTexts,
        "cmd.wizard_texts",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardPlace,
        "cmd.wizard_place",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardVoice,
        "cmd.wizard_voice",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardSound,
        "cmd.wizard_sound",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardDialogue,
        "cmd.wizard_dialogue",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(C::WizardZone, "cmd.wizard_zone", Menu::Wizards, &[], Global),
    spec(
        C::WizardMission,
        "cmd.wizard_mission",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardCharacter,
        "cmd.wizard_character",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(C::WizardCar, "cmd.wizard_car", Menu::Wizards, &[], Global),
    spec(
        C::WizardScript,
        "cmd.wizard_script",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardVenue,
        "cmd.wizard_venue",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardDistrict,
        "cmd.wizard_district",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardBrooklyn,
        "cmd.wizard_brooklyn",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardBlock,
        "cmd.wizard_block",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardCutscene,
        "cmd.wizard_cutscene",
        Menu::Wizards,
        &[],
        Global,
    ),
    spec(
        C::WizardScreens,
        "cmd.wizard_screens",
        Menu::Wizards,
        &[],
        Global,
    ),
    group(spec(
        C::WizardPackage,
        "cmd.wizard_package",
        Menu::Wizards,
        &[],
        Global,
    )),
    spec(C::Learn, "cmd.learn", Menu::Help, &[], Global),
    spec(
        C::UserGuide,
        "cmd.guide",
        Menu::Help,
        &[k(NONE, Key::F1)],
        Global,
    ),
    spec(C::KnowledgeBase, "cmd.kb", Menu::Help, &[], Global),
    spec(
        C::Shortcuts,
        "cmd.shortcuts",
        Menu::Help,
        &[k(CTRL, Key::Slash)],
        Global,
    ),
    spec(C::ShowLog, "cmd.show_log", Menu::Help, &[], Global),
    group(spec(C::About, "cmd.about", Menu::Help, &[], Global)),
];

impl Command {
    pub fn spec(self) -> &'static Spec {
        COMMANDS
            .iter()
            .find(|s| s.command == self)
            .expect("every command has a row in COMMANDS")
    }

    pub fn label(self) -> &'static str {
        tr(self.spec().key)
    }

    /// The first shortcut, as the platform writes it.
    pub fn shortcut_text(self, ctx: &egui::Context) -> Option<String> {
        self.spec()
            .shortcuts
            .first()
            .map(|s| super::theme::shortcut(ctx, s))
    }
}

/// Shortcuts to check, those with more modifiers first: egui matches
/// Ctrl+Z also when Shift is held, so Ctrl+Shift+Z must be tried before it.
fn shortcut_order() -> Vec<(KeyboardShortcut, &'static Spec)> {
    let mut all: Vec<_> = COMMANDS
        .iter()
        .filter(|s| s.scope != Scope::Egui)
        .flat_map(|s| s.shortcuts.iter().map(move |k| (*k, s)))
        .collect();
    let weight = |m: Modifiers| m.alt as u8 + m.shift as u8 + m.command as u8 + m.ctrl as u8;
    all.sort_by_key(|(k, _)| std::cmp::Reverse(weight(k.modifiers)));
    all
}

impl BrowserApp {
    /// Takes the shortcuts of this frame before any widget sees them.
    pub(super) fn shortcuts(&mut self, ctx: &egui::Context) {
        if self.windows.write.is_some() {
            return;
        }
        let in_text = ctx.egui_wants_keyboard_input();
        for (shortcut, spec) in shortcut_order() {
            if spec.scope == Scope::NotInText && in_text {
                continue;
            }
            if ctx.input_mut(|i| i.consume_shortcut(&shortcut)) {
                let command = match spec.command {
                    C::BuildPlay if !self.has_project_workspace() => C::Play,
                    command => command,
                };
                self.pending.push(command);
            }
        }
    }

    fn requires_installation(&self, command: Command) -> bool {
        self.offline()
            && matches!(
                command,
                C::ProjectInstall
                    | C::ProjectBaseRecord
                    | C::ProjectBaseApply
                    | C::ProjectRebase
                    | C::ProjectFromWorkspace
                    | C::Mods
                    | C::IntegrityCheck
                    | C::Play
                    | C::PlayOptions
                    | C::RestoreOriginals
                    | C::ApplyToGame
                    | C::RevertGame
                    | C::ReleaseCheck
                    | C::CrashReports
                    | C::WizardPackage
            )
    }

    /// Whether a command can run now.
    pub(super) fn enabled(&self, command: Command) -> bool {
        if self.requires_installation(command) {
            return false;
        }
        let game = self.game.is_some();
        let idle = self.job.is_none();
        match command {
            C::SaveActive => idle && self.active_unsaved().is_some(),
            C::Save => idle,
            C::OpenGame | C::ProjectOpen => idle,
            C::ProjectNew | C::ProjectLogic => game && idle,
            C::LogicSearch => game && idle && self.document.is_some(),
            // Of the game's own workspace, when it has something to move.
            C::ProjectFromWorkspace => {
                game && idle
                    && self.document.is_none()
                    && self.workspace_at.is_none()
                    && self.workspace.as_ref().is_some_and(|ws| ws.is_saved())
            }
            // Of a project with its own workspace, when it has edits.
            C::ProjectInstall => {
                game && idle
                    && self.has_project_workspace()
                    && self.workspace.as_ref().is_some_and(|ws| !ws.is_empty())
            }
            // Of an open project: its base is the mods written into the game.
            C::ProjectBaseRecord => game && idle && self.document.is_some(),
            // When the mods of the game are not the base, and can be made so.
            C::ProjectBaseApply => game && idle && self.base.can_bring() && !self.mods.is_busy(),
            // When edits were made on other data than the game gives now;
            // of a project, once the game holds its base.
            C::ProjectRebase => game && idle && self.base.can_rebase(),
            C::ProjectClose => self.document.is_some() && idle,
            C::OpenStream
            | C::NewContentBrowser
            | C::AllResources
            | C::LevelEditor
            | C::NewLevel
            | C::LogicEditor
            | C::Search
            | C::NewSearch => game,
            C::Export => game && (!self.nav.selected.is_empty() || self.details.is_some()),
            C::Unpack => game && !self.nav.selected.is_empty(),
            C::Pack => game && idle,
            C::Undo | C::Redo if self.front_is(&Pane::Script) => {
                let redo = command == C::Redo;
                self.script_editor.can_undo(redo)
            }
            C::Undo => self
                .workspace
                .as_ref()
                .is_some_and(|ws| ws.undo_label().is_some()),
            C::Redo => self
                .workspace
                .as_ref()
                .is_some_and(|ws| ws.redo_label().is_some()),
            C::Back => {
                self.content_history().is_some()
                    || self.return_level().is_some()
                    || self.nav.can_go(false)
            }
            C::CutscenePlay | C::CutsceneKeyFromView => {
                self.cine.as_ref().is_some_and(|c| c.level.is_some())
            }
            C::Forward => self.nav.can_go(true),
            C::Mods | C::IntegrityCheck => game && idle,
            C::GizmoSelect
            | C::GizmoMove
            | C::GizmoRotate
            | C::GizmoScale
            | C::GizmoLocal
            | C::GizmoSnap => self.front_level().is_some(),
            // Where the view looks, on the collision of the loaded zones.
            C::LevelPlaceFile => self
                .front_level()
                .and_then(|id| self.levels.get(&id))
                .is_some_and(|level| level.loaded()),
            C::Movies
            | C::CheckEdits
            | C::ReleaseCheck
            | C::Sounds
            | C::LineTimes
            | C::CrashReports => game,
            C::FamilyTree => game && self.index.is_some(),
            C::Project => true,
            C::RestoreOriginals => game && idle && self.play.running.is_empty(),
            C::BuildPlay | C::RepeatPlay => game && self.profile_ready(),
            C::Play => game && idle && self.play.running.is_empty() && !self.play.launched(),
            C::PlayOptions => game,
            C::WizardRetexture
            | C::WizardModel
            | C::WizardOutfit
            | C::WizardParams
            | C::WizardTexts
            | C::WizardPlace
            | C::WizardVoice
            | C::WizardSound
            | C::WizardDialogue
            | C::WizardZone
            | C::WizardMission
            | C::WizardCharacter
            | C::WizardCar
            | C::WizardScript
            | C::WizardVenue
            | C::WizardDistrict
            | C::WizardBlock
            | C::WizardBrooklyn
            | C::WizardCutscene
            | C::WizardScreens
            | C::NewStream
            | C::NewSimGroup
            | C::ZoneCell
            | C::CloneResources
            | C::AddResource => game,
            C::WizardPackage => game && self.workspace.as_ref().is_some_and(|ws| !ws.is_empty()),
            C::RebuildIndex => game && !self.nav.busy(),
            C::ApplyToGame => {
                idle && !self.has_project_workspace()
                    && self.play.running.is_empty()
                    && self
                        .ws_status
                        .as_ref()
                        .is_some_and(|s| !s.is_up_to_date() || !s.conflicts().is_empty())
            }
            C::RevertGame => {
                idle && !self.has_project_workspace()
                    && self.play.running.is_empty()
                    && self.ws_status.as_ref().is_some_and(|s| {
                        s.streams
                            .iter()
                            .any(|st| st.state == doctor_toolkit::workspace::StreamState::Applied)
                    })
            }
            _ => true,
        }
    }

    /// The same gate guards keyboard actions, menu items and palette results.
    pub(super) fn disabled_reason(&self, command: Command) -> Option<&'static str> {
        if self.enabled(command) {
            return None;
        }
        Some(tr(match command {
            _ if self.requires_installation(command) => "asset_db.requires_install",
            C::SaveActive if self.job.is_none() => "ux.no_draft",
            C::ApplyToGame | C::RevertGame if self.has_project_workspace() => {
                "document.not_written"
            }
            _ if self.job.is_some() => "status.wait_for_job",
            _ if self.game.is_none() => "ux.need_game",
            C::GizmoMove
            | C::GizmoSelect
            | C::GizmoScale
            | C::GizmoRotate
            | C::GizmoLocal
            | C::GizmoSnap => "ux.need_level",
            C::LevelPlaceFile => "ux.need_zone",
            C::BuildPlay | C::RepeatPlay | C::Play | C::RestoreOriginals | C::ApplyToGame
                if !self.play.running.is_empty() =>
            {
                "ux.stop_game"
            }
            C::ApplyToGame | C::WizardPackage => "ux.need_changes",
            C::Unpack | C::Export => "ux.need_selection",
            C::BuildPlay
            | C::RepeatPlay
            | C::ProjectClose
            | C::ProjectBaseRecord
            | C::LogicSearch => "ux.need_project",
            _ => "ux.unavailable",
        }))
    }

    /// Whether a command is a switch that is on now (for check marks).
    pub(super) fn checked(&self, command: Command) -> Option<bool> {
        let theme = self.settings.theme;
        match command {
            C::ThemeDark => Some(theme == Theme::Dark),
            C::ThemeLight => Some(theme == Theme::Light),
            C::ThemeSystem => Some(theme == Theme::System),
            C::ToggleFiles => Some(self.panel_shown(&Pane::Files)),
            C::ToggleDetails => Some(self.panel_shown(&Pane::Details)),
            C::ToggleChanges => Some(self.panel_shown(&Pane::Changes)),
            C::ToggleLog => Some(self.panel_shown(&Pane::Log)),
            C::ToggleOutliner => Some(self.panel_shown(&Pane::Outliner)),
            C::ToggleZones => Some(self.panel_shown(&Pane::Zones)),
            C::ToggleHistory => Some(self.panel_shown(&Pane::History)),
            C::ToggleTimeline => Some(self.panel_shown(&Pane::Timeline)),
            C::ToggleCutscenePreview => Some(self.panel_shown(&Pane::CutscenePreview)),
            C::CutscenePlay => Some(self.cine.as_ref().is_some_and(|c| c.playing)),
            C::ContentDrawer => Some(self.panel_shown(&Pane::ContentBrowser)),
            C::Maximize => Some(self.maximized.is_some()),
            C::GizmoSelect | C::GizmoMove | C::GizmoRotate | C::GizmoScale => {
                let level = self.levels.get(&self.front_level()?)?;
                Some(level.gizmo_mode() == gizmo_mode(command)?)
            }
            C::GizmoLocal => {
                let level = self.levels.get(&self.front_level()?)?;
                Some(level.gizmo_space() == crate::level_view::GizmoSpace::Local)
            }
            C::GizmoSnap => {
                let level = self.levels.get(&self.front_level()?)?;
                Some(level.snap().on)
            }
            _ => None,
        }
    }

    /// Level that opened the resource in front, if that level is still open.
    pub(super) fn return_level(&self) -> Option<u64> {
        let Pane::Resource { id, .. } = self.front_document()? else {
            return None;
        };
        self.level_origins
            .get(&id)
            .copied()
            .filter(|l| self.levels.contains_key(l))
    }

    /// Whether a panel is shown: its tile in front, or its drawer open.
    pub(super) fn panel_shown(&self, pane: &Pane) -> bool {
        if self.drawers.contains(pane) {
            return self.drawers.is_open(pane);
        }
        self.dock.as_ref().is_some_and(|tree| {
            self.maximized
                .is_none_or(|m| super::dock::pane(tree, m) == Some(pane))
                && super::dock::find(tree, |p| p == pane)
                    .is_some_and(|t| super::dock::is_shown(tree, t))
        })
    }

    /// Carries out a command.
    pub(super) fn run(&mut self, command: Command, ctx: &egui::Context) {
        if !self.enabled(command) {
            return;
        }
        match command {
            C::OpenGame => {
                let mut dialog = rfd::FileDialog::new().set_title(tr("dialog.game_dir"));
                if let Some(dir) = self.settings.recent_games.first() {
                    dialog = dialog.set_directory(dir);
                }
                if let Some(dir) = dialog.pick_folder() {
                    self.open_game(dir, ctx);
                }
            }
            C::OpenStream => self.palette.open(super::palette::Mode::Streams),
            C::AssetDatabase => self.show_active_database(),
            C::ProjectNew => self.new_project(super::new_project::Start::Empty),
            C::ProjectLogic => self.logic_project_dialog(),
            C::LogicSearch => self.open_logic_search(),
            C::ProjectFromWorkspace => self.new_project(super::new_project::Start::Edits),
            C::ProjectOpen => self.open_document_dialog(ctx),
            C::ProjectInstall => self.install_document(ctx),
            C::ProjectBaseRecord => self.record_base(),
            C::ProjectBaseApply => self.bring_mods_to_base(),
            C::ProjectRebase => self.rebase(super::document::Rebase::All),
            C::ProjectClose => self.close_document(ctx),
            C::Export => {
                if let Some(game) = self.game.clone() {
                    let list: Vec<_> = if self.nav.selected.is_empty() {
                        self.details.iter().map(|d| d.loc).collect()
                    } else {
                        self.nav.selected.iter().copied().collect()
                    };
                    self.nav.export(&game, self.workspace_dir(), list);
                }
            }
            C::Unpack => {
                if let Some(game) = self.game.clone() {
                    let list = self.nav.selected.iter().copied().collect();
                    self.nav.export(&game, self.workspace_dir(), list);
                }
            }
            C::Pack => self.pack_dialog(),
            C::CloseTab => self.dock_ops.push(DockOp::CloseActive),
            C::Quit => self.leave(super::unsaved::Leave::Quit, ctx),
            // The script editor in front has a history of its own (its graph
            // is a file, not the workspace), also when it is at its end: an
            // edit that is not in sight is not undone. Everything else goes
            // through the workspace's.
            C::Undo if self.front_is(&Pane::Script) => self.script_editor.undo(),
            C::Redo if self.front_is(&Pane::Script) => self.script_editor.redo(),
            C::Undo => self.undo(),
            C::Redo => self.redo(),
            C::Preferences => self.windows.preferences = true,
            C::Palette => self.palette.open(super::palette::Mode::All),
            C::Back => {
                if let Some(id) = self.content_history() {
                    self.content.back(id);
                } else if let Some(level) = self.return_level() {
                    self.dock_ops.push(DockOp::Focus(level));
                } else if let Some(action) = self.nav.go_back() {
                    self.nav_action(action);
                }
            }
            C::Forward => {
                if let Some(action) = self.nav.go_forward() {
                    self.nav_action(action);
                }
            }
            C::ToggleFiles => self.dock_ops.push(DockOp::TogglePanel(Pane::Files)),
            C::ToggleDetails => self.dock_ops.push(DockOp::TogglePanel(Pane::Details)),
            C::ToggleChanges => self.dock_ops.push(DockOp::TogglePanel(Pane::Changes)),
            C::ToggleLog => self.dock_ops.push(DockOp::TogglePanel(Pane::Log)),
            C::ToggleOutliner => self.dock_ops.push(DockOp::TogglePanel(Pane::Outliner)),
            C::ToggleZones => self.dock_ops.push(DockOp::TogglePanel(Pane::Zones)),
            C::ToggleHistory => self.dock_ops.push(DockOp::TogglePanel(Pane::History)),
            C::ToggleTimeline => self.dock_ops.push(DockOp::TogglePanel(Pane::Timeline)),
            C::ToggleCutscenePreview => self
                .dock_ops
                .push(DockOp::TogglePanel(Pane::CutscenePreview)),
            C::CutscenePlay => {
                if let Some(level) = self.cine.as_ref().and_then(|c| c.level) {
                    self.cine_action(level, crate::level_view::cine::CineAction::Play);
                }
            }
            C::CutsceneKeyFromView => self.cine_key_from_view(),
            C::NewDetails => self.new_details(),
            C::ContentDrawer => self.toggle_content(),
            C::NewContentBrowser => {
                let id = self.new_pane_id();
                self.dock_ops
                    .push(DockOp::ShowPanel(Pane::ContentExtra { id }));
            }
            C::Save => self.save_all(),
            C::SaveActive => self.save_active(),
            C::SaveLayout => {
                let current = self.layouts.current.clone();
                self.layout_window.show(&current);
            }
            C::GizmoSelect | C::GizmoMove | C::GizmoRotate | C::GizmoScale => {
                if let Some(mode) = gizmo_mode(command)
                    && let Some(level) = self.front_level().and_then(|id| self.levels.get_mut(&id))
                {
                    level.set_gizmo_mode(mode);
                }
            }
            C::GizmoLocal => {
                use crate::level_view::GizmoSpace;
                if let Some(level) = self.front_level().and_then(|id| self.levels.get_mut(&id)) {
                    let space = match level.gizmo_space() {
                        GizmoSpace::World => GizmoSpace::Local,
                        GizmoSpace::Local => GizmoSpace::World,
                    };
                    level.set_gizmo_space(space);
                }
            }
            C::GizmoSnap => {
                if let Some(level) = self.front_level().and_then(|id| self.levels.get_mut(&id)) {
                    let mut snap = level.snap();
                    snap.on = !snap.on;
                    level.set_snap(snap);
                }
            }
            C::LevelPlaceFile => self.place_file_dialog(),
            C::ShowWelcome => self.dock_ops.push(DockOp::ShowPanel(Pane::Welcome)),
            C::ThemeDark | C::ThemeLight | C::ThemeSystem => {
                self.settings.theme = match command {
                    C::ThemeDark => Theme::Dark,
                    C::ThemeLight => Theme::Light,
                    _ => Theme::System,
                };
                ctx.set_theme(self.settings.theme.preference());
            }
            C::ZoomIn => egui::gui_zoom::zoom_in(ctx),
            C::ZoomOut => egui::gui_zoom::zoom_out(ctx),
            C::ZoomReset => ctx.set_zoom_factor(1.0),
            C::Maximize => {
                if self.maximized.is_some() {
                    self.maximized = None;
                } else {
                    self.dock_ops.push(DockOp::Maximize(None));
                }
            }
            C::Fullscreen => {
                let full = ctx.input(|i| i.viewport().fullscreen.unwrap_or(false));
                ctx.send_viewport_cmd(egui::ViewportCommand::Fullscreen(!full));
            }
            C::ResetLayout => self.dock_ops.push(DockOp::Reset),
            C::Search => self.nav.focus_search = true,
            C::NewSearch => self.search(String::new(), true),
            C::AllResources => self.show_index(),
            C::LevelEditor => self.open_level_tab(false),
            C::NewLevel => self.open_level_tab(true),
            C::LogicEditor => self.open_logic_tab("", None),
            C::ScriptEditor => self.open_script_editor(),
            C::Movies => {
                self.movies.open = true;
                self.dock_ops.push(DockOp::Open(Pane::Movies));
            }
            C::Project => self.open_project_tab(),
            C::Mods => self.mods_open = !self.mods_open,
            C::IntegrityCheck => self.integrity_check(),
            C::CheckEdits => self.check_edits(),
            C::ReleaseCheck => self.release_check(),
            C::Hashes => self.dock_ops.push(DockOp::ShowPanel(Pane::Hashes)),
            C::KnowledgeBase => self.open_knowledge(),
            C::Balance => self.open_balance(),
            C::SaveFile => self.open_save_file(),
            C::FamilyTree => self.open_family_tree(),
            C::Sounds => self.open_sound_window(),
            C::LineTimes => {
                self.open_line_times(super::line_times::Kind::default(), String::new());
            }
            C::CrashReports => {
                self.open_crash_reports();
            }
            C::RebuildIndex => {
                if let Some(game) = self.game.clone()
                    && self.nav.rebuild(game)
                {
                    self.notify(Level::Info, tr("status.rebuilding_index").to_owned());
                }
            }
            C::ApplyToGame => {
                let force = self
                    .ws_status
                    .as_ref()
                    .is_some_and(|s| !s.conflicts().is_empty());
                if force {
                    // Overwriting foreign changes needs the Changes panel's confirmation.
                    self.show_comparison();
                    self.notify(Level::Warning, tr("status.apply_conflicts").to_owned());
                } else {
                    self.apply_checked();
                }
            }
            C::RevertGame => self.unapply(),
            C::RestoreOriginals => self.windows.confirm_restore = true,
            C::BuildPlay => self.build_play(),
            C::RepeatPlay => self.repeat_play(),
            C::Play => self.play(ctx),
            C::PlayOptions => self.play.options_open = true,
            C::FindGames => self.find_games(),
            C::Tasks => self.open_task_list(),
            C::NewStream => self.open_zone_form(super::zone::Form::Stream),
            C::NewSimGroup => self.open_zone_form(super::zone::Form::Group),
            C::ZoneCell => self.open_zone_form(super::zone::Form::Cell),
            C::CloneResources => self.open_zone_form(super::zone::Form::Clone),
            C::AddResource => self.open_zone_form(super::zone::Form::Resource),
            C::WizardRetexture
            | C::WizardModel
            | C::WizardOutfit
            | C::WizardParams
            | C::WizardTexts
            | C::WizardPlace
            | C::WizardVoice
            | C::WizardSound
            | C::WizardDialogue
            | C::WizardZone
            | C::WizardMission
            | C::WizardCharacter
            | C::WizardCar
            | C::WizardScript
            | C::WizardVenue
            | C::WizardDistrict
            | C::WizardBlock
            | C::WizardCutscene
            | C::WizardScreens
            | C::WizardPackage => {
                if let Some(kind) = super::wizard::Kind::ALL
                    .into_iter()
                    .find(|k| k.command() == command)
                {
                    // From the resource shown in Details, when it fits.
                    let start = super::wizard::Start {
                        loc: self.details.as_ref().map(|d| d.loc),
                        model: None,
                    };
                    self.start_wizard(kind, start);
                }
            }
            C::WizardBrooklyn => self.open_brooklyn_campaign(),
            C::Learn => {
                self.learn.section = super::learn::Section::Lessons;
                self.open_learn();
            }
            C::UserGuide => {
                self.learn.section = super::learn::Section::Guide;
                self.open_learn();
            }
            C::Shortcuts => self.windows.shortcuts = !self.windows.shortcuts,
            C::ShowLog => self.open_log_file(),
            C::About => self.windows.about = true,
        }
    }

    /// Shows the level tab (a new one when `new` or when there is none): in
    /// the layout of the level screen, or alone in the window when layouts
    /// are not remembered per screen.
    fn open_level_tab(&mut self, new: bool) {
        let existing = self
            .levels
            .keys()
            .copied()
            .find(|&id| !new && self.live(id));
        let id = match existing {
            Some(id) => {
                self.dock_ops.push(DockOp::Focus(id));
                id
            }
            None => {
                let id = self.new_pane_id();
                self.dock_ops.push(DockOp::Open(Pane::Level { id }));
                id
            }
        };
        if !self.layouts.remember {
            self.dock_ops.push(DockOp::Maximize(Some(id)));
        }
    }

    /// File → Save: records what is typed into the documents and not
    /// recorded yet, writes the settings and the layout and says what is
    /// kept where.
    fn save_all(&mut self) {
        let failed = self.save_documents();
        self.windows.save_errors = failed.clone();
        self.saved.1.clear();
        let written = self.save_settings();
        for line in failed {
            self.notify(Level::Warning, line);
        }
        if !written {
            // Said already: "everything is saved" would hide it.
            return;
        }
        let unsaved = !self.unsaved_documents().is_empty();
        let count = self
            .workspace
            .as_ref()
            .map_or(0, doctor_toolkit::workspace::Workspace::len);
        let mut text = trn("edits.saved", count as u64, &[]);
        if unsaved {
            text += &format!("; {}", tr("edits.saved_unsaved"));
        }
        self.notify(if unsaved { Level::Warning } else { Level::Info }, text);
    }

    /// File → Pack…: records an unpacked, edited folder in the workspace.
    fn pack_dialog(&mut self) {
        let mut dialog = rfd::FileDialog::new().set_title(tr("dialog.pack_dir"));
        if let Some(dir) = self.settings.export_dirs.pack.as_ref().or(self
            .settings
            .export_dirs
            .export
            .as_ref())
        {
            dialog = dialog.set_directory(dir);
        }
        if let Some(dir) = dialog.pick_folder() {
            self.settings.export_dirs.pack = Some(dir.clone());
            self.pack_folder(dir);
        }
    }

    /// Records what changed in an unpacked folder, in the workspace the
    /// editor works with (the project's, when one is open).
    pub(super) fn pack_folder(&mut self, dir: std::path::PathBuf) {
        use doctor_toolkit::navigation::unpack::{self, PackOptions};
        use doctor_toolkit::workspace::Workspace;
        let from = dir.clone();
        self.run_on_workspace(
            trf("jobs.packing", &[("dir", &dir.display())]),
            Touches::Nothing,
            move |game, ws| {
                let options = PackOptions {
                    workspace_dir: Some(ws.dir().to_owned()),
                    ..PackOptions::default()
                };
                let result = unpack::pack(game, &from, &options);
                // Recorded in the folder, also by a pack that failed at some
                // file: read from there.
                if !matches!(result, Err(doctor_toolkit::Error::Cancelled)) {
                    *ws = Workspace::for_game(game, Some(ws.dir()))?;
                }
                result
            },
            move |app, ended| {
                app.after_edit(None);
                match ended {
                    Ended::Cancelled => {}
                    Ended::Done(report) => app.packed(&report, &dir),
                    Ended::Failed(error) => {
                        app.notify(Level::Error, trf("edits.cannot_pack", &[("error", &error)]));
                    }
                }
            },
        );
    }

    fn packed(
        &mut self,
        report: &doctor_toolkit::navigation::unpack::PackReport,
        dir: &std::path::Path,
    ) {
        let recorded = report.changed.iter().filter(|f| f.recorded).count();
        let text = trf(
            "edits.packed",
            &[
                ("dir", &dir.display()),
                ("recorded", &trn("count.files", recorded as u64, &[])),
                ("unchanged", &report.unchanged),
            ],
        );
        match report.warnings.first() {
            Some(warning) => self.notify(
                Level::Warning,
                text + &trf("edits.applied_warning", &[("warning", warning)]),
            ),
            None => self.notify(Level::Info, text),
        }
    }
}

/// The gizmo mode of a gizmo command.
fn gizmo_mode(command: Command) -> Option<crate::level_view::GizmoMode> {
    use crate::level_view::GizmoMode as M;
    match command {
        C::GizmoSelect => Some(M::Select),
        C::GizmoMove => Some(M::Move),
        C::GizmoRotate => Some(M::Rotate),
        C::GizmoScale => Some(M::Scale),
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_command_has_one_row_and_a_text() {
        let all = [
            C::OpenGame,
            C::OpenStream,
            C::AssetDatabase,
            C::ProjectNew,
            C::ProjectLogic,
            C::ProjectOpen,
            C::ProjectFromWorkspace,
            C::ProjectInstall,
            C::ProjectBaseRecord,
            C::ProjectBaseApply,
            C::ProjectRebase,
            C::ProjectClose,
            C::Save,
            C::SaveActive,
            C::ToggleOutliner,
            C::ToggleZones,
            C::ToggleHistory,
            C::ToggleTimeline,
            C::ToggleCutscenePreview,
            C::CutscenePlay,
            C::CutsceneKeyFromView,
            C::NewDetails,
            C::ContentDrawer,
            C::NewContentBrowser,
            C::SaveLayout,
            C::GizmoSelect,
            C::GizmoMove,
            C::GizmoRotate,
            C::GizmoScale,
            C::GizmoLocal,
            C::GizmoSnap,
            C::LevelPlaceFile,
            C::Export,
            C::Unpack,
            C::Pack,
            C::CloseTab,
            C::Quit,
            C::Undo,
            C::Redo,
            C::Preferences,
            C::Palette,
            C::Back,
            C::Forward,
            C::ToggleFiles,
            C::ToggleDetails,
            C::ToggleChanges,
            C::ToggleLog,
            C::ShowWelcome,
            C::ThemeDark,
            C::ThemeLight,
            C::ThemeSystem,
            C::ZoomIn,
            C::ZoomOut,
            C::ZoomReset,
            C::Maximize,
            C::Fullscreen,
            C::ResetLayout,
            C::Search,
            C::NewSearch,
            C::LogicSearch,
            C::AllResources,
            C::LevelEditor,
            C::NewLevel,
            C::LogicEditor,
            C::ScriptEditor,
            C::Movies,
            C::Project,
            C::Mods,
            C::IntegrityCheck,
            C::CheckEdits,
            C::ReleaseCheck,
            C::Hashes,
            C::SaveFile,
            C::FamilyTree,
            C::Sounds,
            C::LineTimes,
            C::CrashReports,
            C::RebuildIndex,
            C::ApplyToGame,
            C::RevertGame,
            C::RestoreOriginals,
            C::Play,
            C::BuildPlay,
            C::RepeatPlay,
            C::PlayOptions,
            C::FindGames,
            C::NewStream,
            C::NewSimGroup,
            C::ZoneCell,
            C::CloneResources,
            C::AddResource,
            C::Tasks,
            C::WizardRetexture,
            C::WizardModel,
            C::WizardOutfit,
            C::WizardParams,
            C::WizardTexts,
            C::WizardPlace,
            C::WizardVoice,
            C::WizardSound,
            C::WizardDialogue,
            C::WizardZone,
            C::WizardMission,
            C::WizardCharacter,
            C::WizardCar,
            C::WizardScript,
            C::WizardVenue,
            C::WizardDistrict,
            C::WizardBlock,
            C::WizardBrooklyn,
            C::WizardCutscene,
            C::WizardScreens,
            C::WizardPackage,
            C::Learn,
            C::UserGuide,
            C::KnowledgeBase,
            C::Balance,
            C::Shortcuts,
            C::ShowLog,
            C::About,
        ];
        assert_eq!(all.len(), COMMANDS.len());
        for command in all {
            assert_eq!(
                COMMANDS.iter().filter(|s| s.command == command).count(),
                1,
                "{command:?}"
            );
            let key = command.spec().key;
            assert!(doctor_toolkit_mods::i18n::has_key(key), "no text for {key}");
        }
        for menu in Menu::ALL {
            assert!(doctor_toolkit_mods::i18n::has_key(menu.key()));
            assert!(COMMANDS.iter().any(|s| s.menu == menu), "{menu:?} is empty");
        }
    }

    #[test]
    fn shortcuts_do_not_conflict() {
        let mut seen: Vec<(KeyboardShortcut, Command)> = Vec::new();
        for spec in COMMANDS {
            for &shortcut in spec.shortcuts {
                if let Some((_, other)) = seen.iter().find(|(s, _)| *s == shortcut) {
                    panic!("{shortcut:?} is used by {other:?} and {:?}", spec.command);
                }
                seen.push((shortcut, spec.command));
            }
        }
    }

    #[test]
    fn text_editing_keys_are_left_to_text_fields() {
        // Keys a text field uses must not fire while one has the keyboard.
        let text_keys = [
            Key::Z,
            Key::Y,
            Key::A,
            Key::C,
            Key::V,
            Key::X,
            Key::ArrowLeft,
        ];
        for spec in COMMANDS {
            for shortcut in spec.shortcuts {
                if text_keys.contains(&shortcut.logical_key) {
                    assert_ne!(spec.scope, Scope::Global, "{:?}", spec.command);
                }
                // A key without Ctrl or Alt would be typed into text fields.
                let plain = !shortcut.modifiers.command && !shortcut.modifiers.alt;
                let function_key = format!("{:?}", shortcut.logical_key).starts_with('F');
                assert!(!plain || function_key, "{:?}", spec.command);
            }
        }
    }

    #[test]
    fn more_specific_shortcuts_are_tried_first() {
        let order = shortcut_order();
        let pos = |command: Command, key: Key, shift: bool| {
            order
                .iter()
                .position(|(k, s)| {
                    s.command == command && k.logical_key == key && k.modifiers.shift == shift
                })
                .unwrap()
        };
        assert!(pos(C::Redo, Key::Z, true) < pos(C::Undo, Key::Z, false));
        assert!(pos(C::OpenStream, Key::O, true) < pos(C::OpenGame, Key::O, false));
    }

    /// The table of capabilities (`data/toolkit/capabilities.toml`, see
    /// `docs/parity.md`) has every command of the menus and every wizard,
    /// and names none the editor does not have.
    #[test]
    fn every_command_and_wizard_is_in_the_table_of_capabilities() {
        use doctor_toolkit::parity::{self, Kind};

        let mut names: Vec<String> = COMMANDS.iter().map(|s| s.key.to_owned()).collect();
        for kind in crate::app::wizard::Kind::ALL {
            names.push(format!("wizard.{}", kind.slug()));
        }
        assert!(names.len() > 80, "{}", names.len());
        let problems = parity::table().check_names(
            Kind::Editor,
            names.iter().map(String::as_str),
            names.iter().map(String::as_str),
        );
        assert!(problems.is_empty(), "{}", problems.join("\n"));
    }
}
