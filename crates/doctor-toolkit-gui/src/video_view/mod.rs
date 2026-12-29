//! Movies: the game's `.vp6` movies with info, a player (built-in VP6
//! decoder, sound in sync), WAV/PNG export and replacement. A document tab
//! since stage 56 (`Pane::Movies`; a window before): the list and the
//! player in the tab, information, export and import in Details.

mod player;

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::mpsc::{Receiver, TryRecvError};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::resource::audio::wav;
use doctor_toolkit::resource::video::import::{self, AudioSource, Cut};
use doctor_toolkit::resource::video::source::Fit;
use doctor_toolkit::resource::video::{self, BuildOptions, MovieFile, MovieFrames, MovieInfo, vp6};
use doctor_toolkit::workspace::{Blob, FileKey, Workspace};
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;

use crate::sound_form::{Shown, SoundForm};
use player::Player;

struct Loaded {
    rel_path: String,
    version: Version,
    data: Arc<Vec<u8>>,
    info: Result<MovieInfo, String>,
}

/// Which contents of a movie were read: a replacement or an undo makes
/// another version, and the player starts over with it.
#[derive(Debug, Clone, PartialEq)]
enum Version {
    /// The workspace's.
    Workspace(Blob),
    /// The file in the game folder.
    Game(Option<(std::time::SystemTime, u64)>),
}

impl Version {
    fn of(movie: &MovieFile, ws: Option<&Workspace>) -> Self {
        match ws.and_then(|ws| ws.file_change(&FileKey::loose(&movie.rel_path))) {
            Some(change) => Self::Workspace(change.payload.clone()),
            None => Self::Game(
                std::fs::metadata(&movie.path)
                    .and_then(|m| Ok((m.modified()?, m.len())))
                    .ok(),
            ),
        }
    }
}

/// The movie as the workspace has it: its replacement, else what it was
/// before the workspace replaced it (the file may still have an edit that
/// was undone), else the file of the game.
fn read_movie(
    movie: &MovieFile,
    game: &GameInstance,
    ws: Option<&Workspace>,
) -> Result<Vec<u8>, String> {
    let key = FileKey::loose(&movie.rel_path);
    if let Some(ws) = ws {
        let mut edits = ws.operations().iter().flat_map(|op| &op.file_edits);
        if ws.file_change(&key).is_some() || edits.any(|f| f.key == key) {
            return ws.current_file(game, &key).map_err(|e| e.to_string());
        }
    }
    std::fs::read(&movie.path).map_err(|e| format!("{}: {e}", movie.path.display()))
}

/// An import on its worker thread.
struct Job {
    /// The game it was started for.
    root: PathBuf,
    rx: Receiver<Result<Result<MovieImport, String>, String>>,
}

#[derive(Default)]
pub struct MoviesWindow {
    pub open: bool,
    root: Option<PathBuf>,
    movies: Vec<MovieFile>,
    selected: Option<usize>,
    loaded: Option<Loaded>,
    player: Option<Player>,
    /// Frame to show when the player starts.
    start_frame: usize,
    /// Start playing as soon as the player exists (double click, preset).
    autoplay: bool,
    /// The picture over the whole editor window.
    full: bool,
    volume: Option<(f32, bool)>,
    quantizer: u8,
    audio: AudioChoice,
    /// The part and the loudness of an import.
    form: SoundForm,
    fit: Fit,
    /// Language of a subtitle file.
    language: String,
    subtitles: Option<SubtitleRequest>,
    /// The movie whose subtitles are to be shown on a scale of time.
    times: Option<String>,
    job: Option<Job>,
    message: String,
    /// `DOCTOR_TOOLKIT_GUI_MOVIES=<name>[:<frame>][,play][,full]` selects a
    /// movie at start.
    pending: Option<(String, usize)>,
}

/// A movie built by Import; the app records it in the workspace.
pub struct MovieImport {
    /// Path relative to the game directory (`movies/common/mainmenu.vp6`).
    pub rel_path: String,
    pub data: Vec<u8>,
    pub label: String,
    pub message: String,
}

