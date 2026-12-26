//! Settings of the editor, kept between runs in
//! `$XDG_CONFIG_HOME/doctor-toolkit/settings.toml` (`~/.config/doctor-toolkit`;
//! `%APPDATA%\doctor-toolkit` on Windows, `~/Library/Application Support/doctor-toolkit`
//! on macOS), or in `$DOCTOR_TOOLKIT_CONFIG_DIR`.
//!
//! The file is plain TOML that may be edited by hand; unknown keys are
//! ignored and missing ones take their defaults. The layout of tabs and
//! panels is machine-written and lives next to it in `layout.json`.
//!
//! The screenshot and self-test modes (`DOCTOR_TOOLKIT_GUI_SHOT`,
//! `DOCTOR_TOOLKIT_GUI_SELFTEST`) neither read nor write the files unless
//! `DOCTOR_TOOLKIT_CONFIG_DIR` is set, so they always start from the defaults.

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use doctor_toolkit::level::ZoneSet;
use doctor_toolkit::play::PlayConfig;
use doctor_toolkit::project::EditorCamera;
use doctor_toolkit_mods::i18n::trf;
use serde::{Deserialize, Serialize};

/// Version of the settings file.
const VERSION: u32 = 1;

/// Games remembered in File → Recent games.
pub const RECENT_LIMIT: usize = 10;

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Settings {
    /// Format version of this file.
    pub version: u32,
    /// `dark`, `light` or `system`.
    pub theme: Theme,
    pub compact: bool,
    pub content_queries: Vec<String>,
    /// Scale of the whole interface (Ctrl+Plus, Ctrl+Minus, Ctrl+0).
    pub ui_scale: f32,
    /// Interface language; empty for the system language (stage 20).
    pub language: String,
    /// `auto`, `wgpu` or `glow`; used at the next start.
    pub renderer: Renderer,
    /// Open the last game, its tabs and selection at start.
    pub reopen_last: bool,
    pub last_game: Option<PathBuf>,
    /// Stream shown last, as its path in the game (`gf2/frontend.str`).
    pub last_stream: Option<String>,
    /// Resource selected last, as a workspace key (`stream:type:ids`).
    pub last_resource: Option<String>,
    /// Most recent first.
    pub recent_games: Vec<PathBuf>,
    /// Folders of the projects opened as the document (stage 106), most
    /// recent first.
    pub recent_projects: Vec<PathBuf>,
    /// The project that was open last; `None` when the game was open
    /// without one.
    pub last_project: Option<PathBuf>,
    pub window: Window,
    pub external_editors: ExternalEditors,
    pub export_dirs: ExportDirs,
    /// The level editor (stage 54).
    pub level: LevelSettings,
    /// The 3D views (stage 66).
    pub view: ViewSettings,
    /// Per game, by the game directory: how to play it, first-run answers.
    pub games: BTreeMap<String, GameSettings>,
}

/// Settings of one game.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct GameSettings {
    /// How Play starts the game, and whether it applies and reverts the workspace.
    pub play: PlayConfig,
    /// Do not offer the snapshot of the originals or the old toolkit's
    /// adoption again when the game is opened.
    pub skip_first_run: bool,
    /// Play shows the game in a tab of the editor (stage 33): on Linux on an
    /// X server of its own, on Windows its window inside the editor's. The
    /// size of its screen is `play.start.resolution` (1280×720 by default).
    pub in_tab: bool,
    /// Sets of zones saved in the level editor while no project is open
    /// (stage 113); a project keeps its own in `project.toml`.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub zone_sets: Vec<ZoneSet>,
    /// The zones the level editor loaded last without a project: stream
    /// names or `preset:<id>` (`doctor_toolkit::level::presets`). The level
    /// tab opens with them.
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub last_zones: Vec<String>,
    /// Where the camera stood over them.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub last_camera: Option<EditorCamera>,
}

impl Default for GameSettings {
    fn default() -> Self {
        Self {
            play: PlayConfig::default(),
            skip_first_run: false,
            in_tab: in_tab_by_default(),
            zone_sets: Vec::new(),
            last_zones: Vec::new(),
            last_camera: None,
        }
    }
}

