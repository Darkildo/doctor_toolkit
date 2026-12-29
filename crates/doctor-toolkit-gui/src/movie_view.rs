//! The movie of an interface file (`apx`): the tree of its clips, a picture
//! of a frame where instances are moved and sized, the texts in every
//! language, the scripts and what is wrong ([`doctor_toolkit::screens`]).
//!
//! Nothing is written here: every change is a [`Request`] the app records as
//! one undoable operation.

use std::sync::Arc;

use doctor_toolkit::game::ResourceIndex;
use doctor_toolkit::resource::flash::ops::{Align, At, DEFAULT_FONT, Edit, colour_text};
use doctor_toolkit::resource::flash::{Character, Flash, Kind, ScriptAt};
use doctor_toolkit::screens::check::{self, Problem};
use doctor_toolkit::screens::render::{self, Instance, Library};
use doctor_toolkit::screens::request::{self, Request};
use doctor_toolkit::screens::{Movie, Words};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf, trn};
use egui::{Color32, Pos2, Rect, RichText, Sense, Stroke, vec2};

use crate::views::{ResourceViewer, ViewAction, ViewContext, ViewEntry, ViewSource};

const SELECTED: Color32 = crate::app::theme::FOCUS;

pub const VIEW: ViewEntry = ViewEntry { id: "movie", load };

/// What is kept when the resource is loaded again.
#[derive(Debug, Clone)]
struct Kept {
    /// Title and stream of the movie chosen.
    movie: (String, String),
    clip: u32,
    frame: usize,
    depth: Option<u32>,
    zoom: f32,
    language: usize,
}

/// The fields of the chosen instance as they are typed.
#[derive(Debug, Clone, Default, PartialEq)]
struct Form {
    x: f32,
    y: f32,
    scale: [f32; 2],
    text: String,
    size: [f32; 2],
    height: f32,
    colour: String,
    align: Align,
    wrap: bool,
    /// Name of the string and its texts by language.
    name: String,
    words: Vec<(String, String)>,
}

struct Picture {
    clip: u32,
    frame: usize,
    zoom: f32,
    texture: egui::TextureHandle,
    corner: [f32; 2],
    instances: Vec<Instance>,
}

/// What the pointer does with the chosen instance.
#[derive(Debug, Clone, Copy)]
enum Drag {
    Move([f32; 2]),
    /// How much wider and higher.
    Size([f32; 2]),
}

pub struct MovieView {
    index: Arc<ResourceIndex>,
    lib: Library,
    languages: Vec<(String, Words)>,
    movie: Movie,
    flash: Result<Arc<Flash>, String>,
    characters: Vec<Option<Character>>,
    names: Vec<Option<String>>,
    clip: u32,
    frame: usize,
    depth: Option<u32>,
    zoom: f32,
    language: usize,
    picture: Option<Picture>,
    form: Form,
    /// The fields as the movie has them.
    form_was: Form,
    drag: Option<Drag>,
    scripts: Vec<(ScriptAt, u32)>,
    script: Option<usize>,
    script_text: String,
    script_was: String,
    /// The script reads back as it was written.
    script_whole: bool,
    problems: Option<Vec<Problem>>,
    /// A changed form was sent to be recorded.
    sent: bool,
}

fn load(source: &mut ViewSource<'_>) -> Option<Box<dyn ResourceViewer>> {
    if source.type_id != crate::apx_view::APX {
        return None;
    }
    let index = source.resources?.clone();
    let empty;
    let ws = match source.workspace {
        Some(ws) => ws,
        None => {
            empty = Workspace::for_game(source.game, None).ok()?;
            &empty
        }
    };
    let key = source.key(source.index)?;
    let lib = Library::new(source.game, ws, &index, None);
    let movie = lib.movies.iter().find(|m| m.key == key)?.clone();
    let languages = Words::all(source.game, ws, &index);
    Some(Box::new(MovieView::new(index, lib, languages, movie)))
}

fn text_field(
    character: Option<&Option<Character>>,
) -> Option<&doctor_toolkit::resource::flash::Text> {
    match character {
        Some(Some(Character {
            kind: Kind::Text(text),
            ..
        })) => Some(text),
        _ => None,
    }
}

