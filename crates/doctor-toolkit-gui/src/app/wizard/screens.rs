//! An item of the pause menu, an element of the HUD or a screen
//! ([`doctor_toolkit::screens::recipes`]).

use doctor_toolkit::resource::flash::compile::compile;
use doctor_toolkit::screens::recipes::{
    Action, Button, CounterChange, HudElement, MenuItem, NewScreen, Shown,
};
use doctor_toolkit::screens::request::{self, Request};
use doctor_toolkit::screens::{self};
use doctor_toolkit_mods::i18n::{tr, trf};

use super::{Start, Task, Tx};
use crate::app::BrowserApp;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum What {
    MenuItem,
    Hud,
    Screen,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Does {
    Close,
    Open,
    Script,
}

/// A button or an item as it is typed.
#[derive(Debug, Clone)]
struct Act {
    text: String,
    does: Does,
    tag: String,
    code: String,
}

impl Act {
    fn new(does: Does) -> Self {
        Self {
            text: String::new(),
            does,
            tag: String::new(),
            code: String::new(),
        }
    }

    fn action(&self) -> Action {
        match self.does {
            Does::Close => Action::Close,
            Does::Open => Action::Open(self.tag.trim().to_owned()),
            Does::Script => Action::Script(self.code.clone()),
        }
    }

    fn ui(&mut self, ui: &mut egui::Ui, id: usize, may_close: bool, tags: &[String]) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("wizard.screens.text"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.text).desired_width(180.0))
                .on_hover_text(tr("wizard.screens.text_hint"));
            let mut kinds = vec![
                (Does::Open, "wizard.screens.opens"),
                (Does::Script, "wizard.screens.runs"),
            ];
            if may_close {
                kinds.insert(0, (Does::Close, "wizard.screens.closes"));
            }
            for (does, key) in kinds {
                ui.selectable_value(&mut self.does, does, tr(key));
            }
            if self.does == Does::Open {
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.tag).desired_width(50.0));
                egui::ComboBox::from_id_salt(("screens-tags", id))
                    .selected_text(tr("wizard.screens.tags"))
                    .show_ui(ui, |ui| {
                        for tag in tags {
                            if ui.selectable_label(*tag == self.tag, tag).clicked() {
                                self.tag.clone_from(tag);
                            }
                        }
                    });
            }
        });
        if self.does == Does::Script {
            ui.add(
                egui::TextEdit::multiline(&mut self.code)
                    .code_editor()
                    .desired_rows(4)
                    .desired_width(f32::INFINITY),
            );
        }
    }

    fn check(&self) -> Result<(), String> {
        if self.text.trim().is_empty() {
            return Err(tr("wizard.screens.need_text").to_owned());
        }
        match self.does {
            Does::Open if self.tag.trim().len() != 4 => {
                Err(tr("wizard.screens.need_tag").to_owned())
            }
            Does::Script => compile(&self.code).map(|_| ()).map_err(|e| e.to_string()),
            _ => Ok(()),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Value {
    Health,
    Money,
    Counter,
    Expression,
}

pub(crate) struct Screens {
    what: What,
    item: Act,
    // The element of the HUD.
    name: String,
    label: String,
    value: Value,
    expression: String,
    start: i32,
    changes: Vec<CounterChange>,
    place: [f32; 2],
    size: [f32; 2],
    height: f32,
    boxed: bool,
    // The screen.
    tag: String,
    heading: String,
    text: String,
    buttons: Vec<Act>,
    by_message: bool,
    message: String,
    /// Tags of the screens there are.
    tags: Option<Vec<String>>,
    notes: Vec<String>,
}

impl Screens {
    pub fn new(_app: &mut BrowserApp, _start: &Start) -> Self {
        Self {
            what: What::MenuItem,
            item: Act::new(Does::Open),
            name: String::new(),
            label: String::new(),
            value: Value::Counter,
            expression: String::new(),
            start: 0,
            changes: vec![CounterChange {
                message: String::new(),
                by: 1,
                set: false,
            }],
            place: [20.0, 150.0],
            size: [150.0, 20.0],
            height: 14.0,
            boxed: true,
            tag: String::new(),
            heading: String::new(),
            text: String::new(),
            buttons: vec![Act::new(Does::Close)],
            by_message: false,
            message: String::new(),
            tags: None,
            notes: Vec::new(),
        }
    }

    /// `what=item|hud|screen`, then the fields of the page by their names.
    pub fn preset(&mut self, key: &str, value: &str, _app: &mut BrowserApp) {
        let text = || value.to_owned();
        match key {
            "what" => {
                self.what = match value {
                    "hud" => What::Hud,
                    "screen" => What::Screen,
                    _ => What::MenuItem,
                }
            }
            "text" if self.what == What::MenuItem => self.item.text = text(),
            "opens" => self.item.tag = text(),
            "name" => self.name = text(),
            "label" => self.label = text(),
            "count" => {
                let (message, by) = value.split_once(':').unwrap_or((value, "1"));
                self.value = Value::Counter;
                self.changes = vec![CounterChange {
                    message: message.to_owned(),
                    by: by.parse().unwrap_or(1),
                    set: false,
                }];
            }
            "tag" => self.tag = text(),
            "heading" => self.heading = text(),
            "text" => self.text = text(),
            "button" => self.buttons[0].text = text(),
            "message" => (self.by_message, self.message) = (true, text()),
            _ => {}
        }
    }

    fn request(&self) -> Request {
        match self.what {
            What::MenuItem => Request::MenuItem(MenuItem {
                text: self.item.text.trim().to_owned(),
                action: self.item.action(),
            }),
            What::Hud => Request::HudElement(HudElement {
                name: self.name.trim().to_owned(),
                label: self.label.clone(),
                shows: match self.value {
                    Value::Health => Shown::Health,
                    Value::Money => Shown::Money,
                    Value::Expression => Shown::Expression(self.expression.clone()),
                    Value::Counter => Shown::Counter {
                        start: self.start,
                        changes: self.changes.clone(),
                    },
                },
                x: self.place[0],
                y: self.place[1],
                size: self.size,
                height: self.height,
                colour: "#FFFFFF".into(),
                align: Default::default(),
                background: self.boxed.then(|| "#A0101018".into()),
            }),
            What::Screen => Request::Screen(NewScreen {
                tag: self.tag.trim().to_owned(),
                movie: String::new(),
                heading: self.heading.clone(),
                text: self.text.clone(),
                buttons: (self.buttons.iter())
                    .map(|b| Button {
                        text: b.text.trim().to_owned(),
                        action: b.action(),
                    })
                    .collect(),
                background: "#D9100808".into(),
                message: self.by_message.then(|| self.message.trim().to_owned()),
            }),
        }
    }

    fn read_tags(&mut self, app: &BrowserApp) {
        if self.tags.is_some() {
            return;
        }
        let read = || {
            let (game, index) = (app.game.as_ref()?, app.index.as_ref()?);
            let ws = app.workspace.as_ref()?;
            let stream = Some(screens::GAME_STREAM);
            let base = screens::find(game, ws, index, stream, "basescreen").ok()?;
            screens::recipes::screen_tags(&base.open(game, ws).ok()?).ok()
        };
        self.tags = Some(read().unwrap_or_default());
    }

    fn hud_ui(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("screens-hud")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr("wizard.screens.name"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.name).desired_width(180.0))
                    .on_hover_text(tr("wizard.screens.name_hint"));
                ui.end_row();
                ui.label(tr("wizard.screens.label"));
                ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.label).desired_width(180.0));
                ui.end_row();
                ui.label(tr("wizard.screens.shows"));
                ui.horizontal_wrapped(|ui| {
                    for (value, key) in [
                        (Value::Counter, "wizard.screens.counter"),
                        (Value::Health, "wizard.screens.health"),
                        (Value::Money, "wizard.screens.money"),
                        (Value::Expression, "wizard.screens.expression"),
                    ] {
                        ui.selectable_value(&mut self.value, value, tr(key));
                    }
                });
                ui.end_row();
                ui.label(tr("wizard.screens.place"));
                ui.horizontal(|ui| {
                    let field = |v, axis: &str, to: f32| {
                        egui::DragValue::new(v)
                            .prefix(axis.to_owned())
                            .range(0.0..=to)
                    };
                    let ([x, y], [w, h]) = (&mut self.place, &mut self.size);
                    ui.add(field(x, "x ", 640.0));
                    ui.add(field(y, "y ", 480.0));
                    ui.add(field(w, "↔ ", 640.0));
                    ui.add(field(h, "↕ ", 480.0));
                    ui.label(tr("movie.letters"));
                    ui.add(field(&mut self.height, "", 60.0));
                    ui.checkbox(&mut self.boxed, tr("wizard.screens.boxed"));
                });
                ui.end_row();
            });
        match self.value {
            Value::Counter => {
                ui.add_space(4.0);
                ui.label(tr("wizard.screens.counter_hint"));
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.screens.start"));
                    ui.add(egui::DragValue::new(&mut self.start));
                });
                let mut remove = None;
                for (n, change) in self.changes.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.label(tr("wizard.screens.message"));
                        ui.add(
                            doctor_toolkit_mods::theme::line_edit(&mut change.message)
                                .desired_width(220.0),
                        );
                        ui.selectable_value(&mut change.set, false, tr("wizard.screens.adds"));
                        ui.selectable_value(&mut change.set, true, tr("wizard.screens.sets"));
                        ui.add(egui::DragValue::new(&mut change.by));
                        if n > 0 && ui.button("×").clicked() {
                            remove = Some(n);
                        }
                    });
                }
                if let Some(n) = remove {
                    self.changes.remove(n);
                }
                if ui.button(tr("wizard.screens.add_message")).clicked() {
                    self.changes.push(CounterChange {
                        message: String::new(),
                        by: 1,
                        set: false,
                    });
                }
            }
            Value::Expression => {
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.expression)
                        .hint_text("extern.hudd_hp / 2")
                        .desired_width(320.0),
                );
            }
            Value::Health | Value::Money => {}
        }
    }

    fn screen_ui(&mut self, ui: &mut egui::Ui) {
        egui::Grid::new("screens-new")
            .num_columns(2)
            .show(ui, |ui| {
                ui.label(tr("wizard.screens.tag"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.tag)
                        .desired_width(60.0)
                        .char_limit(4),
                )
                .on_hover_text(tr("wizard.screens.tag_hint"));
                ui.end_row();
                ui.label(tr("wizard.screens.heading"));
                ui.add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.heading).desired_width(320.0),
                );
                ui.end_row();
                ui.label(tr("wizard.screens.body"));
                ui.add(
                    egui::TextEdit::multiline(&mut self.text)
                        .desired_rows(3)
                        .desired_width(320.0),
                );
                ui.end_row();
                ui.checkbox(&mut self.by_message, tr("wizard.screens.by_message"));
                ui.add_enabled(
                    self.by_message,
                    doctor_toolkit_mods::theme::line_edit(&mut self.message).desired_width(220.0),
                );
                ui.end_row();
            });
        ui.add_space(4.0);
        ui.label(tr("wizard.screens.buttons"));
        let tags = self.tags.clone().unwrap_or_default();
        let mut remove = None;
        for (n, button) in self.buttons.iter_mut().enumerate() {
            button.ui(ui, n + 1, true, &tags);
            if ui
                .small_button(tr("wizard.screens.remove_button"))
                .clicked()
            {
                remove = Some(n);
            }
        }
        if let Some(n) = remove {
            self.buttons.remove(n);
        }
        if self.buttons.len() < 5 && ui.button(tr("wizard.screens.add_button")).clicked() {
            self.buttons.push(Act::new(Does::Close));
        }
    }
}