/// Linux has the nested X server; Windows embedding is opt-in. Tests start
/// fake games, not X servers.
fn in_tab_by_default() -> bool {
    cfg!(all(unix, not(target_os = "macos"), not(test)))
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            version: VERSION,
            theme: Theme::Dark,
            compact: false,
            content_queries: Vec::new(),
            ui_scale: 1.0,
            language: String::new(),
            renderer: Renderer::Auto,
            reopen_last: true,
            last_game: None,
            last_stream: None,
            last_resource: None,
            recent_games: Vec::new(),
            recent_projects: Vec::new(),
            last_project: None,
            window: Window::default(),
            external_editors: ExternalEditors::default(),
            export_dirs: ExportDirs::default(),
            level: LevelSettings::default(),
            view: ViewSettings::default(),
            games: BTreeMap::new(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Theme {
    Dark,
    Light,
    System,
}

impl Theme {
    pub fn preference(self) -> egui::ThemePreference {
        match self {
            Self::Dark => egui::ThemePreference::Dark,
            Self::Light => egui::ThemePreference::Light,
            Self::System => egui::ThemePreference::System,
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Renderer {
    /// wgpu when an adapter exists, otherwise OpenGL.
    Auto,
    Wgpu,
    Glow,
}

/// Size and place of the main window.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Window {
    pub width: f32,
    pub height: f32,
    /// Position of the outer top left corner; not every window system reports it.
    pub x: Option<f32>,
    pub y: Option<f32>,
    pub maximized: bool,
}

impl Default for Window {
    fn default() -> Self {
        Self {
            width: 1200.0,
            height: 760.0,
            x: None,
            y: None,
            maximized: true,
        }
    }
}

/// Programs that open exported files (stage 22); an empty command means the
/// desktop's default program. `{file}` in a command is the file.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExternalEditors {
    pub image: String,
    pub model: String,
    pub text: String,
    pub audio: String,
}

/// Folders the file dialogs start in; remembered from the last use.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ExportDirs {
    /// Export and unpack of resources.
    pub export: Option<PathBuf>,
    /// Raw extraction of a stream's resources.
    pub extract: Option<PathBuf>,
    /// Folders packed back into the workspace.
    pub pack: Option<PathBuf>,
    /// Images, models and other files imported.
    pub import: Option<PathBuf>,
}

/// Settings of the level editor.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct LevelSettings {
    /// The camera of the level view as before stage 54: right or middle
    /// drag looks round, W A S D Q E always fly, 1 2 3 choose the gizmo;
    /// off (the default): as in Unreal Engine — the letters fly only while
    /// the right button is held, Q W E R choose the gizmo.
    pub classic_camera: bool,
}

/// Settings of the 3D views.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default)]
pub struct ViewSettings {
    /// Shade as the game does: its light, sky and fog by the time of day
    /// (stage 66). Off: the simple shading of earlier versions (weak
    /// graphics cards, looking at textures as they are).
    pub game_look: bool,
}

impl Default for ViewSettings {
    fn default() -> Self {
        Self { game_look: true }
    }
}

impl Settings {
    /// Reads settings; a missing file gives the defaults. What cannot be read
    /// of a file (a mistake, a value of a newer version) gets its default
    /// and is named in the error; the rest is taken. The file will be
    /// written over, so such a file, and one of a newer version, is copied
    /// to `settings.toml.bak` first.
    pub fn load(path: &Path) -> (Self, Option<String>) {
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) if error.kind() == std::io::ErrorKind::NotFound => {
                return (Self::default(), None);
            }
            Err(error) => {
                return (
                    Self::default(),
                    Some(format!("{}: {error}", path.display())),
                );
            }
        };
        let (settings, problems) = match toml::from_str::<Settings>(&text) {
            Ok(settings) => (settings, Vec::new()),
            Err(error) => match text.parse::<toml::Table>() {
                Ok(table) => Self::salvage(table),
                Err(_) => (Self::default(), vec![error.to_string()]),
            },
        };
        let newer = settings.version > VERSION;
        if problems.is_empty() && !newer {
            return (settings.sanitized(), None);
        }
        let copy = keep_copy(path);
        let error = (!problems.is_empty()).then(|| {
            format!(
                "{}: {}; {copy}",
                path.display(),
                problems.join("; ").replace('\n', " ")
            )
        });
        (settings.sanitized(), error)
    }

    /// The settings of a file with values that do not read: every value that
    /// does, and what is wrong with the others.
    fn salvage(table: toml::Table) -> (Self, Vec<String>) {
        fn at<'a>(root: &'a mut toml::Table, path: &[String]) -> &'a mut toml::Table {
            path.iter().fold(root, |table, key| {
                table
                    .get_mut(key)
                    .and_then(toml::Value::as_table_mut)
                    .expect("a table was put here")
            })
        }
        fn add(
            root: &mut toml::Table,
            path: &mut Vec<String>,
            table: toml::Table,
            problems: &mut Vec<String>,
        ) {
            for (key, value) in table {
                at(root, path).insert(key.clone(), value.clone());
                let Err(error) = root.clone().try_into::<Settings>() else {
                    continue;
                };
                // A table: what can be read of it.
                if let toml::Value::Table(inner) = value {
                    at(root, path).insert(key.clone(), toml::Value::Table(toml::Table::new()));
                    if root.clone().try_into::<Settings>().is_ok() {
                        path.push(key);
                        add(root, path, inner, problems);
                        path.pop();
                        continue;
                    }
                }
                at(root, path).remove(&key);
                let name = path.iter().chain([&key]).cloned().collect::<Vec<_>>();
                problems.push(format!("{}: {}", name.join("."), error.to_string().trim()));
            }
        }
        let (mut root, mut problems) = (toml::Table::new(), Vec::new());
        add(&mut root, &mut Vec::new(), table, &mut problems);
        (root.try_into().unwrap_or_default(), problems)
    }

    /// Writes the settings through a temporary file, so a crash never leaves
    /// half a file.
    pub fn save(&self, path: &Path) -> std::io::Result<()> {
        let text = toml::to_string_pretty(self).map_err(std::io::Error::other)?;
        write_atomic(path, text.as_bytes())
    }

    fn sanitized(mut self) -> Self {
        if !(0.5..=3.0).contains(&self.ui_scale) {
            self.ui_scale = 1.0;
        }
        self.recent_games.truncate(RECENT_LIMIT);
        self.version = VERSION;
        self
    }

    /// The settings of the game in `dir`.
    pub fn game(&self, dir: &Path) -> GameSettings {
        self.games
            .get(&dir.to_string_lossy().into_owned())
            .cloned()
            .unwrap_or_default()
    }

    /// The settings of the game in `dir`, also when they were saved under
    /// another name of the folder: a link to it, a short name on Windows.
    /// Asks the disk, so not for every frame.
    pub fn game_in_folder(&self, dir: &Path) -> GameSettings {
        if let Some(game) = self.games.get(&*dir.to_string_lossy()) {
            return game.clone();
        }
        let Ok(real) = std::fs::canonicalize(dir) else {
            return GameSettings::default();
        };
        self.games
            .iter()
            .find(|(d, _)| std::fs::canonicalize(d).is_ok_and(|d| d == real))
            .map(|(_, game)| game.clone())
            .unwrap_or_default()
    }

    /// The settings of the game in `dir`, to change.
    pub fn game_mut(&mut self, dir: &Path) -> &mut GameSettings {
        self.games
            .entry(dir.to_string_lossy().into_owned())
            .or_default()
    }

    /// Puts `dir` first in the recent games and makes it the last game.
    pub fn add_recent(&mut self, dir: &Path) {
        self.recent_games.retain(|d| d != dir);
        self.recent_games.insert(0, dir.to_owned());
        self.recent_games.truncate(RECENT_LIMIT);
        if self.last_game.as_deref() != Some(dir) {
            self.last_stream = None;
            self.last_resource = None;
        }
        self.last_game = Some(dir.to_owned());
    }

    /// Puts the project in `dir` first in the recent projects and makes it
    /// the last project.
    pub fn add_recent_project(&mut self, dir: &Path) {
        self.recent_projects.retain(|d| d != dir);
        self.recent_projects.insert(0, dir.to_owned());
        self.recent_projects.truncate(RECENT_LIMIT);
        self.last_project = Some(dir.to_owned());
    }
}