impl MovieView {
    pub fn new(
        index: Arc<ResourceIndex>,
        lib: Library,
        languages: Vec<(String, Words)>,
        movie: Movie,
    ) -> Self {
        let mut view = Self {
            index,
            lib,
            languages,
            movie: movie.clone(),
            flash: Err(String::new()),
            characters: Vec::new(),
            names: Vec::new(),
            clip: 0,
            frame: 0,
            depth: None,
            zoom: 1.0,
            language: 0,
            picture: None,
            form: Form::default(),
            form_was: Form::default(),
            drag: None,
            scripts: Vec::new(),
            script: None,
            script_text: String::new(),
            script_was: String::new(),
            script_whole: true,
            problems: None,
            sent: false,
        };
        view.open(movie);
        view
    }

    /// Shows another movie.
    fn open(&mut self, movie: Movie) {
        self.flash = (self.lib.movie(&movie.key.stream, &movie.title))
            .ok_or_else(|| tr("movie.unreadable").to_owned());
        self.movie = movie;
        self.characters.clear();
        self.names.clear();
        self.scripts.clear();
        self.problems = None;
        if let Ok(flash) = &self.flash {
            self.characters = flash.characters().unwrap_or_default();
            self.names = vec![None; self.characters.len()];
            for e in flash.exports().unwrap_or_default() {
                if let Some(name) = self.names.get_mut(e.character as usize) {
                    *name = Some(e.name);
                }
            }
            for script in flash.scripts().unwrap_or_default() {
                let number = 1
                    + (self.scripts.iter())
                        .filter(|(s, _)| (s.clip, s.frame) == (script.clip, script.frame))
                        .count() as u32;
                self.scripts.push((script, number));
            }
        }
        self.go(0, 0, None);
    }

    /// Shows a frame of a clip with an instance chosen.
    fn go(&mut self, clip: u32, frame: usize, depth: Option<u32>) {
        if clip != self.clip || frame != self.frame {
            self.script = None;
            self.script_text.clear();
            self.script_was.clear();
        }
        (self.clip, self.frame, self.depth) = (clip, frame, depth);
        self.picture = None;
        self.drag = None;
        self.fill_form();
    }

    fn frames(&self, clip: u32) -> usize {
        match self.characters.get(clip as usize) {
            Some(Some(Character {
                kind: Kind::Clip { frames } | Kind::Movie { frames },
                ..
            })) => frames.len(),
            _ => 0,
        }
    }

    fn standing(&self) -> std::collections::BTreeMap<u32, render::Standing> {
        (self.flash.as_ref().ok())
            .and_then(|f| render::standing(f, self.clip, self.frame).ok())
            .unwrap_or_default()
    }

    /// Reads the fields of the chosen instance from the movie.
    fn fill_form(&mut self) {
        self.sent = false;
        self.form = Form::default();
        let chosen = self.depth.and_then(|d| self.standing().remove(&d));
        if let Some(s) = chosen {
            let m = s.matrix;
            self.form.x = m[4];
            self.form.y = m[5];
            self.form.scale = [m[0].hypot(m[1]), m[2].hypot(m[3])];
            if let Some(text) = text_field(self.characters.get(s.character as usize)) {
                self.form.text.clone_from(&text.text);
                self.form.size = [
                    text.bounds[2] - text.bounds[0],
                    text.bounds[3] - text.bounds[1],
                ];
                self.form.height = text.height;
                self.form.colour = colour_text(text.colour);
                self.form.align = Align::from_number(text.align);
                self.form.wrap = text.wrap;
                let name = text.text.strip_prefix('$').unwrap_or_default();
                self.form.name = name.to_owned();
                self.form.words = (self.languages.iter())
                    .map(|(code, words)| {
                        let shown = match name.is_empty() {
                            true => Some(text.text.as_str()),
                            false => words.get(name),
                        };
                        (code.clone(), shown.unwrap_or_default().to_owned())
                    })
                    .collect();
            }
        }
        self.form_was = self.form.clone();
    }

    fn is_changed(&self) -> bool {
        self.form != self.form_was || self.script_text != self.script_was
    }

    /// The change `request` as an action of the app.
    fn action(&mut self, label: String, request: Request) -> ViewAction {
        self.sent = true;
        let index = self.index.clone();
        ViewAction::Apply {
            label,
            run: Box::new(move |game, ws| {
                request::run(game, ws, &index, &request, None).map(|_| ())
            }),
        }
    }

