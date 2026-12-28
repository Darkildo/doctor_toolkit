//! The window "Times of a line": the voice, the texts of the languages and
//! the time to answer on one scale. The borders of texts are dragged where
//! the file has them (cut-scenes, movies); a speech file has none.
//!
//! The CLI commands `line-times`, `cutscene subtitle` and the MCP tools
//! `line_times`, `edit_subtitle` do the same.

use std::collections::BTreeMap;

use doctor_toolkit::cutscene::ops::SubtitleEdit;
use doctor_toolkit::line_times::{self, Languages, Origin, Problem, Scale};
use doctor_toolkit::{dialogue, sound};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, Vec2};

use super::{BrowserApp, Level};

/// What the window shows.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub(crate) enum Kind {
    #[default]
    Speech,
    Scene,
    Movie,
    Dialogue,
}

impl Kind {
    const ALL: [(Self, &'static str); 4] = [
        (Self::Speech, "line_times.speech"),
        (Self::Scene, "line_times.scene"),
        (Self::Movie, "line_times.movie"),
        (Self::Dialogue, "line_times.dialogue"),
    ];
}

/// The end of a text under the mouse.
#[derive(Debug, Clone, Copy, PartialEq)]
enum Grip {
    Start,
    End,
    Whole,
}

/// A text being dragged: scale, text, its times now.
#[derive(Debug, Clone, Copy, PartialEq)]
struct Drag {
    scale: usize,
    bar: usize,
    grip: Grip,
    start_ms: u32,
    duration_ms: u32,
    /// Where the pointer took it, milliseconds from the start of the text.
    held: f64,
}

#[derive(Default)]
pub(crate) struct LineTimes {
    open: bool,
    kind: Kind,
    name: String,
    /// What is shown now, or is to be shown (`None`: read it).
    shown: Option<Vec<Scale>>,
    /// The loudness of the voices, by scale.
    waves: BTreeMap<usize, Vec<f32>>,
    language: String,
    only_problems: bool,
    drag: Option<Drag>,
    error: Option<String>,
    seen: Option<(usize, usize)>,
    /// `DOCTOR_TOOLKIT_GUI_LINE_TIMES` was read.
    preset: bool,
}

/// Points of a loudness curve.
const WAVE: usize = 400;
/// Rows of a dialogue whose voice is drawn.
const WAVES: usize = 40;

/// The text of a problem in the language of the interface.
pub(crate) fn problem_text(p: &Problem) -> String {
    let (name, args) = p.parts();
    let args: Vec<(&str, &dyn std::fmt::Display)> = args
        .iter()
        .map(|(k, v)| (*k, v as &dyn std::fmt::Display))
        .collect();
    trf(&format!("line_times.{name}"), &args)
}

impl BrowserApp {
    /// Opens the window for a file, a cut-scene, a movie or a dialogue.
    pub(crate) fn open_line_times(&mut self, kind: Kind, name: String) {
        let language = std::mem::take(&mut self.line_times.language);
        self.line_times = LineTimes {
            open: true,
            kind,
            name,
            language: if language.is_empty() {
                "en".to_owned()
            } else {
                language
            },
            preset: true,
            ..LineTimes::default()
        };
    }

    /// `DOCTOR_TOOLKIT_GUI_LINE_TIMES=<speech|scene|movie|dialogue>:<name>`
    /// opens the window (screenshots).
    fn line_times_preset(&mut self) {
        if self.line_times.preset || self.game.is_none() {
            return;
        }
        self.line_times.preset = true;
        let Ok(text) = std::env::var("DOCTOR_TOOLKIT_GUI_LINE_TIMES") else {
            return;
        };
        let (kind, name) = text.split_once(':').unwrap_or((&text, ""));
        let kind = match kind {
            "speech" => Kind::Speech,
            "scene" => Kind::Scene,
            "movie" => Kind::Movie,
            "dialogue" => Kind::Dialogue,
            _ => {
                self.preset_failed(&format!("DOCTOR_TOOLKIT_GUI_LINE_TIMES: {text}?"));
                return;
            }
        };
        self.open_line_times(kind, name.to_owned());
    }

