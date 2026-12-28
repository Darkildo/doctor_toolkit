//! The parts of the Sound window that take sound files: the import of one
//! recording with its options, the music and radio, and tables of voice
//! lines.

use std::path::PathBuf;

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::music::{
    self, Library, ListKind, MusicAdd, MusicChange, MusicReplace, TrackList,
};
use doctor_toolkit::sound_import::{self, Note, SoundReport, Source};
use doctor_toolkit::voice_table::{self, VoiceImportOptions, VoiceReport, VoiceTableOptions};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::RichText;

use super::{BrowserApp, Level};
use crate::sound_form::{Shown, SoundForm, note_text, outcome_ui, pick_file};

/// Tracks shown of a list before it is opened.
const REPORT_LINES: usize = 40;

/// What a recording is imported for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum Target {
    /// Instead of a file of the archives, or of sound `<bank>#<number>`.
    Sound(String),
    /// Instead of a recording of the music, by name.
    Track(String),
    /// A new recording of a list of the music.
    NewTrack(String),
}

/// The import of one recording: a window over the Sound window.
#[derive(Default)]
pub(crate) struct ImportWindow {
    target: Option<Target>,
    file: String,
    form: SoundForm,
    /// Name of a new track.
    name: String,
    volume: String,
    markers: String,
    /// What a check or the last import gave.
    outcome: Option<(SoundReport, Vec<Note>, Vec<String>)>,
    error: Option<String>,
    done: Option<String>,
}

impl ImportWindow {
    pub fn open(target: Target) -> Self {
        Self {
            target: Some(target),
            volume: "1".to_owned(),
            ..Self::default()
        }
    }

    pub fn set_file(&mut self, file: String) {
        self.file = file;
    }

    fn shown(target: &Target) -> Shown {
        let bank = matches!(target, Target::Sound(name) if name.contains('#'));
        Shown {
            loops: true,
            introduction: !bank,
            pairs: !bank,
            like: true,
            silence: true,
        }
    }
}

/// A button of the import window.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Pressed {
    Check,
    Record,
}

/// The state of the page with the music.
#[derive(Default)]
pub(crate) struct MusicPage {
    pub library: Option<Library>,
    filter: String,
    /// Text fields of a new station: city and songs.
    city: String,
    songs: String,
}

/// What the page with the music asks for.
#[derive(Debug, Clone, PartialEq)]
pub(crate) enum MusicAction {
    Import(Target),
    Remove { list: String, name: String },
    AddStation { city: String, songs: Vec<String> },
}

fn list_title(list: &TrackList) -> String {
    let kind = tr(match list.kind {
        ListKind::Radio => "music.radio",
        ListKind::Ads => "music.ads",
        ListKind::News => "music.news",
        ListKind::Dj => "music.dj",
        ListKind::Venue => "music.venue",
        ListKind::Underscore => "music.underscore",
        ListKind::Other => "music.other",
    });
    let city = match list.city.as_str() {
        "cuba" => tr("music.cuba"),
        "mia" => tr("music.mia"),
        "queens" => tr("music.queens"),
        _ => "",
    };
    let mut parts = vec![kind.to_owned()];
    if !city.is_empty() {
        parts.push(city.to_owned());
    }
    if let Some(n) = list.station {
        parts.push(trf("music.station_n", &[("n", &n)]));
    }
    parts.extend(list.call.clone());
    match list.part.as_deref() {
        Some("day") => parts.push(tr("music.day").to_owned()),
        Some("night") => parts.push(tr("music.night").to_owned()),
        Some(other) => parts.push(other.to_owned()),
        None => {}
    }
    parts.join(" · ")
}