    fn edit(&mut self, label: String, edits: Vec<Edit>) -> ViewAction {
        let request = Request::Edit {
            movie: self.movie.title.clone(),
            stream: Some(self.movie.key.stream.clone()),
            edits,
        };
        self.action(label, request)
    }

    fn clip_name(&self, clip: u32) -> String {
        match (clip, self.names.get(clip as usize)) {
            (0, _) => tr("movie.root").to_owned(),
            (_, Some(Some(name))) => format!("{name} ({clip})"),
            _ => format!("{} {clip}", tr("movie.clip")),
        }
    }

    // ---- the parts of the window ----

    fn bar(&mut self, ui: &mut egui::Ui) -> Option<ViewAction> {
        let mut action = None;
        let mut open = None;
        ui.horizontal_wrapped(|ui| {
            let shown = format!("{} · {}", self.movie.title, self.movie.key.stream);
            egui::ComboBox::from_id_salt("movie-of")
                .selected_text(shown)
                .width(220.0)
                .show_ui(ui, |ui| {
                    for m in &self.lib.movies {
                        let text = format!("{} · {}", m.title, m.key.stream);
                        let text = match m.changed {
                            true => RichText::new(text).strong(),
                            false => RichText::new(text),
                        };
                        if ui.selectable_label(m.key == self.movie.key, text).clicked() {
                            open = Some(m.clone());
                        }
                    }
                });
            let count = self.frames(self.clip);
            let mut frame = self.frame + 1;
            ui.label(tr("movie.frame"));
            let field = egui::DragValue::new(&mut frame).range(1..=count.max(1));
            if ui.add(field).changed() {
                self.go(self.clip, frame - 1, None);
            }
            ui.weak(trf("movie.of", &[("count", &count)]));
            if !self.languages.is_empty() {
                let mut language = self.language;
                egui::ComboBox::from_id_salt("movie-language")
                    .selected_text(&self.languages[language].0)
                    .width(60.0)
                    .show_ui(ui, |ui| {
                        for (n, (code, _)) in self.languages.iter().enumerate() {
                            ui.selectable_value(&mut language, n, code);
                        }
                    });
                if language != self.language {
                    self.language = language;
                    self.lib.words = self.languages[language].1.clone();
                    self.picture = None;
                }
            }
            if ui
                .add(egui::Slider::new(&mut self.zoom, 0.5..=3.0).text(tr("movie.zoom")))
                .changed()
            {
                self.picture = None;
            }
            if ui
                .button(tr("movie.check"))
                .on_hover_text(tr("movie.check_hint"))
                .clicked()
            {
                self.check();
            }
            if ui
                .button(tr("movie.wizard"))
                .on_hover_text(tr("movie.wizard_hint"))
                .clicked()
            {
                action = Some(ViewAction::StartWizard("screens"));
            }
        });
        if let Some(movie) = open {
            self.open(movie);
        }
        if self.movie.in_program() {
            ui.colored_label(ui.visuals().hyperlink_color, tr("movie.in_program"));
        }
        action
    }

    fn check(&mut self) {
        self.problems = Some(match &self.flash {
            Ok(flash) => {
                check::problems(&self.lib, &self.movie.key.stream, flash).unwrap_or_else(|e| {
                    vec![Problem {
                        error: true,
                        what: e.to_string(),
                    }]
                })
            }
            Err(e) => vec![Problem {
                error: true,
                what: e.clone(),
            }],
        });
    }

    fn problems_ui(&self, ui: &mut egui::Ui) {
        let Some(problems) = &self.problems else {
            return;
        };
        if problems.is_empty() {
            ui.colored_label(crate::app::theme::good(ui), tr("movie.no_problems"));
            return;
        }
        ui.label(trn("movie.problems", problems.len() as u64, &[]));
        egui::ScrollArea::vertical()
            .id_salt("movie-problems")
            .max_height(110.0)
            .show(ui, |ui| {
                for p in problems {
                    let colour = if p.error {
                        ui.visuals().error_fg_color
                    } else {
                        ui.visuals().warn_fg_color
                    };
                    ui.colored_label(colour, &p.what);
                }
            });
    }