    fn read_line_times(&mut self) -> Result<(), String> {
        let text = |e: doctor_toolkit::Error| e.to_string();
        let game = self.game.clone().ok_or(tr("edits.no_game"))?;
        let index = match &self.index {
            Some(index) => index.clone(),
            None => std::sync::Arc::new(game.build_index(|_| {}).0),
        };
        let own;
        let ws = match &self.workspace {
            Some(ws) => ws,
            None => {
                own = self.workspace_for_reading()?;
                &own
            }
        };
        let name = self.line_times.name.trim().to_owned();
        let scales = match self.line_times.kind {
            Kind::Speech => {
                let entry = line_times::speech_entry(&game, &name).map_err(text)?;
                vec![line_times::of_speech(&game, ws, &entry).map_err(text)?]
            }
            Kind::Scene => line_times::of_scene(&game, ws, &name, None).map_err(text)?,
            Kind::Movie => vec![line_times::of_movie(&game, ws, &index, &name).map_err(text)?],
            Kind::Dialogue => {
                let catalog = crate::dialogue_view::catalog(&game, Some(ws))?;
                let d = catalog
                    .find(&name)
                    .ok_or_else(|| trf("line_times.no_dialogue", &[("name", &name)]))?;
                let tree = dialogue::load(&game, Some(ws), d).map_err(text)?;
                let languages = Languages::load(&game, ws, &index).map_err(text)?;
                line_times::of_dialogue(&catalog, &game, ws, &languages, d, &tree)
                    .into_iter()
                    .map(|(_, s)| s)
                    .collect()
            }
        };
        let mut waves = BTreeMap::new();
        for (i, s) in scales.iter().enumerate() {
            let (Origin::Speech { entry } | Origin::Scene { entry }) = &s.origin else {
                continue;
            };
            if waves.len() == WAVES {
                break;
            }
            if let Ok(wave) = sound::archive_sound_data(&game, Some(ws), entry)
                .and_then(|data| line_times::wave(&data, WAVE))
            {
                waves.insert(i, wave);
            }
        }
        self.line_times.shown = Some(scales);
        self.line_times.waves = waves;
        Ok(())
    }

    /// The window; called every frame.
    pub(super) fn show_line_times(&mut self, ctx: &egui::Context) {
        self.line_times_preset();
        if !self.line_times.open {
            return;
        }
        // An edit, an undo or a redo anywhere: read it again.
        let now = self
            .workspace
            .as_ref()
            .map(|ws| (ws.head(), ws.operations().len()));
        if now != self.line_times.seen {
            self.line_times.seen = now;
            self.line_times.shown = None;
        }
        if self.line_times.shown.is_none()
            && self.line_times.error.is_none()
            && !self.line_times.name.trim().is_empty()
            && let Err(e) = self.read_line_times()
        {
            self.line_times.error = Some(e);
        }
        let mut open = true;
        let mut asked = None;
        crate::app::theme::window(ctx, tr("line_times.title"))
            .id(egui::Id::unique("line-times"))
            .open(&mut open)
            .default_size([760.0, 420.0])
            .resizable(true)
            .show(ctx, |ui| asked = self.line_times.ui(ui));
        self.line_times.open &= open;
        if let Some((scale, edit)) = asked {
            self.retime_line(scale, &edit);
        }
    }