/// Subtitles to put into the workspace, or to save as a file: the app has
/// the string tables.
pub struct SubtitleRequest {
    pub movie: String,
    pub language: String,
    pub file: PathBuf,
    pub save: bool,
}

#[derive(Default, Clone, Copy, PartialEq, Eq)]
enum AudioChoice {
    /// The new video's sound, else the old movie's.
    #[default]
    Keep,
    /// The old movie's.
    Old,
    None,
    File,
}

impl MoviesWindow {
    pub fn new() -> Self {
        let env = std::env::var("DOCTOR_TOOLKIT_GUI_MOVIES").ok();
        let mut options = env.as_deref().unwrap_or("").split(',');
        let target = options.next().unwrap_or("");
        let flags: Vec<&str> = options.collect();
        let pending = Some(target)
            .filter(|s| !s.is_empty() && *s != "1")
            .map(|s| match s.rsplit_once(':') {
                Some((name, frame)) if frame.parse::<usize>().is_ok() => {
                    (name.to_owned(), frame.parse().unwrap_or(0))
                }
                _ => (s.to_owned(), 0),
            });
        Self {
            open: env.is_some(),
            autoplay: flags.contains(&"play"),
            full: flags.contains(&"full"),
            quantizer: 52,
            language: "en".to_owned(),
            pending,
            ..Default::default()
        }
    }

    pub fn take_times(&mut self) -> Option<String> {
        self.times.take()
    }

    pub fn take_subtitles(&mut self) -> Option<SubtitleRequest> {
        self.subtitles.take()
    }

    pub fn say(&mut self, message: String) {
        self.message = message;
    }

    /// Waiting for a picture (screenshots wait for it).
    pub fn busy(&self) -> bool {
        self.open && self.player.as_ref().is_some_and(Player::busy)
    }

    /// Keeps the list and the player going while the Movies tab is open
    /// (stage 56: a tab, a window before), an import also while it is
    /// closed. Returns a finished import for the app to record.
    pub fn update(
        &mut self,
        ctx: &egui::Context,
        game: &GameInstance,
        ws: Option<&Workspace>,
    ) -> Option<MovieImport> {
        let root = game.root();
        let finished = self.poll_import(ctx, root);
        if !self.open {
            if let Some(p) = &mut self.player {
                p.stop();
            }
            return finished;
        }
        if self.root.as_deref() != Some(root) {
            if self.root.is_some() {
                self.leave_workspace();
            }
            self.root = Some(root.to_owned());
            self.movies = video::game_movies(root).unwrap_or_default();
            self.selected = None;
            self.loaded = None;
            self.player = None;
            if let Some((name, frame)) = self.pending.take() {
                self.selected = self.movies.iter().position(|m| m.rel_path.contains(&name));
                self.start_frame = frame;
            }
        }
        self.load_selected(ctx, game, ws);
        if let Some(p) = &mut self.player {
            p.update(ctx);
        }
        if self.full && self.player.is_some() {
            self.full_window(ctx);
        } else {
            self.full = false;
        }
        finished
    }

    /// The result of an import, once it is there.
    fn poll_import(&mut self, ctx: &egui::Context, root: &Path) -> Option<MovieImport> {
        let job = self.job.as_ref()?;
        let result = match job.rx.try_recv() {
            Ok(result) => result.and_then(|r| r),
            Err(TryRecvError::Empty) => {
                ctx.request_repaint_after(std::time::Duration::from_millis(200));
                return None;
            }
            Err(TryRecvError::Disconnected) => Err(tr("movies.stopped").to_owned()),
        };
        let here = job.root == root;
        self.job = None;
        match result {
            Ok(_) if !here => {
                self.message = tr("movies.other_game").to_owned();
                None
            }
            Ok(done) => {
                self.message = done.message.clone();
                Some(done)
            }
            Err(e) => {
                self.message = trf("movies.import_failed", &[("error", &e)]);
                None
            }
        }
    }

    /// The Movies tab closed: the sound stops.
    pub fn close(&mut self) {
        self.open = false;
        if let Some(p) = &mut self.player {
            p.stop();
        }
    }