    /// The instances of a clip, those inside them under them.
    fn tree(
        &self,
        ui: &mut egui::Ui,
        clip: u32,
        frame: usize,
        level: usize,
    ) -> Option<(u32, usize, u32)> {
        let flash = self.flash.as_ref().ok()?;
        let standing = render::standing(flash, clip, frame).ok()?;
        let mut picked = None;
        for (depth, s) in standing.iter().rev() {
            let kind = match self.characters.get(s.character as usize) {
                Some(Some(c)) => &c.kind,
                _ => continue,
            };
            let what = match kind {
                Kind::Shape { .. } => tr("movie.shape").to_owned(),
                Kind::Text(t) => format!("“{}”", self.lib.words.show(&t.text)),
                Kind::Clip { .. } | Kind::Movie { .. } => self.clip_name(s.character),
                Kind::Imported { movie, name } => format!("{movie}.{name}"),
                Kind::Font { .. } | Kind::Image { .. } => continue,
            };
            let label = match s.name.is_empty() {
                true => what,
                false => format!("{}: {what}", s.name),
            };
            let chosen = (clip, Some(*depth)) == (self.clip, self.depth);
            let text = match chosen {
                true => RichText::new(label).color(ui.visuals().hyperlink_color),
                false => RichText::new(label),
            };
            if matches!(kind, Kind::Clip { .. }) && level < 12 {
                let id = ui.make_persistent_id((clip, frame, *depth, level));
                let state = egui::collapsing_header::CollapsingState::load_with_default_open(
                    ui.ctx(),
                    id,
                    false,
                );
                state
                    .show_header(ui, |ui| {
                        if ui.selectable_label(chosen, text).clicked() {
                            picked = Some((clip, frame, *depth));
                        }
                    })
                    .body(|ui| {
                        picked = (self.tree(ui, s.character, 0, level + 1)).or(picked);
                    });
            } else if ui.selectable_label(chosen, text).clicked() {
                picked = Some((clip, frame, *depth));
            }
        }
        picked
    }

    fn tree_ui(&mut self, ui: &mut egui::Ui) {
        let mut clip = self.clip;
        egui::ComboBox::from_id_salt("movie-clip")
            .selected_text(self.clip_name(clip))
            .width(180.0)
            .show_ui(ui, |ui| {
                for id in 0..self.characters.len() as u32 {
                    if self.frames(id) > 0 {
                        ui.selectable_value(&mut clip, id, self.clip_name(id));
                    }
                }
            });
        if clip != self.clip {
            self.go(clip, 0, None);
        }
        let picked = egui::ScrollArea::vertical()
            .id_salt("movie-tree")
            .max_height(420.0)
            .auto_shrink([false, true])
            .show(ui, |ui| self.tree(ui, self.clip, self.frame, 0))
            .inner;
        if let Some((clip, frame, depth)) = picked {
            self.go(clip, frame, Some(depth));
        }
    }

    fn draw(&mut self, ctx: &egui::Context) -> Result<(), String> {
        let now = (self.clip, self.frame, self.zoom);
        if (self.picture.as_ref()).is_some_and(|p| (p.clip, p.frame, p.zoom) == now) {
            return Ok(());
        }
        let flash = self.flash.clone()?;
        let stream = self.movie.key.stream.clone();
        let (drawn, corner) = render::render(
            &mut self.lib,
            &stream,
            &flash,
            self.clip,
            self.frame,
            self.zoom,
        )
        .map_err(|e| e.to_string())?;
        let image = egui::ColorImage::from_rgba_unmultiplied(
            [drawn.image.width, drawn.image.height],
            &drawn.image.rgba,
        );
        self.picture = Some(Picture {
            clip: self.clip,
            frame: self.frame,
            zoom: self.zoom,
            texture: ctx.load_texture("movie", image, egui::TextureOptions::LINEAR),
            corner,
            instances: drawn.instances,
        });
        Ok(())
    }