    /// Records new borders of a text: one operation.
    fn retime_line(&mut self, scale: usize, edit: &SubtitleEdit) {
        let Some(origin) = (self.line_times.shown.as_ref())
            .and_then(|s| s.get(scale))
            .map(|s| s.origin.clone())
        else {
            return;
        };
        let Some(game) = self.game.clone() else {
            return;
        };
        let done = self
            .workspace_mut()
            .and_then(|ws| line_times::retime(&game, ws, &origin, edit).map_err(|e| e.to_string()));
        match done {
            Ok((label, note)) => {
                self.after_edit(None);
                self.status = match note {
                    Some(note) => format!("{label}; {note}"),
                    None => label,
                };
            }
            Err(e) => self.notify(Level::Error, e),
        }
        self.line_times.shown = None;
    }
}

impl LineTimes {
    /// Returns the borders to record: scale, edit.
    fn ui(&mut self, ui: &mut egui::Ui) -> Option<(usize, SubtitleEdit)> {
        let before = (self.kind, self.name.clone());
        ui.horizontal_wrapped(|ui| {
            for (kind, key) in Kind::ALL {
                ui.selectable_value(&mut self.kind, kind, tr(key));
            }
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.name)
                    .desired_width(260.0)
                    .hint_text(tr("line_times.name_hint")),
            );
            ui.checkbox(&mut self.only_problems, tr("line_times.only_problems"));
        });
        if before != (self.kind, self.name.clone()) {
            self.shown = None;
            self.error = None;
            self.waves.clear();
            self.drag = None;
        }
        if let Some(e) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return None;
        }
        let scales = self.shown.take()?;
        let languages: Vec<String> = {
            let mut l: Vec<String> = scales
                .iter()
                .flat_map(|s| &s.bars)
                .flat_map(|b| b.texts.keys().cloned())
                .collect();
            l.sort();
            l.dedup();
            l
        };
        if !languages.is_empty() && !languages.contains(&self.language) {
            self.language = languages[0].clone();
        }
        ui.horizontal_wrapped(|ui| {
            for l in &languages {
                ui.selectable_value(&mut self.language, l.clone(), l.as_str());
            }
        });
        let mut asked = None;
        let bad = scales.iter().filter(|s| !s.problems.is_empty()).count();
        ui.label(
            RichText::new(trf(
                "line_times.count",
                &[("lines", &scales.len()), ("bad", &bad)],
            ))
            .weak(),
        );
        egui::ScrollArea::vertical()
            .auto_shrink([false, false])
            .show(ui, |ui| {
                for (i, s) in scales.iter().enumerate() {
                    if self.only_problems && s.problems.is_empty() {
                        continue;
                    }
                    if let Some(edit) = self.scale_ui(ui, i, s) {
                        asked = Some((i, edit));
                    }
                    ui.add_space(6.0);
                }
            });
        self.shown = Some(scales);
        asked
    }

    fn scale_ui(&mut self, ui: &mut egui::Ui, n: usize, s: &Scale) -> Option<SubtitleEdit> {
        let mut head = vec![s.title.clone()];
        if let Some(v) = s.voice {
            head.push(trf("line_times.voice", &[("s", &format!("{v:.2}"))]));
        }
        if let Some(a) = s.answer {
            head.push(trf("line_times.answer", &[("s", &format!("{a:.1}"))]));
        }
        ui.strong(head.join(" · "));
        let asked = self.track(ui, n, s);
        for p in &s.problems {
            ui.colored_label(ui.visuals().warn_fg_color, problem_text(p));
        }
        if !s.borders && s.voice.is_some() && !s.bars.is_empty() {
            ui.label(RichText::new(tr("line_times.no_borders")).weak().small());
        }
        asked
    }

    fn track(&mut self, ui: &mut egui::Ui, n: usize, s: &Scale) -> Option<SubtitleEdit> {
        const ROW: f32 = 20.0;
        const VOICE: f32 = 36.0;
        let choice = s.answer.is_some() || s.voice.is_none() && !s.borders;
        // The answers of a choice are read together: a row for each.
        let rows = if choice { s.bars.len().max(1) } else { 1 };
        let voice = if s.voice.is_some() { VOICE } else { 0.0 };
        let size = Vec2::new(ui.available_width(), voice + ROW * rows as f32 + 14.0);
        let sense = if s.borders {
            Sense::click_and_drag()
        } else {
            Sense::hover()
        };
        let (area, response) = ui.allocate_exact_size(size, sense);
        let whole = s.length().max(0.1) * 1.02;
        let x = |ms: f64| area.left() + (ms / 1000.0 / whole) as f32 * area.width();
        let ms = |x: f32| f64::from((x - area.left()) / area.width()) * whole * 1000.0;
        let painter = ui.painter_at(area);
        let visuals = ui.visuals().clone();
        painter.rect_filled(area, 2.0, visuals.extreme_bg_color);
        // Seconds.
        let step = [0.5, 1.0, 2.0, 5.0, 10.0, 30.0, 60.0]
            .into_iter()
            .find(|s| s / whole * f64::from(area.width()) >= 48.0)
            .unwrap_or(120.0);
        let mut t = 0.0;
        while t < whole {
            let at = x(t * 1000.0);
            painter.line_segment(
                [Pos2::new(at, area.top()), Pos2::new(at, area.bottom())],
                Stroke::new(1.0, visuals.faint_bg_color),
            );
            painter.text(
                Pos2::new(at + 2.0, area.bottom()),
                egui::Align2::LEFT_BOTTOM,
                format!("{t}"),
                egui::FontId::proportional(10.0),
                visuals.weak_text_color(),
            );
            t += step;
        }
        if let (Some(seconds), Some(wave)) = (s.voice, self.waves.get(&n)) {
            let middle = area.top() + VOICE / 2.0;
            for (k, v) in wave.iter().enumerate() {
                let at = x(seconds * 1000.0 * (k as f64 + 0.5) / wave.len() as f64);
                let half = (v * 1.5).min(1.0) * (VOICE / 2.0 - 2.0) + 0.5;
                painter.line_segment(
                    [Pos2::new(at, middle - half), Pos2::new(at, middle + half)],
                    Stroke::new(1.0, visuals.selection.bg_fill),
                );
            }
        }
        if let Some(v) = s.voice {
            let at = x(v * 1000.0);
            painter.line_segment(
                [
                    Pos2::new(at, area.top()),
                    Pos2::new(at, area.bottom() - 14.0),
                ],
                Stroke::new(1.5, visuals.text_color()),
            );
        }
        if let Some(a) = s.answer {
            let at = x(f64::from(a) * 1000.0);
            painter.line_segment(
                [
                    Pos2::new(at, area.top()),
                    Pos2::new(at, area.bottom() - 14.0),
                ],
                Stroke::new(1.5, visuals.warn_fg_color),
            );
        }
        let bar_rect = |i: usize, start: u32, duration: u32| {
            let top = area.top() + voice + if choice { ROW * i as f32 } else { 0.0 };
            Rect::from_min_max(
                Pos2::new(x(f64::from(start)), top + 1.0),
                Pos2::new(
                    x(f64::from(start) + f64::from(duration)).max(x(f64::from(start)) + 2.0),
                    top + ROW - 1.0,
                ),
            )
        };
        let mut asked = None;
        let pointer = response.interact_pointer_pos().or(response.hover_pos());
        let at = pointer.and_then(|p| {
            s.bars.iter().enumerate().find_map(|(i, b)| {
                let r = bar_rect(i, b.start_ms, b.duration_ms);
                if !r.expand2(Vec2::new(4.0, 0.0)).contains(p) {
                    return None;
                }
                let grip = if (p.x - r.left()).abs() <= 5.0 {
                    Grip::Start
                } else if (p.x - r.right()).abs() <= 5.0 {
                    Grip::End
                } else {
                    Grip::Whole
                };
                Some((i, grip))
            })
        });
        if s.borders {
            match at {
                Some((_, Grip::Start | Grip::End)) => {
                    ui.ctx().set_cursor_icon(egui::CursorIcon::ResizeHorizontal);
                }
                Some(_) => ui.ctx().set_cursor_icon(egui::CursorIcon::Grab),
                None => {}
            }
            // Where the button went down, not where the drag was noticed.
            let origin = ui.input(|i| i.pointer.press_origin());
            if response.drag_started()
                && let (Some((bar, grip)), Some(p)) = (at, origin.or(pointer))
            {
                let b = &s.bars[bar];
                self.drag = Some(Drag {
                    scale: n,
                    bar,
                    grip,
                    start_ms: b.start_ms,
                    duration_ms: b.duration_ms,
                    held: ms(p.x) - f64::from(b.start_ms),
                });
            }
            if let Some(d) = self.drag.as_mut().filter(|d| d.scale == n)
                && let (Some(p), Some(b)) = (pointer, s.bars.get(d.bar))
            {
                (d.start_ms, d.duration_ms) =
                    dragged(d.grip, d.held, ms(p.x), b.start_ms, b.duration_ms);
            }
            if response.drag_stopped()
                && let Some(d) = self.drag.take()
                && let Some(b) = s.bars.get(d.bar)
                && (d.start_ms, d.duration_ms) != (b.start_ms, b.duration_ms)
            {
                asked = Some(SubtitleEdit {
                    line: b.line,
                    start_ms: Some(d.start_ms),
                    duration_ms: Some(d.duration_ms),
                });
            }
        }
        for (i, b) in s.bars.iter().enumerate() {
            let held = self.drag.filter(|d| d.scale == n && d.bar == i);
            let (start, duration) =
                held.map_or((b.start_ms, b.duration_ms), |d| (d.start_ms, d.duration_ms));
            let r = bar_rect(i, start, duration);
            let bad = s.problems.iter().any(|p| p.bar() == Some(i));
            let fill = if bad {
                Color32::from_rgb(150, 90, 30)
            } else {
                visuals.widgets.inactive.bg_fill
            };
            painter.rect(
                r,
                2.0,
                fill,
                Stroke::new(1.0, visuals.widgets.inactive.fg_stroke.color),
                egui::StrokeKind::Inside,
            );
            let text = b.texts.get(&self.language).map_or("", String::as_str);
            painter.with_clip_rect(r.intersect(area)).text(
                r.left_center() + Vec2::new(4.0, 0.0),
                egui::Align2::LEFT_CENTER,
                text,
                egui::FontId::proportional(12.0),
                visuals.strong_text_color(),
            );
        }
        if let Some((i, _)) = at {
            let b = &s.bars[i];
            let (start, duration) = self
                .drag
                .filter(|d| d.scale == n && d.bar == i)
                .map_or((b.start_ms, b.duration_ms), |d| (d.start_ms, d.duration_ms));
            response.on_hover_ui_at_pointer(|ui| {
                ui.label(format!(
                    "{:.2} – {:.2}",
                    f64::from(start) / 1000.0,
                    (f64::from(start) + f64::from(duration)) / 1000.0
                ));
                for (l, t) in &b.texts {
                    ui.label(format!("{l}: {t}"));
                }
            });
        }
        asked
    }
}