    /// Another game or workspace is opened: a movie being imported belongs
    /// to this one and is not recorded in the other.
    pub fn leave_workspace(&mut self) {
        if self.job.take().is_some() {
            self.message = tr("movies.import_left").to_owned();
        }
    }

    /// The Movies tab: the list on the left, the picture and the play bar;
    /// the information, export and import under them, or in Details when
    /// `details` (it is open and shows them).
    pub fn ui(&mut self, ui: &mut egui::Ui, details: bool) {
        egui::Panel::left(ui.scope_id().with("movie_list"))
            .resizable(true)
            .default_size(240.0)
            .show(ui, |ui| self.list(ui));
        egui::CentralPanel::default().show(ui, |ui| self.picture_ui(ui, details));
    }

    /// The selected movie's information and its export and import, for
    /// the Details panel.
    pub fn details_ui(&mut self, ui: &mut egui::Ui) {
        let Some(movie) = self.selected.and_then(|i| self.movies.get(i)).cloned() else {
            ui.label(RichText::new(tr("movies.select")).weak());
            return;
        };
        ui.strong(&movie.rel_path);
        self.info(ui);
        ui.separator();
        self.actions(ui, &movie);
    }

    /// The picture and the play bar over the editor window.
    fn full_window(&mut self, ctx: &egui::Context) {
        let Some(player) = &mut self.player else {
            return;
        };
        let mut exit = ctx.input(|i| i.key_pressed(egui::Key::Escape));
        egui::Area::new(egui::Id::unique("movie_full"))
            .order(egui::Order::Foreground)
            .fixed_pos(ctx.content_rect().min)
            .show(ctx, |ui| {
                let rect = ctx.content_rect();
                ui.set_min_size(rect.size());
                ui.painter().rect_filled(rect, 0.0, egui::Color32::BLACK);
                egui::Frame::NONE.inner_margin(6.0).show(ui, |ui| {
                    ui.set_width(rect.width() - 12.0);
                    let size = egui::vec2(rect.width() - 12.0, (rect.height() - 70.0).max(50.0));
                    if player.picture(ui, size) {
                        exit = true;
                    }
                    if player.controls(ui, true) {
                        exit = true;
                    }
                });
            });
        if exit {
            self.full = false;
        }
    }

    /// Reads the selected movie, again when it was replaced, and starts its
    /// player.
    fn load_selected(&mut self, ctx: &egui::Context, game: &GameInstance, ws: Option<&Workspace>) {
        let Some(movie) = self.selected.and_then(|i| self.movies.get(i)).cloned() else {
            return;
        };
        let version = Version::of(&movie, ws);
        if let Some(l) = &self.loaded
            && l.rel_path == movie.rel_path
        {
            if l.version == version {
                return;
            }
            // Another version of the same movie: at the same place.
            self.start_frame = self.player.as_ref().map_or(0, |p| p.frame);
        }
        let data = read_movie(&movie, game, ws);
        let info = match &data {
            Ok(data) => video::info(data).map_err(|e| e.to_string()),
            Err(e) => Err(e.clone()),
        };
        let data = Arc::new(data.unwrap_or_default());
        let has_video = info.as_ref().is_ok_and(|i| i.video.is_some());
        if let Some(p) = &self.player {
            self.volume = Some(p.volume());
        }
        self.player = None;
        if has_video {
            let (volume, muted) = self.volume.unwrap_or((1.0, false));
            let mut player = Player::new(
                ctx,
                &movie.rel_path,
                data.clone(),
                std::mem::take(&mut self.start_frame),
                volume,
                muted,
            );
            if std::mem::take(&mut self.autoplay) {
                player.play(ctx);
            }
            self.player = Some(player);
        }
        self.loaded = Some(Loaded {
            rel_path: movie.rel_path.clone(),
            version,
            data,
            info,
        });
    }

    fn select(&mut self, index: usize) {
        if self.selected != Some(index) {
            self.selected = Some(index);
            self.start_frame = 0;
        }
    }