    /// The picture of the frame; dragging moves the chosen instance, its
    /// lower right corner sizes it.
    fn picture_ui(&mut self, ui: &mut egui::Ui) -> Option<ViewAction> {
        if let Err(e) = self.draw(ui.ctx()) {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return None;
        }
        let (texture, corner, instances) = {
            let p = self.picture.as_ref()?;
            (p.texture.clone(), p.corner, p.instances.clone())
        };
        let (area, response) = ui.allocate_exact_size(texture.size_vec2(), Sense::click_and_drag());
        let painter = ui.painter_at(area);
        painter.rect_filled(area, 0.0, Color32::from_gray(70));
        let uv = Rect::from_min_max(Pos2::ZERO, Pos2::new(1.0, 1.0));
        painter.image(texture.id(), area, uv, Color32::WHITE);
        let zoom = self.zoom;
        let to_screen =
            |x: f32, y: f32| area.min + vec2((x - corner[0]) * zoom, (y - corner[1]) * zoom);
        let bounds = |depth: u32| {
            let i = instances.iter().find(|i| i.depth == depth)?;
            let b = i.bounds?;
            Some(Rect::from_min_max(
                to_screen(b[0], b[1]),
                to_screen(b[2], b[3]),
            ))
        };
        let handle = |r: Rect| Rect::from_center_size(r.max, vec2(12.0, 12.0));
        let pressed = response.interact_pointer_pos();
        if response.clicked()
            && let Some(at) = pressed
        {
            // What is on top at the point; the small one before a cover.
            let depth = (instances.iter().rev())
                .filter(|i| bounds(i.depth).is_some_and(|r| r.contains(at)))
                .min_by(|a, b| {
                    let area = |i: &Instance| bounds(i.depth).map_or(0.0, |r| r.area());
                    area(a).total_cmp(&area(b))
                })
                .map(|i| i.depth);
            self.go(self.clip, self.frame, depth);
        }
        let chosen = self.depth.and_then(bounds);
        if response.drag_started()
            && let (Some(rect), Some(at)) = (chosen, ui.input(|i| i.pointer.press_origin()))
        {
            if handle(rect).contains(at) {
                self.drag = Some(Drag::Size([1.0, 1.0]));
            } else if rect.contains(at) {
                self.drag = Some(Drag::Move([0.0, 0.0]));
            }
        }
        if let (Some(drag), Some(rect)) = (&mut self.drag, chosen) {
            let by = response.drag_delta() / zoom;
            match drag {
                Drag::Move(d) => {
                    d[0] += by.x;
                    d[1] += by.y;
                }
                Drag::Size(s) => {
                    let size = rect.size() / zoom;
                    s[0] = (s[0] + by.x / size.x.max(1.0)).max(0.05);
                    s[1] = (s[1] + by.y / size.y.max(1.0)).max(0.05);
                }
            }
        }
        if let Some(rect) = chosen {
            let shown = match self.drag {
                Some(Drag::Move(d)) => rect.translate(vec2(d[0], d[1]) * zoom),
                Some(Drag::Size(s)) => {
                    Rect::from_min_size(rect.min, rect.size() * vec2(s[0], s[1]))
                }
                None => rect,
            };
            let stroke = Stroke::new(1.5, SELECTED);
            painter.rect_stroke(shown, 0.0, stroke, egui::StrokeKind::Outside);
            painter.rect_filled(handle(shown), 1.0, SELECTED);
        }
        if !response.drag_stopped() {
            return None;
        }
        match self.drag.take()? {
            Drag::Move(d) if d != [0.0, 0.0] => {
                self.form.x += d[0].round();
                self.form.y += d[1].round();
            }
            Drag::Size(s) if s != [1.0, 1.0] => {
                self.form.scale[0] *= s[0];
                self.form.scale[1] *= s[1];
            }
            _ => return None,
        }
        self.place_action()
    }

    /// Records the place and size of the chosen instance as the form has it.
    fn place_action(&mut self) -> Option<ViewAction> {
        let depth = self.depth?;
        let (now, was) = (&self.form, &self.form_was);
        let changed = |a: f32, b: f32| (a != b).then_some(a);
        let edit = Edit::Move {
            clip: self.clip.to_string(),
            what: format!("#{depth}"),
            frame: self.frame as u32 + 1,
            x: changed(now.x, was.x),
            y: changed(now.y, was.y),
            scale_x: changed(now.scale[0], was.scale[0]),
            scale_y: changed(now.scale[1], was.scale[1]),
        };
        let label = trf("movie.label_move", &[("title", &self.movie.title)]);
        Some(self.edit(label, vec![edit]))
    }