impl MusicPage {
    pub fn ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<MusicAction>) {
        ui.label(RichText::new(tr("music.note")).weak());
        let Some(library) = &self.library else { return };
        ui.horizontal(|ui| {
            ui.label(tr("sounds.filter"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                    .desired_width(260.0)
                    .hint_text(tr("music.filter_hint")),
            );
        });
        ui.collapsing(tr("music.add_station"), |ui| {
            ui.label(RichText::new(tr("music.station_note")).weak());
            ui.horizontal(|ui| {
                for (city, key) in [
                    ("queens", "music.queens"),
                    ("cuba", "music.cuba"),
                    ("mia", "music.mia"),
                ] {
                    ui.selectable_value(&mut self.city, city.to_owned(), tr(key));
                }
            });
            ui.horizontal(|ui| {
                ui.label(tr("music.songs"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.songs)
                        .desired_width(420.0)
                        .hint_text("corazon, burnin"),
                );
                let songs: Vec<String> = self
                    .songs
                    .split([',', ' '])
                    .map(str::trim)
                    .filter(|s| !s.is_empty())
                    .map(str::to_owned)
                    .collect();
                let ready = !songs.is_empty() && !self.city.is_empty();
                if ui
                    .add_enabled(ready, egui::Button::new(tr("music.add_station_button")))
                    .clicked()
                {
                    actions.push(MusicAction::AddStation {
                        city: self.city.clone(),
                        songs,
                    });
                }
            });
        });
        ui.separator();
        let filter = self.filter.trim().to_lowercase();
        let has = |text: &str| filter.is_empty() || text.to_lowercase().contains(&filter);
        egui::ScrollArea::vertical()
            .id_salt("music-lists")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for list in &library.lists {
                    let title = list_title(list);
                    let whole = has(&title) || has(&list.id);
                    let tracks: Vec<_> = (list.tracks.iter())
                        .filter(|t| whole || has(&t.name))
                        .collect();
                    if tracks.is_empty() {
                        continue;
                    }
                    let count = trn("music.tracks", list.tracks.len() as u64, &[]);
                    egui::CollapsingHeader::new(format!("{title}  ({count})"))
                        .id_salt(&list.id)
                        .default_open(!filter.is_empty())
                        .show(ui, |ui| {
                            for track in tracks {
                                ui.horizontal(|ui| {
                                    if ui.small_button(tr("sounds.replace")).clicked() {
                                        actions.push(MusicAction::Import(Target::Track(
                                            track.name.clone(),
                                        )));
                                    }
                                    if ui
                                        .add_enabled(
                                            list.tracks.len() > 1,
                                            egui::Button::new(tr("music.remove")).small(),
                                        )
                                        .on_hover_text(tr("music.remove_hint"))
                                        .clicked()
                                    {
                                        actions.push(MusicAction::Remove {
                                            list: list.id.clone(),
                                            name: track.name.clone(),
                                        });
                                    }
                                    ui.monospace(&track.name);
                                    ui.weak(length(track.ms));
                                    if let Some(v) = track.volume {
                                        ui.weak(trf("music.volume_n", &[("volume", &v)]));
                                    }
                                });
                            }
                            if ui.button(tr("music.add_track")).clicked() {
                                actions
                                    .push(MusicAction::Import(Target::NewTrack(list.id.clone())));
                            }
                            ui.label(RichText::new(&list.id).weak().small());
                        });
                }
                let cues: Vec<_> = (library.cues.iter())
                    .filter(|c| has(&c.name) || has(&c.id))
                    .collect();
                if cues.is_empty() {
                    return;
                }
                egui::CollapsingHeader::new(tr("music.cues"))
                    .default_open(!filter.is_empty())
                    .show(ui, |ui| {
                        ui.label(RichText::new(tr("music.cues_note")).weak());
                        for cue in cues {
                            ui.horizontal(|ui| {
                                if ui.small_button(tr("sounds.replace")).clicked() {
                                    actions
                                        .push(MusicAction::Import(Target::Track(cue.name.clone())));
                                }
                                ui.monospace(&cue.name);
                                if let Some((n, ms)) = cue.markers {
                                    ui.weak(trf(
                                        "music.marks",
                                        &[("n", &n), ("length", &length(ms))],
                                    ));
                                }
                                ui.weak(&cue.id);
                            });
                        }
                    });
            });
    }
}

fn length(ms: u32) -> String {
    format!("{}:{:02}", ms / 60_000, ms / 1000 % 60)
}

/// The state of the page with the table of voice lines.
#[derive(Default)]
pub(crate) struct VoicesPage {
    filter: String,
    languages: String,
    table: String,
    folder: String,
    partial: bool,
    form: SoundForm,
    report: Option<VoiceReport>,
}

/// What the page with the table asks for.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) enum VoicesAction {
    Export,
    Import { check: bool },
}

impl VoicesPage {
    pub fn set(&mut self, table: PathBuf) {
        self.table = table.display().to_string();
    }