    fn list(&mut self, ui: &mut egui::Ui) {
        if self.movies.is_empty() {
            ui.label(RichText::new(tr("movies.none")).weak());
            return;
        }
        let mut clicked = None;
        let mut double = None;
        egui::ScrollArea::vertical().show(ui, |ui| {
            for (i, m) in self.movies.iter().enumerate() {
                let name = m.rel_path.trim_start_matches("movies/");
                let text = trf(
                    "movies.entry",
                    &[
                        ("name", &name),
                        ("size", &format!("{:.1}", m.len as f64 / 1048576.0)),
                    ],
                );
                let r = ui
                    .selectable_label(self.selected == Some(i), text)
                    .on_hover_text(tr("movies.entry_hint"));
                if r.double_clicked() {
                    double = Some(i);
                } else if r.clicked() {
                    clicked = Some(i);
                }
            }
        });
        if let Some(i) = clicked {
            self.select(i);
        }
        if let Some(i) = double {
            self.select(i);
            if let Some(p) = &mut self.player
                && self.loaded.as_ref().map(|l| &l.rel_path) == Some(&p.rel_path)
                && self.movies.get(i).map(|m| &m.rel_path) == Some(&p.rel_path)
            {
                p.play(ui.ctx());
            } else {
                self.autoplay = true;
            }
        }
    }

    fn picture_ui(&mut self, ui: &mut egui::Ui, details: bool) {
        let Some(movie) = self.selected.and_then(|i| self.movies.get(i)).cloned() else {
            ui.label(RichText::new(tr("movies.select")).weak());
            return;
        };
        if self.loaded.is_none() {
            return;
        }
        ui.heading(&movie.rel_path);
        if !details {
            self.info(ui);
            // Export and import below, the player fills the rest.
            egui::Panel::bottom(ui.scope_id().with("movie_actions"))
                .show(ui, |ui| self.actions(ui, &movie));
        }
        if let Some(player) = &mut self.player {
            let controls = 64.0;
            let size = egui::vec2(
                ui.available_width(),
                (ui.available_height() - controls).max(120.0),
            );
            if player.picture(ui, size) {
                self.full = true;
            }
            if player.controls(ui, false) {
                self.full = true;
            }
        }
    }