    fn chosen_ui(&mut self, ui: &mut egui::Ui) -> Option<ViewAction> {
        let Some(depth) = self.depth else {
            ui.weak(tr("movie.choose"));
            return None;
        };
        let character = self.standing().get(&depth)?.character;
        let clip = self.clip.to_string();
        let mut action = None;
        let placed = |f: &Form| (f.x, f.y, f.scale);
        egui::Grid::new("movie-place")
            .num_columns(5)
            .show(ui, |ui| {
                ui.label(tr("movie.place"));
                ui.add(
                    egui::DragValue::new(&mut self.form.x)
                        .speed(0.5)
                        .prefix("x "),
                );
                ui.add(
                    egui::DragValue::new(&mut self.form.y)
                        .speed(0.5)
                        .prefix("y "),
                );
                ui.end_row();
                ui.label(tr("movie.scale"));
                for (scale, axis) in self.form.scale.iter_mut().zip(["x ", "y "]) {
                    let field = egui::DragValue::new(scale).speed(0.01).prefix(axis);
                    ui.add(field.range(0.001..=100.0));
                }
                ui.end_row();
            });
        ui.horizontal(|ui| {
            let ready = placed(&self.form) != placed(&self.form_was);
            if ui
                .add_enabled(ready, egui::Button::new(tr("movie.apply_place")))
                .clicked()
            {
                action = self.place_action();
            }
            if ui
                .button(tr("movie.remove"))
                .on_hover_text(tr("movie.remove_hint"))
                .clicked()
            {
                let edit = Edit::Remove {
                    clip: clip.clone(),
                    what: format!("#{depth}"),
                };
                let label = trf("movie.label_remove", &[("title", &self.movie.title)]);
                action = Some(self.edit(label, vec![edit]));
            }
            if self.frames(character) > 0 && ui.button(tr("movie.open_clip")).clicked() {
                self.go(character, 0, None);
            }
        });
        if text_field(self.characters.get(character as usize)).is_some() {
            ui.separator();
            action = self.text_ui(ui, character).or(action);
        }
        action
    }