/// Writes `bytes` to `path` through a temporary file in the same folder.
pub fn write_atomic(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    if let Some(dir) = path.parent() {
        std::fs::create_dir_all(dir)?;
    }
    let tmp = path.with_extension(format!("tmp{}", std::process::id()));
    std::fs::write(&tmp, bytes)?;
    std::fs::rename(&tmp, path)
}

/// Copies a settings file that is going to be written over although not all
/// of it was read to `<name>.bak`; tells where the copy is.
pub fn keep_copy(path: &Path) -> String {
    let mut name = path.as_os_str().to_owned();
    name.push(".bak");
    let copy = PathBuf::from(name);
    match std::fs::copy(path, &copy) {
        Ok(_) => trf("app.settings_copy", &[("path", &copy.display())]),
        Err(error) => trf(
            "app.settings_no_copy",
            &[("path", &copy.display()), ("error", &error)],
        ),
    }
}

/// Folder of the settings files; `None` when no home folder is known.
pub fn config_dir() -> Option<PathBuf> {
    doctor_toolkit_mods::config_dir()
}

/// Where the settings of this run are read from and written to.
#[derive(Debug, Clone)]
pub struct Store {
    /// `None`: the settings live only in memory (screenshot and test modes).
    pub dir: Option<PathBuf>,
}