    /// Video and audio of the selected movie.
    fn info(&self, ui: &mut egui::Ui) {
        let Some(loaded) = self.loaded.as_ref() else {
            return;
        };
        match &loaded.info {
            Ok(info) => {
                if let Some(v) = &info.video {
                    ui.label(trf(
                        "movies.video_info",
                        &[
                            ("width", &v.header.width),
                            ("height", &v.header.height),
                            ("frames", &trn("count.frames", v.frames as u64, &[])),
                            ("keys", &v.key_frames),
                            ("fps", &format!("{:.3}", v.fps)),
                            ("seconds", &format!("{:.1}", v.duration)),
                        ],
                    ));
                }
                match &info.audio {
                    Some(a) => ui.label(trf(
                        "movies.audio_info",
                        &[
                            ("codec", &a.codec),
                            (
                                "channels",
                                &trn("sound.channels", a.header.channels as u64, &[]),
                            ),
                            ("rate", &a.header.sample_rate),
                            ("seconds", &format!("{:.1}", a.duration)),
                        ],
                    )),
                    None => ui.label(tr("movies.audio_none")),
                };
            }
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
            }
        }
    }

    fn actions(&mut self, ui: &mut egui::Ui, movie: &MovieFile) {
        ui.add_space(4.0);
        let busy = self.job.is_some();
        ui.horizontal(|ui| {
            if ui.button(tr("movies.export_audio")).clicked() {
                self.message = self.export_audio(movie);
            }
            if ui
                .add_enabled(
                    self.player.is_some(),
                    egui::Button::new(tr("movies.export_frame")),
                )
                .on_hover_text(tr("movies.export_frame_hint"))
                .clicked()
            {
                self.message = self.export_frame(movie);
            }
        });
        ui.collapsing(tr("movies.options"), |ui| {
            ui.horizontal(|ui| {
                ui.label(tr("movies.fit"))
                    .on_hover_text(tr("movies.fit_hint"));
                for (fit, key) in [
                    (Fit::Bars, "movies.fit_bars"),
                    (Fit::Fill, "movies.fit_fill"),
                    (Fit::Stretch, "movies.fit_stretch"),
                    (Fit::Keep, "movies.fit_keep"),
                ] {
                    ui.radio_value(&mut self.fit, fit, tr(key));
                }
            });
            self.form.ui(ui, "movie-import", Shown::default());
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("movies.new_audio"));
            ui.radio_value(&mut self.audio, AudioChoice::Keep, tr("movies.audio_keep"));
            ui.radio_value(&mut self.audio, AudioChoice::Old, tr("movies.audio_old"));
            ui.radio_value(&mut self.audio, AudioChoice::None, tr("movies.audio_drop"));
            ui.radio_value(&mut self.audio, AudioChoice::File, tr("movies.audio_file"));
            ui.add(egui::Slider::new(&mut self.quantizer, 20..=63).text(tr("movies.quality")));
        });
        ui.horizontal(|ui| {
            ui.add_enabled_ui(!busy, |ui| {
                if ui
                    .button(tr("movies.import_video"))
                    .on_hover_text(tr("movies.import_video_hint"))
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title(tr("movies.new_video_title"))
                        .pick_file()
                {
                    self.start_import(ui.ctx(), movie, Some(path));
                }
                if ui
                    .button(tr("movies.import_folder"))
                    .on_hover_text(tr("movies.import_folder_hint"))
                    .clicked()
                    && let Some(path) = rfd::FileDialog::new()
                        .set_title(tr("movies.import_folder"))
                        .pick_folder()
                {
                    self.start_import(ui.ctx(), movie, Some(path));
                }
                if ui
                    .button(tr("movies.replace_audio"))
                    .on_hover_text(tr("movies.replace_audio_hint"))
                    .clicked()
                {
                    self.audio = AudioChoice::File;
                    self.start_import(ui.ctx(), movie, None);
                }
            });
            if busy {
                ui.spinner();
                ui.label(tr("movies.encoding"));
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("movies.subtitles"))
                .on_hover_text(tr("movies.subtitles_hint"));
            ui.label(tr("movies.language"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.language).desired_width(36.0));
            let ready = !busy && !self.language.trim().is_empty();
            ui.add_enabled_ui(ready, |ui| {
                let dialog = || rfd::FileDialog::new().add_filter("SRT, WebVTT", &["srt", "vtt"]);
                let request = |file: PathBuf, save: bool| SubtitleRequest {
                    movie: movie.rel_path.clone(),
                    language: self.language.trim().to_owned(),
                    file,
                    save,
                };
                let mut made = None;
                if ui.button(tr("movies.subtitles_import")).clicked() {
                    made = dialog().pick_file().map(|f| request(f, false));
                }
                if ui.button(tr("movies.subtitles_export")).clicked() {
                    made = dialog()
                        .set_file_name(format!("{}.{}.srt", file_stem(movie), self.language))
                        .save_file()
                        .map(|f| request(f, true));
                }
                if made.is_some() {
                    self.subtitles = made;
                }
            });
            if ui
                .button(tr("line_times.open"))
                .on_hover_text(tr("line_times.open_hint"))
                .clicked()
            {
                self.times = Some(movie.rel_path.clone());
            }
        });
        if !self.message.is_empty() {
            ui.label(&self.message);
        }
    }

    fn export_audio(&self, movie: &MovieFile) -> String {
        let Some(loaded) = &self.loaded else {
            return String::new();
        };
        let pcm = match video::decode_audio(&loaded.data) {
            Ok(Some(p)) => p,
            Ok(None) => return tr("movies.no_audio_track").to_owned(),
            Err(e) => return trf("movies.audio_failed", &[("error", &e)]),
        };
        let stem = file_stem(movie);
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{stem}.wav"))
            .save_file()
        else {
            return String::new();
        };
        match std::fs::write(&path, wav(&pcm.samples, pcm.channels, pcm.sample_rate)) {
            Ok(()) => trf("movies.saved", &[("path", &path.display())]),
            Err(e) => trf("movies.save_failed", &[("error", &e)]),
        }
    }

    /// The frame at the play head as PNG.
    fn export_frame(&self, movie: &MovieFile) -> String {
        let Some(player) = &self.player else {
            return String::new();
        };
        let frame = player.frame;
        let png = MovieFrames::new(player.data().as_slice())
            .and_then(|mut f| f.display(frame))
            .and_then(|pic| pic.to_png());
        let png = match png {
            Ok(p) => p,
            Err(e) => return trf("movies.frame_failed", &[("error", &e)]),
        };
        let Some(path) = rfd::FileDialog::new()
            .set_file_name(format!("{}_{frame:05}.png", file_stem(movie)))
            .save_file()
        else {
            return String::new();
        };
        match std::fs::write(&path, png) {
            Ok(()) => trf("movies.saved", &[("path", &path.display())]),
            Err(e) => trf("movies.save_failed", &[("error", &e)]),
        }
    }

    fn start_import(
        &mut self,
        ctx: &egui::Context,
        movie: &MovieFile,
        video_path: Option<PathBuf>,
    ) {
        let options = match self.form.options(Shown::default()) {
            Ok(options) => options,
            Err(e) => {
                self.message = e;
                return;
            }
        };
        let cut = Cut {
            start: options.start,
            end: options.end,
            fit: self.fit,
            to_rate: None,
            normalize: options.normalize,
            gain: options.gain,
            fade_in: options.fade_in,
            fade_out: options.fade_out,
        };
        let audio = match self.audio {
            AudioChoice::Keep => AudioSource::Keep,
            AudioChoice::Old => AudioSource::Old,
            AudioChoice::None => AudioSource::None,
            AudioChoice::File => match rfd::FileDialog::new()
                .set_title(tr("movies.new_audio_title"))
                .pick_file()
            {
                Some(p) => AudioSource::File(p),
                None => return,
            },
        };
        let Some(loaded) = &self.loaded else { return };
        let original = loaded.data.as_ref().clone();
        let rel_path = movie.rel_path.clone();
        let quantizer = self.quantizer;
        let Some(root) = self.root.clone() else {
            return;
        };
        self.message.clear();
        // A panic of the encoder comes back as an error.
        let rx = crate::jobs::background(ctx, move || {
            let run = || -> Result<MovieImport, String> {
                let mut opts = BuildOptions {
                    encoder: vp6::EncoderConfig {
                        quantizer,
                        ..Default::default()
                    },
                    cut,
                    ..Default::default()
                };
                let imported =
                    import::build_from_files(video_path.as_deref(), &audio, &original, &mut opts)
                        .map_err(|e| e.to_string())?;
                let mut message = trf(
                    "movies.built",
                    &[
                        ("path", &rel_path),
                        (
                            "size",
                            &format!("{:.1}", imported.movie.len() as f64 / 1048576.0),
                        ),
                    ],
                );
                for w in imported.warnings {
                    message.push('\n');
                    message.push_str(&trf("movies.warning", &[("warning", &w)]));
                }
                Ok(MovieImport {
                    label: trf("movies.label", &[("path", &rel_path)]),
                    rel_path,
                    data: imported.movie,
                    message,
                })
            };
            run()
        });
        self.job = Some(Job { root, rx });
    }
}