    fn text_ui(&mut self, ui: &mut egui::Ui, character: u32) -> Option<ViewAction> {
        let mut action = None;
        let what = character.to_string();
        ui.label(tr("movie.text"));
        ui.add(
            doctor_toolkit_mods::theme::line_edit(&mut self.form.text).desired_width(f32::INFINITY),
        )
        .on_hover_text(tr("movie.text_hint"));
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("movie.field"));
            for (side, axis) in self.form.size.iter_mut().zip(["↔ ", "↕ "]) {
                ui.add(egui::DragValue::new(side).prefix(axis).range(1.0..=4096.0));
            }
            ui.label(tr("movie.letters"));
            ui.add(egui::DragValue::new(&mut self.form.height).range(1.0..=200.0));
        });
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("movie.colour"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.form.colour).desired_width(80.0),
            );
            for (align, key) in
                Align::ALL
                    .into_iter()
                    .zip(["movie.left", "movie.right", "movie.center"])
            {
                ui.selectable_value(&mut self.form.align, align, tr(key));
            }
            ui.checkbox(&mut self.form.wrap, tr("movie.wrap"));
        });
        let looks = |f: &Form| {
            (
                f.text.clone(),
                f.size,
                f.height,
                f.colour.clone(),
                f.align,
                f.wrap,
            )
        };
        let ready = looks(&self.form) != looks(&self.form_was);
        if ui
            .add_enabled(ready, egui::Button::new(tr("movie.apply_text")))
            .clicked()
        {
            let (now, was) = (&self.form, &self.form_was);
            let edit = Edit::SetText {
                what: what.clone(),
                text: (now.text != was.text).then(|| now.text.clone()),
                size: (now.size != was.size).then_some(now.size),
                font: None,
                height: (now.height != was.height).then_some(now.height),
                colour: (now.colour != was.colour).then(|| now.colour.clone()),
                align: (now.align != was.align).then_some(now.align),
                wrap: (now.wrap != was.wrap).then_some(now.wrap),
            };
            let label = trf("movie.label_text", &[("title", &self.movie.title)]);
            action = Some(self.edit(label, vec![edit]));
        }
        if self.form.words.is_empty() {
            return action;
        }
        ui.separator();
        ui.label(tr("movie.words"));
        egui::Grid::new("movie-words")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr("movie.string"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.form.name).desired_width(200.0),
                )
                .on_hover_text(tr("movie.string_hint"));
                ui.end_row();
                for (code, text) in &mut self.form.words {
                    ui.monospace(code.as_str());
                    ui.add(
                        egui::TextEdit::multiline(text)
                            .desired_rows(1)
                            .desired_width(260.0),
                    );
                    ui.end_row();
                }
            });
        let name = self.form.name.trim().trim_start_matches('$').to_owned();
        let ready = doctor_toolkit::text::valid_name(&name)
            && (&self.form.words, &self.form.name) != (&self.form_was.words, &self.form_was.name);
        if ui
            .add_enabled(ready, egui::Button::new(tr("movie.apply_words")))
            .on_hover_text(tr("movie.apply_words_hint"))
            .clicked()
        {
            let label = trf("movie.label_words", &[("title", &self.movie.title)]);
            let request = Request::Words {
                movie: self.movie.title.clone(),
                stream: Some(self.movie.key.stream.clone()),
                what,
                name,
                words: self.form.words.iter().cloned().collect(),
            };
            action = Some(self.action(label, request));
        }
        action
    }

    /// Adding to the clip shown.
    fn add_ui(&mut self, ui: &mut egui::Ui) -> Option<ViewAction> {
        let mut add = None;
        let at = At {
            clip: self.clip.to_string(),
            frame: self.frame + 1,
            x: 20.0,
            y: 20.0,
            ..At::default()
        };
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("movie.add"));
            if ui.button(tr("movie.add_text")).clicked() {
                add = Some(Edit::Text {
                    at: at.clone(),
                    // Goes into the game, whose fonts need not have the letters
                    // of the language of the window.
                    text: "New text".into(),
                    variable: String::new(),
                    size: [150.0, 20.0],
                    font: DEFAULT_FONT.into(),
                    height: 14.0,
                    colour: "#FFFFFF".into(),
                    align: Align::Left,
                    wrap: false,
                });
            }
            if ui.button(tr("movie.add_box")).clicked() {
                add = Some(Edit::Box {
                    at: at.clone(),
                    size: [100.0, 40.0],
                    colour: "#C0202020".into(),
                });
            }
            if ui.button(tr("movie.add_clip")).clicked() {
                add = Some(Edit::Clip {
                    export: String::new(),
                    frames: 1,
                    at: Some(at.clone()),
                });
            }
            if ui.button(tr("movie.add_picture")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("png", &["png"])
                    .pick_file()
            {
                add = Some(Edit::Picture {
                    at: at.clone(),
                    image: path.display().to_string(),
                    size: None,
                });
            }
        });
        let label = trf("movie.label_add", &[("title", &self.movie.title)]);
        add.map(|edit| self.edit(label, vec![edit]))
    }

    fn scripts_ui(&mut self, ui: &mut egui::Ui) -> Option<ViewAction> {
        let mut action = None;
        let here: Vec<usize> = (0..self.scripts.len())
            .filter(|&n| {
                let s = &self.scripts[n].0;
                (s.clip, s.frame) == (self.clip, self.frame)
            })
            .collect();
        ui.horizontal_wrapped(|ui| {
            ui.label(trf("movie.scripts", &[("count", &here.len())]));
            for &n in &here {
                let (script, number) = &self.scripts[n];
                let name = match script.event {
                    None => format!("{number}"),
                    Some(_) => format!("{number} ({})", tr("movie.event")),
                };
                if ui.selectable_label(self.script == Some(n), name).clicked() {
                    let text =
                        (self.flash.as_ref().ok()).and_then(|f| f.script_text(script.code).ok());
                    if let Some(text) = text {
                        self.script = Some(n);
                        self.script_whole = text.whole;
                        self.script_text.clone_from(&text.text);
                        self.script_was = text.text;
                    }
                }
            }
            if ui
                .selectable_label(self.script == Some(usize::MAX), tr("movie.new_script"))
                .clicked()
            {
                self.script = Some(usize::MAX);
                self.script_whole = true;
                self.script_text.clear();
                self.script_was.clear();
            }
        });
        let open = self.script?;
        if !self.script_whole {
            ui.colored_label(ui.visuals().warn_fg_color, tr("movie.not_whole"));
        }
        egui::ScrollArea::both()
            .id_salt("movie-script")
            .max_height(320.0)
            .show(ui, |ui| {
                ui.add(
                    egui::TextEdit::multiline(&mut self.script_text)
                        .code_editor()
                        .desired_rows(12)
                        .desired_width(f32::INFINITY),
                );
            });
        let wrong = match self.script_text == self.script_was {
            true => None,
            false => doctor_toolkit::resource::flash::compile::compile(&self.script_text).err(),
        };
        if let Some(e) = &wrong {
            ui.colored_label(ui.visuals().error_fg_color, e.to_string());
        }
        let ready = wrong.is_none() && self.script_whole && self.script_text != self.script_was;
        if ui
            .add_enabled(ready, egui::Button::new(tr("movie.apply_script")))
            .clicked()
        {
            let (clip, frame) = (self.clip.to_string(), self.frame as u32 + 1);
            let code = self.script_text.clone();
            let edit = match self.scripts.get(open) {
                Some((_, number)) => Edit::ReplaceScript {
                    clip,
                    frame,
                    number: *number,
                    code,
                },
                None => Edit::Script {
                    clip,
                    frame,
                    first: false,
                    code,
                },
            };
            let label = trf("movie.label_script", &[("title", &self.movie.title)]);
            action = Some(self.edit(label, vec![edit]));
        }
        action
    }
}