impl Store {
    /// The store for this run: the config folder, unless an automatic mode
    /// runs without an explicit `DOCTOR_TOOLKIT_CONFIG_DIR`.
    pub fn for_run() -> Self {
        let automatic = ["DOCTOR_TOOLKIT_GUI_SHOT", "DOCTOR_TOOLKIT_GUI_SELFTEST"]
            .iter()
            .any(|v| std::env::var_os(v).is_some());
        let explicit = std::env::var_os("DOCTOR_TOOLKIT_CONFIG_DIR").is_some();
        Self {
            dir: if automatic && !explicit {
                None
            } else {
                config_dir()
            },
        }
    }

    pub fn settings_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("settings.toml"))
    }

    pub fn layout_path(&self) -> Option<PathBuf> {
        self.dir.as_ref().map(|d| d.join("layout.json"))
    }

    pub fn load(&self) -> (Settings, Option<String>) {
        match self.settings_path() {
            Some(path) => Settings::load(&path),
            None => (Settings::default(), None),
        }
    }

    pub fn save(&self, settings: &Settings) -> Result<(), String> {
        match self.settings_path() {
            Some(path) => settings
                .save(&path)
                .map_err(|e| format!("{}: {e}", path.display())),
            None => Ok(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("dt-settings-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    #[test]
    fn a_game_is_found_by_another_name_of_its_folder() {
        let dir = temp_dir("folder-names");
        std::fs::create_dir_all(dir.join("game/gf2")).unwrap();
        std::fs::create_dir_all(dir.join("other")).unwrap();
        let mut settings = Settings::default();
        let game = settings.game_mut(&dir.join("game"));
        game.in_tab = !game.in_tab;
        let expected = settings.game(&dir.join("game"));
        assert_ne!(expected, GameSettings::default());
        assert_eq!(settings.game_in_folder(&dir.join("game")), expected);
        assert_eq!(settings.game_in_folder(&dir.join("game/gf2/..")), expected);
        for other in ["other", "missing"] {
            let found = settings.game_in_folder(&dir.join(other));
            assert_eq!(found, GameSettings::default());
        }
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn round_trip() {
        let dir = temp_dir("round-trip");
        let path = dir.join("settings.toml");
        let mut settings = Settings {
            theme: Theme::Light,
            ui_scale: 1.25,
            renderer: Renderer::Glow,
            ..Settings::default()
        };
        settings.add_recent(Path::new("/games/a"));
        settings.add_recent(Path::new("/games/b"));
        settings.last_stream = Some("gf2/frontend.str".into());
        settings.last_resource =
            Some("gf2/frontend:apx:00000000.00000000.00000000.12345678".into());
        settings.window.maximized = false;
        settings.window.x = Some(10.0);
        settings.external_editors.image = "gimp {file}".into();
        settings.export_dirs.export = Some("/tmp/out".into());
        let game = settings.game_mut(Path::new("/games/a"));
        game.play.method = doctor_toolkit::play::LaunchMethod::Wine {
            prefix: Some("/prefixes/gf2".into()),
            wine: None,
            dll_overrides: Some("dinput8=n,b".into()),
        };
        game.play.apply_before = true;
        game.skip_first_run = true;
        game.zone_sets = vec![ZoneSet {
            name: "the yard".into(),
            streams: vec!["gf2/town".into(), "gf2/town/yard".into()],
        }];
        game.last_zones = vec!["preset:gf2/town".into()];
        game.last_camera = Some(EditorCamera {
            eye: [1.0, 2.5, -3.0],
            yaw: 0.5,
            pitch: -0.25,
        });
        settings.game_mut(Path::new("/games/b")).play.method =
            doctor_toolkit::play::LaunchMethod::Steam { app_id: 24830 };
        settings.save(&path).unwrap();
        let (loaded, error) = Settings::load(&path);
        assert_eq!(error, None);
        assert_eq!(loaded, settings);
        assert_eq!(
            loaded.recent_games,
            [PathBuf::from("/games/b"), PathBuf::from("/games/a")]
        );
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn missing_partial_and_broken_files() {
        let dir = temp_dir("partial");
        let path = dir.join("settings.toml");
        assert_eq!(Settings::load(&path), (Settings::default(), None));
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(&path, "theme = \"light\"\nui_scale = 9.0\nfuture_key = 1\n").unwrap();
        let (loaded, error) = Settings::load(&path);
        assert_eq!(error, None);
        assert_eq!(loaded.theme, Theme::Light);
        assert_eq!(loaded.ui_scale, 1.0, "out-of-range scale falls back");
        assert!(loaded.reopen_last);
        std::fs::write(&path, "theme = 3").unwrap();
        let (loaded, error) = Settings::load(&path);
        assert_eq!(loaded, Settings::default());
        assert!(error.is_some());
        std::fs::remove_dir_all(&dir).unwrap();
    }

    /// A09-14: one value of a newer version does not cost the others, and the
    /// file is kept aside before it is written over.
    #[test]
    fn a_value_that_does_not_read_costs_only_itself() {
        let dir = temp_dir("salvage");
        let path = dir.join("settings.toml");
        let mut settings = Settings {
            ui_scale: 1.5,
            ..Settings::default()
        };
        settings.add_recent(Path::new("/games/a"));
        settings.game_mut(Path::new("/games/a")).skip_first_run = true;
        settings.save(&path).unwrap();
        let text = std::fs::read_to_string(&path)
            .unwrap()
            .replace("theme = \"dark\"", "theme = \"solarized\"")
            .replace("skip_first_run = true", "skip_first_run = true\nin_tab = 7");
        let text = text.replacen("in_tab = false\n", "", 1);
        std::fs::write(&path, &text).unwrap();
        let (loaded, error) = Settings::load(&path);
        let error = error.unwrap();
        assert!(
            error.contains("theme") && error.contains("in_tab"),
            "{error}"
        );
        assert_eq!(loaded.theme, Theme::Dark);
        assert_eq!(loaded.ui_scale, 1.5);
        assert_eq!(loaded.recent_games, settings.recent_games);
        assert!(loaded.game(Path::new("/games/a")).skip_first_run);
        let copy = dir.join("settings.toml.bak");
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), text);
        // A file of a newer version reads; its copy has what this one drops.
        let newer = "version = 9\nui_scale = 1.25\nfuture = \"x\"\n";
        std::fs::write(&path, newer).unwrap();
        let (loaded, error) = Settings::load(&path);
        assert_eq!((loaded.ui_scale, error), (1.25, None));
        assert_eq!(std::fs::read_to_string(&copy).unwrap(), newer);
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn recent_games_are_unique_and_bounded() {
        let mut settings = Settings::default();
        for i in 0..15 {
            settings.add_recent(Path::new(&format!("/g/{i}")));
        }
        settings.add_recent(Path::new("/g/7"));
        assert_eq!(settings.recent_games.len(), RECENT_LIMIT);
        assert_eq!(settings.recent_games[0], PathBuf::from("/g/7"));
        assert_eq!(
            settings
                .recent_games
                .iter()
                .filter(|p| p.ends_with("7"))
                .count(),
            1
        );
    }
}