/// The shortest text one can take with the mouse again.
const SHORTEST: f64 = 100.0;

/// The start and the length of a text dragged to `to` (milliseconds).
fn dragged(grip: Grip, held: f64, to: f64, start: u32, duration: u32) -> (u32, u32) {
    let (start, end) = (f64::from(start), f64::from(start) + f64::from(duration));
    match grip {
        Grip::Start => {
            let s = to.clamp(0.0, (end - SHORTEST).max(0.0));
            (s.round() as u32, (end - s).round() as u32)
        }
        Grip::End => {
            let e = to.max(start + SHORTEST);
            (start as u32, (e - start).round() as u32)
        }
        Grip::Whole => ((to - held).max(0.0).round() as u32, duration),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn borders_are_dragged() {
        // From 1 s for 2 s.
        assert_eq!(dragged(Grip::Start, 0.0, 1500.0, 1000, 2000), (1500, 1500));
        assert_eq!(dragged(Grip::Start, 0.0, 9000.0, 1000, 2000), (2900, 100));
        assert_eq!(dragged(Grip::Start, 0.0, -50.0, 1000, 2000), (0, 3000));
        assert_eq!(dragged(Grip::End, 0.0, 3500.0, 1000, 2000), (1000, 2500));
        assert_eq!(dragged(Grip::End, 0.0, 0.0, 1000, 2000), (1000, 100));
        assert_eq!(
            dragged(Grip::Whole, 500.0, 2500.0, 1000, 2000),
            (2000, 2000)
        );
        assert_eq!(dragged(Grip::Whole, 500.0, 100.0, 1000, 2000), (0, 2000));
    }

    #[test]
    fn every_problem_has_a_text() {
        for name in Problem::NAMES {
            let key = format!("line_times.{name}");
            assert!(doctor_toolkit_mods::i18n::has_key(&key), "{key}");
        }
        let text = problem_text(&Problem::TooFast {
            bar: 0,
            language: "en".into(),
            has: 1.0,
            needs: 2.5,
        });
        assert!(text.contains("2.5") && !text.contains('{'), "{text}");
    }

    /// The window shows the sound of a cut-scene, a dragged border is one
    /// operation, and an undo is seen.
    #[test]
    fn a_text_of_a_cutscene_is_moved() {
        use crate::settings::{Settings, Store};
        use doctor_toolkit::game::GameInstance;
        use doctor_toolkit::testing as mini;
        use eframe::App as _;

        let dir = std::env::temp_dir().join(format!("dt-line-times-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        mini::write_game(&dir).unwrap();
        mini::write_extra_streams(&dir).unwrap();
        mini::write_cutscene(&dir).unwrap();
        mini::write_cutscene_sound(&dir).unwrap();
        let ctx = egui::Context::default();
        let cc = eframe::CreationContext::_new_kittest(ctx.clone());
        let store = Store { dir: None };
        let mut app = BrowserApp::new(&cc, None, None, None, Settings::default(), store);
        app.notes.log_to_file = false;
        app.game = Some(std::sync::Arc::new(GameInstance::open(&dir).unwrap()));
        let frame = |app: &mut BrowserApp| {
            let input = egui::RawInput {
                screen_rect: Some(Rect::from_min_size(Pos2::ZERO, Vec2::new(1280.0, 800.0))),
                ..Default::default()
            };
            let mut frame = eframe::Frame::_new_kittest();
            let mut output = ctx.run_ui(input, |ui| app.ui(ui, &mut frame));
            output.textures_delta.clear();
        };
        app.open_line_times(Kind::Scene, mini::CUTSCENE.to_owned());
        frame(&mut app);
        assert_eq!(app.line_times.error, None);
        let start = |app: &BrowserApp| app.line_times.shown.as_ref().unwrap()[0].bars[1].start_ms;
        let before = start(&app);
        let edit = SubtitleEdit {
            line: 1,
            start_ms: Some(before + 200),
            duration_ms: Some(300),
        };
        app.retime_line(0, &edit);
        assert_eq!(app.workspace.as_ref().unwrap().head(), 1, "one operation");
        frame(&mut app);
        assert_eq!(start(&app), before + 200);
        app.workspace_mut().unwrap().undo().unwrap();
        frame(&mut app);
        assert_eq!(start(&app), before);
        app.open_line_times(Kind::Movie, "nothing".to_owned());
        frame(&mut app);
        assert!(app.line_times.error.is_some());
        let _ = std::fs::remove_dir_all(&dir);
    }
}