fn file_stem(movie: &MovieFile) -> String {
    Path::new(&movie.rel_path)
        .file_stem()
        .map_or("movie".into(), |s| s.to_string_lossy().into_owned())
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::testing as mini;

    /// A movie of `frames` grey pictures.
    fn movie(frames: usize) -> Vec<u8> {
        let mut y4m = b"YUV4MPEG2 W48 H32 F30:1 Ip C420
"
        .to_vec();
        for t in 0..frames {
            y4m.extend(
                b"FRAME
",
            );
            y4m.extend(std::iter::repeat_n(60 + 20 * t as u8, 48 * 32));
            y4m.extend(std::iter::repeat_n(128, 48 * 32 / 2));
        }
        let mut reader = &y4m[..];
        let mut options = BuildOptions::default();
        let video = video::VideoInput::Y4m(&mut reader);
        video::build_movie(video, video::AudioInput::None, &mut options).unwrap()
    }

    struct Fixture {
        dir: PathBuf,
        ctx: egui::Context,
        game: GameInstance,
        ws: Workspace,
        window: MoviesWindow,
    }

    impl Drop for Fixture {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    const NAME: &str = "movies/common/intro.vp6";

    fn fixture(name: &str) -> Fixture {
        let dir = std::env::temp_dir().join(format!("dt-movies-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join("movies/common")).unwrap();
        mini::write_game(&dir).unwrap();
        std::fs::write(dir.join(NAME), movie(2)).unwrap();
        let game = GameInstance::open(&dir).unwrap();
        let ws = Workspace::create(dir.join("workspace"), &game).unwrap();
        let mut window = MoviesWindow {
            open: true,
            ..Default::default()
        };
        let ctx = egui::Context::default();
        window.update(&ctx, &game, Some(&ws));
        window.selected = Some(0);
        Fixture {
            dir,
            ctx,
            game,
            ws,
            window,
        }
    }

    impl Fixture {
        fn update(&mut self) -> Option<MovieImport> {
            self.window.update(&self.ctx, &self.game, Some(&self.ws))
        }

        fn frames(&self) -> usize {
            let info = self.window.loaded.as_ref().unwrap().info.as_ref().unwrap();
            info.video.as_ref().unwrap().frames as usize
        }

        fn job(&mut self) -> std::sync::mpsc::Sender<Result<Result<MovieImport, String>, String>> {
            let (tx, rx) = std::sync::mpsc::channel();
            self.window.job = Some(Job {
                root: self.dir.clone(),
                rx,
            });
            tx
        }
    }

    fn import(frames: usize) -> MovieImport {
        MovieImport {
            rel_path: NAME.into(),
            data: movie(frames),
            label: "a movie".into(),
            message: "built".into(),
        }
    }

    /// The player shows the replacement, the next one is built on it, and an
    /// undo brings the movie back.
    #[test]
    fn a_replaced_movie_is_the_one_shown() {
        let mut f = fixture("replaced");
        f.update();
        assert_eq!(f.frames(), 2);
        for frames in [3, 4] {
            let tx = f.job();
            tx.send(Ok(Ok(import(frames)))).unwrap();
            let done = f.update().expect("a finished import");
            let key = FileKey::loose(&done.rel_path);
            f.ws.set_file(&f.game, &key, done.data, &done.label)
                .unwrap();
            f.update();
            assert_eq!(f.frames(), frames);
            // What `start_import` builds on.
            let base = f.window.loaded.as_ref().unwrap().data.clone();
            assert_eq!(*base, movie(frames));
        }
        f.ws.undo().unwrap();
        f.update();
        assert_eq!(f.frames(), 3);
        f.ws.undo().unwrap();
        f.update();
        assert_eq!(f.frames(), 2);
    }

    /// Closing the tab does not lose an import that is still running.
    #[test]
    fn an_import_is_recorded_with_the_tab_closed() {
        let mut f = fixture("closed");
        f.update();
        let tx = f.job();
        assert!(f.update().is_none());
        f.window.close();
        tx.send(Ok(Ok(import(3)))).unwrap();
        assert!(f.update().is_some());
        assert!(f.window.job.is_none());
        // An import for another game is not put into this one.
        let tx = f.job();
        f.window.job.as_mut().unwrap().root = "/another/game".into();
        tx.send(Ok(Ok(import(3)))).unwrap();
        assert!(f.update().is_none());
        assert_eq!(f.window.message, tr("movies.other_game"));
    }

    /// An import that dies says so, and another one can be started.
    #[test]
    fn a_lost_import_is_an_error() {
        let mut f = fixture("lost");
        f.update();
        drop(f.job());
        assert!(f.update().is_none());
        assert!(f.window.job.is_none());
        assert!(f.window.message.contains(tr("movies.stopped")));
        let tx = f.job();
        tx.send(Err("a panic".into())).unwrap();
        assert!(f.update().is_none());
        assert!(f.window.job.is_none() && f.window.message.contains("a panic"));
    }
}