    pub fn ui(&mut self, ui: &mut egui::Ui, actions: &mut Vec<VoicesAction>) {
        ui.label(RichText::new(tr("voices.note")).weak());
        ui.strong(tr("voices.export_title"));
        ui.horizontal(|ui| {
            ui.label(tr("sounds.filter"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                    .desired_width(140.0)
                    .hint_text("mob3"),
            );
            ui.label(tr("voices.languages"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.languages)
                    .desired_width(140.0)
                    .hint_text("en, ru"),
            );
            if ui.button(tr("voices.export")).clicked() {
                actions.push(VoicesAction::Export);
            }
        });
        ui.separator();
        ui.strong(tr("voices.import_title"));
        egui::Grid::new("voices-import")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr("voices.table"));
                ui.horizontal(|ui| {
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut self.table).desired_width(420.0),
                    );
                    if ui.button(tr("wizard.voice.browse")).clicked()
                        && let Some(path) = rfd::FileDialog::new()
                            .add_filter("CSV", &["csv", "tsv", "txt"])
                            .pick_file()
                    {
                        self.table = path.display().to_string();
                    }
                });
                ui.end_row();
                ui.label(tr("voices.folder"));
                ui.horizontal(|ui| {
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut self.folder)
                            .desired_width(420.0)
                            .hint_text(tr("voices.folder_hint")),
                    );
                    if ui.button(tr("wizard.voice.browse")).clicked()
                        && let Some(path) = rfd::FileDialog::new().pick_folder()
                    {
                        self.folder = path.display().to_string();
                    }
                });
                ui.end_row();
            });
        ui.collapsing(tr("voices.sound"), |ui| {
            self.form.ui(ui, "voices", Shown::default());
            ui.label(RichText::new(tr("voices.sound_note")).weak());
        });
        ui.checkbox(&mut self.partial, tr("voices.partial"));
        ui.horizontal(|ui| {
            let ready = !self.table.trim().is_empty();
            for (key, check) in [("voices.check", true), ("voices.import", false)] {
                if ui.add_enabled(ready, egui::Button::new(tr(key))).clicked() {
                    actions.push(VoicesAction::Import { check });
                }
            }
        });
        let Some(report) = &self.report else { return };
        ui.separator();
        ui.strong(trf(
            "voices.report",
            &[
                ("rows", &report.rows),
                ("recordings", &report.recorded.len()),
                ("texts", &report.texts.len()),
            ],
        ));
        let mistakes: Vec<String> = (report.mistakes.iter())
            .map(|m| format!("{}: {}", m.line, m.why))
            .collect();
        let notes: Vec<String> = (report.recorded.iter())
            .flat_map(|r| {
                r.notes
                    .iter()
                    .map(move |n| format!("{}: {}", r.line, note_text(n)))
            })
            .collect();
        egui::ScrollArea::vertical()
            .id_salt("voices-report")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (key, list) in [
                    ("voices.mistakes", &mistakes),
                    ("voices.without_recording", &report.without_recording),
                    ("voices.without_text", &report.without_text),
                    ("voices.not_in_table", &report.not_in_table),
                    ("voices.longer", &report.longer),
                    ("voices.unused_files", &report.unused_files),
                    ("voices.ignored_columns", &report.ignored_columns),
                    ("voices.notes", &notes),
                ] {
                    if list.is_empty() {
                        continue;
                    }
                    egui::CollapsingHeader::new(trf(key, &[("n", &list.len())]))
                        .id_salt(key)
                        .default_open(key == "voices.mistakes")
                        .show(ui, |ui| {
                            for line in list.iter().take(REPORT_LINES) {
                                ui.label(line);
                            }
                            if list.len() > REPORT_LINES {
                                ui.weak(trf("voices.more", &[("n", &(list.len() - REPORT_LINES))]));
                            }
                        });
                }
            });
    }
}

impl BrowserApp {
    /// Puts the subtitles asked for on the Movies tab into the workspace, or
    /// saves those of the movie.
    pub(super) fn movie_subtitles(&mut self) {
        let Some(request) = self.movies.take_subtitles() else {
            return;
        };
        let said = self.movie_subtitles_do(&request).unwrap_or_else(|e| {
            self.notify(Level::Error, e.clone());
            e
        });
        self.movies.say(said);
        if !request.save {
            self.after_edit(None);
        }
    }