impl ResourceViewer for MovieView {
    fn show(&mut self, ui: &mut egui::Ui, cx: &mut ViewContext<'_>) -> Option<ViewAction> {
        if let Err(e) = &self.flash {
            ui.colored_label(ui.visuals().error_fg_color, e);
            return None;
        }
        if !cx.in_tab() {
            // The panel is narrow: the picture only, the rest is in the tab.
            let mut action = None;
            ui.horizontal(|ui| {
                ui.strong(tr("movie.title"));
                if ui.button(tr("movie.open_tab")).clicked() {
                    action = Some(ViewAction::OpenInTab(None));
                }
            });
            self.zoom = 0.5;
            let moved = self.picture_ui(ui);
            return action.or(moved);
        }
        let mut action = self.bar(ui);
        self.problems_ui(ui);
        ui.separator();
        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(230.0);
                self.tree_ui(ui);
            });
            ui.separator();
            ui.vertical(|ui| {
                let width = (640.0 * self.zoom).min((ui.available_width() - 330.0).max(240.0));
                egui::ScrollArea::both()
                    .id_salt("movie-picture")
                    .max_width(width + 8.0)
                    .max_height(560.0)
                    .show(ui, |ui| {
                        action = self.picture_ui(ui).or(action.take());
                    });
                action = self.add_ui(ui).or(action.take());
                ui.weak(tr("movie.no_scripts_run"));
            });
            ui.separator();
            ui.vertical(|ui| {
                ui.set_width(310.0);
                action = self.chosen_ui(ui).or(action.take());
            });
        });
        ui.separator();
        self.scripts_ui(ui).or(action)
    }

    fn has_unsaved_edits(&self) -> bool {
        self.is_changed() && !self.sent
    }

    fn state(&self) -> Option<Box<dyn std::any::Any>> {
        Some(Box::new(Kept {
            movie: (self.movie.title.clone(), self.movie.key.stream.clone()),
            clip: self.clip,
            frame: self.frame,
            depth: self.depth,
            zoom: self.zoom,
            language: self.language,
        }))
    }

    fn restore(&mut self, state: Box<dyn std::any::Any>) {
        let Ok(kept) = state.downcast::<Kept>() else {
            return;
        };
        let movie = (self.lib.movies.iter())
            .find(|m| (&m.title, &m.key.stream) == (&kept.movie.0, &kept.movie.1))
            .cloned();
        if let Some(movie) = movie
            && movie.key != self.movie.key
        {
            self.open(movie);
        }
        self.zoom = kept.zoom;
        if kept.language < self.languages.len() {
            self.language = kept.language;
            self.lib.words = self.languages[kept.language].1.clone();
        }
        if kept.frame < self.frames(kept.clip) {
            self.go(kept.clip, kept.frame, kept.depth);
        }
    }
}

#[cfg(test)]
impl MovieView {
    /// Chooses an instance of the movie by its name.
    pub fn choose(&mut self, name: &str) {
        let depth = (self.standing().into_iter())
            .find(|(_, s)| s.name == name)
            .map(|(d, _)| d);
        self.go(self.clip, self.frame, depth);
    }

    pub fn move_by(&mut self, x: f32, y: f32) -> Option<ViewAction> {
        self.form.x += x;
        self.form.y += y;
        self.place_action()
    }

    pub fn place_of(&self) -> [f32; 2] {
        [self.form.x, self.form.y]
    }
}