impl Task for Screens {
    fn steps(&self) -> &'static [&'static str] {
        &["wizard.screens.step.what", "wizard.screens.step.fields"]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        self.read_tags(app);
        if step == 0 {
            for (what, key) in [
                (What::MenuItem, "wizard.screens.what_item"),
                (What::Hud, "wizard.screens.what_hud"),
                (What::Screen, "wizard.screens.what_screen"),
            ] {
                ui.radio_value(&mut self.what, what, tr(key));
            }
            ui.add_space(6.0);
            ui.label(tr(match self.what {
                What::MenuItem => "wizard.screens.about_item",
                What::Hud => "wizard.screens.about_hud",
                What::Screen => "wizard.screens.about_screen",
            }));
            return;
        }
        match self.what {
            What::MenuItem => {
                let tags = self.tags.clone().unwrap_or_default();
                self.item.ui(ui, 0, false, &tags);
            }
            What::Hud => self.hud_ui(ui),
            What::Screen => self.screen_ui(ui),
        }
        for note in &self.notes {
            ui.colored_label(ui.visuals().warn_fg_color, note);
        }
    }

    fn check(&self, step: usize, app: &BrowserApp) -> Result<(), String> {
        let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
        if step == 0 {
            return match game.find_stream(screens::GAME_STREAM) {
                Some(_) => Ok(()),
                None => Err(trf(
                    "wizard.screens.no_stream",
                    &[("stream", &screens::GAME_STREAM)],
                )),
            };
        }
        let need = |ok: bool, key: &str| match ok {
            true => Ok(()),
            false => Err(tr(key).to_owned()),
        };
        match self.what {
            What::MenuItem => self.item.check(),
            What::Hud => {
                need(
                    doctor_toolkit::text::valid_name(self.name.trim()),
                    "wizard.screens.need_name",
                )?;
                match self.value {
                    Value::Counter => need(
                        self.changes.iter().all(|c| !c.message.trim().is_empty()),
                        "wizard.screens.need_message",
                    ),
                    Value::Expression => compile(&format!("a = ({});", self.expression))
                        .map(|_| ())
                        .map_err(|e| e.to_string()),
                    Value::Health | Value::Money => Ok(()),
                }
            }
            What::Screen => {
                need(self.tag.trim().len() == 4, "wizard.screens.need_tag")?;
                need(
                    !self.by_message || !self.message.trim().is_empty(),
                    "wizard.screens.need_message",
                )?;
                self.buttons.iter().try_for_each(Act::check)
            }
        }
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let mut lines = Vec::new();
        match self.what {
            What::MenuItem => {
                lines.push(trf(
                    "wizard.screens.summary_item",
                    &[("text", &self.item.text)],
                ));
            }
            What::Hud => {
                lines.push(trf("wizard.screens.summary_hud", &[("name", &self.name)]));
                if self.value == Value::Counter {
                    lines.push(tr("wizard.screens.summary_counter").to_owned());
                }
            }
            What::Screen => {
                lines.push(trf("wizard.screens.summary_screen", &[("tag", &self.tag)]));
                if self.by_message {
                    lines.push(trf(
                        "wizard.screens.summary_message",
                        &[("message", &self.message)],
                    ));
                }
            }
        }
        lines
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let (game, index) = app
            .game
            .clone()
            .zip(app.index.clone())
            .ok_or(tr("edits.no_game"))?;
        let done = request::run(&game, app.workspace_mut()?, &index, &self.request(), None)
            .map_err(|e| e.to_string())?;
        self.notes = done.notes;
        self.tags = None;
        match done.operation {
            Some(_) => Ok(self.summary(app).remove(0)),
            None => Err(tr("wizard.screens.no_change").to_owned()),
        }
    }
}