    fn movie_subtitles_do(
        &mut self,
        request: &crate::video_view::SubtitleRequest,
    ) -> Result<String, String> {
        use doctor_toolkit::movie_subtitles;
        let game = self
            .game
            .clone()
            .ok_or_else(|| tr("edits.no_game").to_owned())?;
        let index = match &self.index {
            Some(index) => index.clone(),
            None => std::sync::Arc::new(game.build_index(|_| {}).0),
        };
        let error = |e: doctor_toolkit::Error| e.to_string();
        if request.save {
            let ws = self.workspace_mut()?;
            let lines = movie_subtitles::read(&game, ws, &index, &request.movie).map_err(error)?;
            let lines = movie_subtitles::of_language(&lines, &request.language);
            if lines.is_empty() {
                return Ok(tr("movies.no_subtitles").to_owned());
            }
            std::fs::write(&request.file, movie_subtitles::to_srt(&lines))
                .map_err(|e| format!("{}: {e}", request.file.display()))?;
            return Ok(trf("movies.saved", &[("path", &request.file.display())]));
        }
        let file = (request.language.clone(), request.file.clone());
        let files = movie_subtitles::read_files([file]).map_err(error)?;
        let ws = self.workspace_mut()?;
        let done =
            movie_subtitles::import(&game, ws, &index, &request.movie, &files).map_err(error)?;
        let mut text = trn(
            "movies.subtitles_done",
            done.lines as u64,
            &[("movie", &done.movie)],
        );
        for w in &done.warnings {
            text.push('\n');
            text.push_str(&trf("movies.warning", &[("warning", w)]));
        }
        Ok(text)
    }

    /// Opens the import of a recording for `target`.
    pub(crate) fn open_sound_import(&mut self, target: Target) {
        self.sound_import = ImportWindow::open(target);
    }

    /// Whether the import window is open (tests).
    #[cfg(test)]
    pub(crate) fn sound_import_target(&self) -> Option<&Target> {
        self.sound_import.target.as_ref()
    }

    /// The window of the import; called every frame.
    pub(super) fn show_sound_import(&mut self, ctx: &egui::Context) {
        let Some(target) = self.sound_import.target.clone() else {
            return;
        };
        let title = match &target {
            Target::Sound(name) => trf("sounds.replace_title", &[("name", name)]),
            Target::Track(name) => trf("music.replace_title", &[("name", name)]),
            Target::NewTrack(list) => trf("music.add_title", &[("list", list)]),
        };
        let mut open = true;
        let mut pressed = None;
        let folder = self.settings.export_dirs.import.clone();
        let w = &mut self.sound_import;
        crate::app::theme::window(ctx, title)
            .id(egui::Id::unique("sound-import"))
            .open(&mut open)
            .default_width(640.0)
            .show(ctx, |ui| {
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.voice.file"));
                    ui.add(doctor_toolkit_mods::theme::line_edit(&mut w.file).desired_width(400.0));
                    if ui.button(tr("wizard.voice.browse")).clicked()
                        && let Some(path) = pick_file(tr("sound.filter"), folder.as_ref())
                    {
                        w.file = path.display().to_string();
                        w.outcome = None;
                    }
                });
                if matches!(target, Target::NewTrack(_)) {
                    ui.horizontal(|ui| {
                        ui.label(tr("music.name"));
                        ui.add(doctor_toolkit_mods::theme::line_edit(&mut w.name))
                            .on_hover_text(tr("music.name_hint"));
                        ui.label(tr("sounds.volume"));
                        ui.add(
                            doctor_toolkit_mods::theme::line_edit(&mut w.volume)
                                .desired_width(50.0),
                        );
                    });
                }
                if matches!(target, Target::Track(_)) {
                    ui.horizontal(|ui| {
                        ui.label(tr("music.markers"));
                        ui.add(
                            doctor_toolkit_mods::theme::line_edit(&mut w.markers)
                                .desired_width(320.0),
                        )
                        .on_hover_text(tr("music.markers_hint"));
                    });
                }
                ui.separator();
                w.form.ui(ui, "import", ImportWindow::shown(&target));
                ui.separator();
                if let Some(error) = &w.error {
                    ui.colored_label(ui.visuals().error_fg_color, error);
                }
                if let Some(done) = &w.done {
                    ui.label(RichText::new(done).strong());
                }
                if let Some((report, notes, warnings)) = &w.outcome {
                    outcome_ui(ui, report, notes);
                    for warning in warnings {
                        ui.label(warning);
                    }
                }
                ui.horizontal(|ui| {
                    let ready = !w.file.trim().is_empty();
                    let known = matches!(target, Target::NewTrack(_)) && !w.name.trim().is_empty();
                    if ui
                        .add_enabled(ready, egui::Button::new(tr("sound_form.check")))
                        .on_hover_text(tr("sound_form.check_hint"))
                        .clicked()
                    {
                        pressed = Some(Pressed::Check);
                    }
                    if ui
                        .add_enabled(ready || known, egui::Button::new(tr("sound_form.record")))
                        .on_hover_text(tr("sound_form.record_hint"))
                        .clicked()
                    {
                        pressed = Some(Pressed::Record);
                    }
                });
            });
        if !open {
            self.sound_import.target = None;
        }
        if let Some(pressed) = pressed {
            self.sound_import_do(&target, pressed);
        }
    }

    fn sound_import_do(&mut self, target: &Target, pressed: Pressed) {
        self.sound_import.error = None;
        self.sound_import.done = None;
        self.sound_import.outcome = None;
        let result = match pressed {
            Pressed::Check => self.sound_import_check(target),
            Pressed::Record => self.sound_import_record(target).inspect(|_| {
                self.after_edit(None);
                self.sound_import.done = Some(tr("sound_form.done").to_owned());
            }),
        };
        match result {
            Ok(outcome) => self.sound_import.outcome = outcome,
            Err(error) => {
                self.sound_import.error = Some(trf("sounds.failed", &[("error", &error)]));
            }
        }
    }

    fn read_source(&mut self, target: &Target) -> Result<(Option<Source>, Options), String> {
        let options = self
            .sound_import
            .form
            .options(ImportWindow::shown(target))?;
        let file = self.sound_import.file.trim().to_owned();
        if file.is_empty() {
            return Ok((None, options));
        }
        let path = PathBuf::from(file);
        if let Some(dir) = path.parent() {
            self.settings.export_dirs.import = Some(dir.to_owned());
        }
        let source = Source::read(&path, &options).map_err(|e| e.to_string())?;
        Ok((Some(source), options))
    }

    /// Makes the sound without recording it.
    fn sound_import_check(&mut self, target: &Target) -> Result<Option<Outcome>, String> {
        let game = self.game.clone().ok_or(tr("edits.no_game"))?;
        let (source, options) = self.read_source(target)?;
        let source = source.ok_or(tr("wizard.voice.need_file"))?;
        let ws = self.workspace_mut()?;
        let prepared = match target {
            Target::Sound(name) => sound_import::check_sound(&game, ws, name, &source, &options),
            Target::Track(name) => music::check(&game, ws, name, &source, &options),
            Target::NewTrack(list) => {
                let library = music::library(&game, ws).map_err(|e| e.to_string())?;
                let track = library
                    .list(list)
                    .and_then(|l| l.tracks.first())
                    .map(|t| t.name.clone())
                    .unwrap_or_default();
                music::check(&game, ws, &track, &source, &options)
            }
        }
        .map_err(|e| e.to_string())?;
        Ok(Some((prepared.report, prepared.notes, Vec::new())))
    }

    fn sound_import_record(&mut self, target: &Target) -> Result<Option<Outcome>, String> {
        let game = self.game.clone().ok_or(tr("edits.no_game"))?;
        let (source, sound) = self.read_source(target)?;
        let w = &self.sound_import;
        let text = |e: doctor_toolkit::Error| e.to_string();
        let done: MusicChange = match target {
            Target::Sound(name) => {
                let source = source.ok_or(tr("wizard.voice.need_file"))?;
                let ws = self.workspace_mut()?;
                let done =
                    sound_import::import_sound(&game, ws, name, &source, &sound).map_err(text)?;
                self.status = done.label;
                return Ok(Some((done.sound, done.notes, Vec::new())));
            }
            Target::Track(name) => {
                let source = source.ok_or(tr("wizard.voice.need_file"))?;
                let markers = w
                    .markers
                    .split([',', ' '])
                    .filter(|m| !m.trim().is_empty())
                    .map(|m| {
                        m.trim().parse::<u32>().map_err(|_| {
                            trf(
                                "sounds.bad_number",
                                &[("what", &tr("music.markers")), ("text", &m)],
                            )
                        })
                    })
                    .collect::<Result<_, _>>()?;
                let change = MusicReplace {
                    track: name.clone(),
                    markers,
                    sound,
                };
                music::replace(&game, self.workspace_mut()?, &source, &change).map_err(text)?
            }
            Target::NewTrack(list) => {
                let volume = w.volume.trim().replace(',', ".");
                let volume: Option<f64> = match volume.as_str() {
                    "" | "1" => None,
                    v => Some(v.parse().map_err(|_| {
                        trf(
                            "sounds.bad_number",
                            &[("what", &tr("sounds.volume")), ("text", &volume)],
                        )
                    })?),
                };
                let change = MusicAdd {
                    list: list.clone(),
                    name: w.name.trim().to_owned(),
                    place: None,
                    volume,
                    sound,
                };
                music::add(&game, self.workspace_mut()?, source.as_ref(), &change).map_err(text)?
            }
        };
        self.status = done.label;
        Ok(done.sound.map(|s| (s, done.notes, done.warnings)))
    }

    /// Does what the page with the music asks for.
    pub(super) fn music_action(&mut self, action: MusicAction) -> Result<Option<String>, String> {
        let game = self.game.clone().ok_or(tr("edits.no_game"))?;
        let done = match action {
            MusicAction::Import(target) => {
                self.open_sound_import(target);
                return Ok(None);
            }
            MusicAction::Remove { list, name } => {
                music::remove(&game, self.workspace_mut()?, &list, &name)
            }
            MusicAction::AddStation { city, songs } => {
                music::add_station(&game, self.workspace_mut()?, &city, &songs)
            }
        }
        .map_err(|e| e.to_string())?;
        self.after_edit(None);
        Ok(Some(done.label))
    }

    /// Does what the page with the table of voice lines asks for.
    pub(super) fn voices_action(
        &mut self,
        page: &mut VoicesPage,
        action: &VoicesAction,
    ) -> Result<Option<String>, String> {
        let game: std::sync::Arc<GameInstance> = self.game.clone().ok_or(tr("edits.no_game"))?;
        match action {
            VoicesAction::Export => {
                let Some(path) = rfd::FileDialog::new()
                    .set_file_name("voices.csv")
                    .save_file()
                else {
                    return Ok(None);
                };
                let options = VoiceTableOptions {
                    filter: Some(page.filter.trim().to_owned()).filter(|f| !f.is_empty()),
                    languages: page
                        .languages
                        .split([',', ' '])
                        .map(str::trim)
                        .filter(|l| !l.is_empty())
                        .map(str::to_owned)
                        .collect(),
                };
                let ws: &Workspace = self.workspace_mut()?;
                let text = voice_table::export(&game, ws, &options).map_err(|e| e.to_string())?;
                std::fs::write(&path, &text).map_err(|e| format!("{}: {e}", path.display()))?;
                page.set(path.clone());
                Ok(Some(trf("sounds.exported", &[("file", &path.display())])))
            }
            VoicesAction::Import { check } => {
                let table = PathBuf::from(page.table.trim());
                let text = std::fs::read_to_string(&table)
                    .map_err(|e| format!("{}: {e}", table.display()))?;
                let dir = table.parent().map(PathBuf::from).unwrap_or_default();
                let folder = page.folder.trim();
                let options = VoiceImportOptions {
                    folder: (!folder.is_empty()).then(|| PathBuf::from(folder)),
                    check: *check,
                    partial: page.partial,
                    sound: page.form.options(Shown::default())?,
                };
                let ws = self.workspace_mut()?;
                let report = voice_table::import(&game, ws, &text, &dir, &options)
                    .map_err(|e| e.to_string())?;
                let label = report.label.clone();
                let mistakes = report.mistakes.len();
                page.report = Some(report);
                if label.is_some() {
                    self.after_edit(None);
                } else if !check && mistakes > 0 {
                    self.notify(Level::Warning, trf("voices.refused", &[("n", &mistakes)]));
                }
                Ok(label)
            }
        }
    }
}

type Options = doctor_toolkit::sound_import::SoundOptions;
type Outcome = (SoundReport, Vec<Note>, Vec<String>);

#[cfg(test)]
mod tests;
