//! Mission presets and a deterministic message-by-message rehearsal.
use super::*;
use doctor_toolkit::mission::{MAX_POSTS, MAX_WAVES, Rehearsal, Trial, Wave};

use doctor_toolkit::level::block::{self, BlockPlan, Purpose};
use doctor_toolkit::mission::templates::{BusinessTask, CARMINE, bank_rescue, business};
use doctor_toolkit::npc::families::influence::{Map, Site};
const TEMPLATES: [&str; 4] = ["rescue", "signals", "defence", "ambush"];
/// Every template, as they are offered.
const CARDS: [&str; 6] = ["business", "defence", "ambush", "rescue", "bank", "signals"];

fn wave(call: Option<&str>, count: usize) -> Wave {
    Wave {
        filter: CARMINE.into(),
        call: call.map(str::to_owned),
        posts: vec![UNSET; count],
    }
}

fn line(key: &str) -> Text {
    Text::new(tr(&format!("wizard.mission.{key}")))
}

/// Used by both the influence map and the picker in the wizard.
pub(in crate::app) fn site_mission(ui: &mut egui::Ui, site: &Site) -> Option<MissionSpec> {
    let mut choice = None;
    for (key, task) in [
        ("take", BusinessTask::Capture),
        ("defend", BusinessTask::Defend),
    ] {
        if ui
            .button(tr(&format!("wizard.mission.{key}")))
            .on_hover_text(tr("wizard.mission.site_hint"))
            .clicked()
        {
            match business(site, task) {
                Ok(spec) => choice = Some(spec),
                Err(e) => {
                    ui.colored_label(ui.visuals().error_fg_color, e.to_string());
                }
            }
        }
    }
    choice
}

impl NewMission {
    pub(in crate::app::wizard) fn template(&mut self, key: &str) {
        if !TEMPLATES.contains(&key) {
            return;
        }
        let mut spec = blank();
        spec.level = self.spec.level.clone();
        spec.id = key.into();
        spec.title = line(key).text;
        spec.complete = Some(line("victory"));
        spec.reward.money = Some(5000);
        spec.start = Begin::Place(Place::at(UNSET));
        let goal = |key: &str| Goal {
            text: line(key),
            ..new_goal()
        };
        let venue = match spec.level.as_str() {
            "gf2/miami" => 1,
            "gf2/cuba" => 20,
            _ => 16,
        };
        spec.goals = match key {
            "rescue" => {
                spec.rescue = Some(mission::Rescue {
                    bank: None,
                    house: String::new(),
                    profile: None,
                    base: "NPC_CRW_0001".into(),
                });
                spec.fail = Some(Fail {
                    text: line("rescue_failed"),
                    time_limit: Some(180.),
                    signals: vec![],
                });
                vec![
                    Goal {
                        waves: vec![wave(None, 2)],
                        ..goal("door_goal")
                    },
                    goal("prisoner"),
                    goal("extract"),
                ]
            }
            "signals" => vec![
                Goal {
                    on_complete: Some("cell_open".into()),
                    waves: vec![wave(None, 2)],
                    ..goal("cell")
                },
                Goal {
                    on_complete: Some("prisoner_freed".into()),
                    ..goal("prisoner")
                },
                goal("extract"),
            ],
            "defence" => vec![
                Goal {
                    kind: GoalKind::Own {
                        venue,
                        family: PLAYER_FAMILY.into(),
                        marker: None,
                    },
                    ..goal("capture")
                },
                Goal {
                    kind: GoalKind::Hold {
                        venue,
                        family: PLAYER_FAMILY.into(),
                        seconds: 60.,
                        marker: None,
                    },
                    waves: if spec.level == "gf2/queens" {
                        vec![wave(None, 3), wave(Some("guard_call"), 2)]
                    } else {
                        vec![]
                    },
                    ..goal("protect")
                },
            ],
            _ => vec![
                Goal {
                    waves: vec![wave(None, 2)],
                    ..goal("advance")
                },
                Goal {
                    waves: vec![wave(None, 3)],
                    ..goal("exit")
                },
            ],
        };
        self.set_spec(spec);
    }

    pub(super) fn rescue_ui(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        let Some(rescue) = &mut self.spec.rescue else {
            return;
        };
        ui.horizontal(|ui| {
            ui.label(tr("wizard.mission.host_base"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut rescue.base));
        });
        if let Some(bank) = &rescue.bank {
            ui.monospace(bank.stream(&self.spec.level));
            ui.label(tr(if bank.escort {
                "wizard.mission.bank_escort"
            } else {
                "wizard.mission.bank_hint"
            }));
            return;
        }
        ui.label(tr("wizard.mission.rescue_hint"));
        let mut place = None;
        egui::ComboBox::from_label(tr("wizard.mission.rescue_door"))
            .selected_text(if rescue.house.is_empty() {
                "…"
            } else {
                &rescue.house
            })
            .show_ui(ui, |ui| {
                if let Some(ws) = &app.workspace {
                    match mission::rescue::available(ws, &self.spec.level) {
                        Ok(doors) if !doors.is_empty() => {
                            for door in doors {
                                let [x, y, z] = door.position;
                                let label = format!(
                                    "{} · {x:.1}, {y:.1}, {z:.1} · {}",
                                    door.stream, door.house
                                );
                                if ui
                                    .selectable_value(&mut rescue.house, door.house, label)
                                    .clicked()
                                {
                                    place = Some([x, y + 1., z - 1.]);
                                }
                            }
                            return;
                        }
                        Err(e) => {
                            ui.label(e.to_string());
                        }
                        Ok(_) => {}
                    }
                }
                ui.label(tr("wizard.mission.no_door"));
            });
        if let Some(position) = place {
            self.put(Spot::Goal(0), position);
        }
    }

    /// The templates as cards, before anything is written into the draft.
    pub(super) fn template_cards(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.add_space(6.0);
        ui.strong(tr("wizard.mission.templates_first"));
        let gap = ui.spacing().item_spacing.x;
        let columns = ((ui.available_width() / 300.0) as usize).clamp(1, 3);
        let width = (ui.available_width() - gap * (columns - 1) as f32) / columns as f32;
        let mut chosen = None;
        for row in CARDS.chunks(columns) {
            ui.horizontal(|ui| {
                for &key in row {
                    let title = tr(&format!("wizard.mission.{key}"));
                    let about = tr(&format!("wizard.mission.about_{key}"));
                    let mut text = egui::text::LayoutJob::default();
                    let body = egui::TextStyle::Body.resolve(ui.style());
                    let small = egui::TextStyle::Small.resolve(ui.style());
                    let format = |font, color| egui::TextFormat::simple(font, color);
                    text.append(title, 0.0, format(body, ui.visuals().strong_text_color()));
                    text.append(
                        &format!("\n{about}"),
                        0.0,
                        format(small, ui.visuals().text_color()),
                    );
                    let card = egui::Button::new(text)
                        .right_text("")
                        .wrap()
                        .min_size(egui::vec2(width, 52.0));
                    if ui.add_sized([width, 52.0], card).clicked() {
                        chosen = Some(key);
                    }
                }
            });
        }
        ui.weak(tr("wizard.mission.templates_or"));
        if let Some(key) = chosen {
            self.start_template(key, app);
        }
    }

    /// The same templates in the row of buttons over a draft.
    pub(super) fn template_menu(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.menu_button(tr("wizard.mission.templates"), |ui| {
            for key in CARDS {
                if ui
                    .button(tr(&format!("wizard.mission.{key}")))
                    .on_hover_text(tr(&format!("wizard.mission.about_{key}")))
                    .clicked()
                {
                    self.start_template(key, app);
                    ui.close();
                }
            }
        });
    }

    fn start_template(&mut self, key: &'static str, app: &BrowserApp) {
        self.timeline.bank = None;
        self.timeline.sites = None;
        match key {
            "business" => {
                let read = || -> Result<Map, String> {
                    let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
                    let reader = app
                        .workspace
                        .as_ref()
                        .map(|w| Ok(w.reader()))
                        .unwrap_or_else(|| app.workspace_for_reading())?;
                    Map::read(game, &reader).map_err(|e| e.to_string())
                };
                self.timeline = Timeline::default();
                self.message = match read() {
                    Ok(map) => {
                        self.timeline.sites = Some((app.history_place(), map));
                        None
                    }
                    Err(e) => Some(e),
                };
            }
            "bank" => {
                let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
                else {
                    return;
                };
                self.timeline = Timeline::default();
                self.message = match block::load(&path) {
                    Ok(plan) if plan.lots.iter().any(|l| l.usage().purpose == Purpose::Bank) => {
                        self.timeline.bank = Some(Box::new(plan));
                        None
                    }
                    Ok(_) => Some(tr("wizard.mission.bank_none").into()),
                    Err(e) => Some(e.to_string()),
                };
            }
            _ if self.spec == blank() && !self.own_stream => self.template(key),
            _ => self.timeline.replace = Some(key),
        }
    }

    /// What a chosen template still has to be told.
    pub(super) fn templates_ui(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        if let Some((stamp, map)) = &self.timeline.sites {
            let mut selected = None;
            if *stamp != app.history_place() {
                ui.colored_label(ui.visuals().error_fg_color, tr("influence.refresh"));
            } else {
                ui.label(tr("wizard.mission.choose_site"));
                egui::ScrollArea::vertical()
                    .id_salt("mission-sites")
                    .max_height(155.)
                    .show(ui, |ui| {
                        for site in map.sites.iter().filter(|s| {
                            s.level == self.spec.level
                                && s.starting_defense().is_some()
                                && s.entrance.is_some()
                        }) {
                            ui.push_id(site.id, |ui| {
                                ui.horizontal_wrapped(|ui| {
                                    if let Some(spec) = site_mission(ui, site) {
                                        selected = Some(spec);
                                    }
                                    ui.label(format!(
                                        "#{} · {}",
                                        site.id,
                                        site.name.unwrap_or(tr("influence.site"))
                                    ));
                                })
                            });
                        }
                    });
            }
            if ui.button(tr("wizard.mission.keep")).clicked() {
                self.timeline.sites = None;
            } else if let Some(spec) = selected {
                self.set_spec(spec);
            }
        }
        if self
            .spec
            .goals
            .iter()
            .any(|g| matches!(g.kind, GoalKind::Own { .. } | GoalKind::Hold { .. }))
        {
            ui.label(tr("wizard.mission.site_hint"));
        }
        if let Some(plan) = &self.timeline.bank {
            let mut selected = None;
            let mut cancel = false;
            ui.horizontal_wrapped(|ui| {
                ui.label(tr("wizard.mission.bank_replace"));
                for lot in plan
                    .lots
                    .iter()
                    .filter(|l| l.usage().purpose == Purpose::Bank)
                {
                    let [x, _, z] = lot.position;
                    if ui
                        .button(format!("{} · #{} ({x:.1}, {z:.1})", plan.spec.id, lot.id))
                        .clicked()
                    {
                        selected = Some(bank_rescue(plan, lot.id));
                    }
                }
                cancel = ui.button(tr("wizard.mission.keep")).clicked();
            });
            if cancel {
                self.timeline.bank = None;
                self.message = None;
            } else if let Some(choice) = selected {
                match choice {
                    Ok(spec) => {
                        self.set_spec(spec);
                        self.message = None;
                    }
                    Err(e) => self.message = Some(e.to_string()),
                }
            }
        }
        if let Some(key) = self.timeline.replace {
            ui.horizontal_wrapped(|ui| {
                ui.label(trf(
                    "wizard.mission.replace",
                    &[("name", &tr(&format!("wizard.mission.{key}")))],
                ));
                if ui.button(tr("wizard.mission.apply")).clicked() {
                    self.template(key);
                }
                if ui.button(tr("wizard.mission.keep")).clicked() {
                    self.timeline.replace = None;
                }
            });
        }
    }
}

pub(super) fn waves(ui: &mut egui::Ui, goal: &mut Goal) {
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("wizard.mission.emit"));
        opt_edit(ui, &mut goal.on_complete, "cell_open");
    });
    let mut remove = None;
    for (n, item) in goal.waves.iter_mut().enumerate() {
        ui.push_id(("wave", n), |ui| {
            ui.group(|ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(trf("wizard.mission.wave", &[("n", &(n + 1))]));
                    ui.label(tr("wizard.mission.enemies"));
                    let mut count = item.posts.len();
                    if ui
                        .add(egui::DragValue::new(&mut count).range(1..=MAX_POSTS))
                        .changed()
                    {
                        item.posts.resize(count, UNSET);
                    }
                    if ui
                        .small_button("×")
                        .on_hover_text(tr("wizard.mission.remove_wave"))
                        .clicked()
                    {
                        remove = Some(n);
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    ui.label(tr("wizard.mission.filter"));
                    ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut item.filter)
                            .desired_width(295.)
                            .font(egui::TextStyle::Monospace),
                    );
                    if ui.small_button(tr("wizard.mission.carmine")).clicked() {
                        item.filter = CARMINE.into();
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let mut called = item.call.is_some();
                    if ui
                        .checkbox(&mut called, tr("wizard.mission.call"))
                        .changed()
                    {
                        item.call = called.then(|| "guard_call".into());
                    }
                    if let Some(m) = &mut item.call {
                        ui.add(doctor_toolkit_mods::theme::line_edit(m));
                    } else {
                        ui.weak(tr("wizard.mission.auto"));
                    }
                });
            });
        });
    }
    if let Some(n) = remove {
        goal.waves.remove(n);
    }
    if ui
        .add_enabled(
            goal.waves.len() < MAX_WAVES,
            egui::Button::new(tr("wizard.mission.add_wave")),
        )
        .clicked()
    {
        goal.waves.push(wave(None, 1));
    }
    if !goal.waves.is_empty() {
        ui.weak(tr("wizard.mission.wave_note"));
    }
}

pub(super) fn sequence(ui: &mut egui::Ui, spec: &MissionSpec) {
    if !spec.routes.is_empty() {
        graph(ui, spec);
        return;
    }
    ui.horizontal_wrapped(|ui| {
        ui.strong(tr("wizard.mission.start"));
        for (n, g) in spec.goals.iter().enumerate() {
            ui.weak("→");
            ui.group(|ui| {
                ui.vertical(|ui| {
                    ui.strong(format!("{} · {}", n + 1, tr(kind_key(&g.kind))));
                    if !g.waves.is_empty() {
                        ui.small(trf("wizard.mission.waves", &[("n", &g.waves.len())]));
                    }
                    if let Some(m) = &g.on_complete {
                        ui.monospace(m);
                    }
                });
            });
        }
        ui.weak("→");
        ui.strong(tr("wizard.mission.victory"));
        if let Some(m) = spec.reward.money {
            ui.monospace(format!("${m}"));
        }
    });
}

#[derive(Default)]
pub(super) struct Timeline {
    trace: Option<(MissionSpec, Trial, Result<Rehearsal, String>)>,
    trial: Trial,
    cursor: usize,
    replace: Option<&'static str>,
    bank: Option<Box<BlockPlan>>,
    sites: Option<((usize, u64), Map)>,
}

impl Timeline {
    pub(super) fn ui(&mut self, ui: &mut egui::Ui, spec: &MissionSpec) {
        sequence(ui, spec);
        ui.weak(tr("wizard.mission.assumptions"));
        ui.horizontal_wrapped(|ui| {
            ui.checkbox(&mut self.trial.calls, tr("wizard.mission.ring"));
            ui.checkbox(&mut self.trial.retake, tr("wizard.mission.retake"));
            if spec.rescue.is_some() {
                ui.checkbox(&mut self.trial.hostage_dead, tr("wizard.mission.host_dead"));
            }
            if spec
                .rescue
                .as_ref()
                .and_then(|r| r.bank.as_ref())
                .is_some_and(|bank| bank.escort)
            {
                ui.checkbox(
                    &mut self.trial.left_behind,
                    tr("wizard.mission.left_behind"),
                );
            }
            ui.label(tr("wizard.mission.wait"));
            ui.add(egui::DragValue::new(&mut self.trial.wait).range(0..=36000));
        });
        for route in &spec.routes {
            if let Some(message) = &route.when
                && (1..=MAX_GOALS).contains(&route.from)
            {
                let bit = 1 << (route.from - 1);
                let mut use_it = self.trial.branches & bit != 0;
                if ui
                    .checkbox(
                        &mut use_it,
                        format!("{} → {}   {message}", route.from, route.to),
                    )
                    .changed()
                {
                    self.trial.branches ^= bit;
                }
            }
        }
        if ui.button(tr("wizard.mission.test")).clicked() {
            self.trace = Some((
                spec.clone(),
                self.trial,
                mission::rehearse(spec, self.trial).map_err(|e| e.to_string()),
            ));
            self.cursor = 0;
        }
        let Some((source, options, result)) = &self.trace else {
            return;
        };
        if spec != source || options != &self.trial {
            ui.colored_label(ui.visuals().warn_fg_color, tr("wizard.mission.stale"));
            return;
        }
        let trace = match result {
            Ok(r) => r,
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return;
            }
        };
        if trace.reached && !trace.failed {
            ui.strong(tr("wizard.mission.reached"));
        } else {
            let key = if trace.failed {
                "wizard.mission.failed_at"
            } else {
                "wizard.mission.stalled"
            };
            ui.colored_label(ui.visuals().error_fg_color, trf(key, &[("n", &trace.goal)]));
        }
        let len = trace.messages.len();
        if len == 0 {
            return;
        }
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("wizard.mission.reset")).clicked() {
                self.cursor = 0;
            }
            if ui
                .add_enabled(self.cursor > 0, egui::Button::new("◀"))
                .clicked()
            {
                self.cursor -= 1;
            }
            ui.monospace(format!("{}/{}", self.cursor + 1, len));
            if ui
                .add_enabled(
                    self.cursor + 1 < len,
                    egui::Button::new(tr("wizard.mission.step_message")),
                )
                .clicked()
            {
                self.cursor += 1;
            }
            if ui.button(tr("wizard.mission.last")).clicked() {
                self.cursor = len - 1;
            }
        });
        ui.group(|ui| {
            let first = self.cursor.saturating_sub(2);
            for (n, (time, name)) in trace.messages.iter().enumerate().skip(first).take(5) {
                if ui
                    .selectable_label(n == self.cursor, format!("{time:>8.2}   {name}"))
                    .clicked()
                {
                    self.cursor = n;
                }
            }
        });
    }
}

/// Numbered sockets keep the overview compact even with lengthy translations.
fn graph(ui: &mut egui::Ui, spec: &MissionSpec) {
    let count = spec.goals.len();
    let w = ui.available_width().max(120.);
    let (area, _) = ui.allocate_exact_size(egui::vec2(w, 112.), egui::Sense::hover());
    let at = |n: usize| {
        egui::pos2(
            area.left() + w * ((n as f32 - 0.5) / count as f32),
            area.center().y,
        )
    };
    let painter = ui.painter();
    let normal = ui.visuals().text_color();
    for n in 1..=count {
        let start = at(n);
        for (alt, end) in [
            (false, spec.successor(n)),
            (true, spec.alternative(n).map(|r| r.to)),
        ] {
            let Some(to) = end.filter(|&k| k > n && k <= count) else {
                continue;
            };
            let finish = at(to);
            let stroke = egui::Stroke::new(
                1.7,
                if alt {
                    ui.visuals().warn_fg_color
                } else {
                    normal
                },
            );
            if !alt && to == n + 1 {
                let point = start + egui::vec2(13., 0.);
                painter.arrow(point, finish - point - egui::vec2(13., 0.), stroke);
            } else {
                let side = if alt { -1. } else { 1. };
                let offset = egui::vec2(0., side * (21. + (to - n) as f32 * 6.));
                let corner = finish + offset;
                painter.line_segment([start, start + offset], stroke);
                painter.line_segment([start + offset, corner], stroke);
                painter.arrow(corner, finish - corner - egui::vec2(0., side * 13.), stroke);
            }
        }
        painter.circle_filled(start, 12., ui.visuals().selection.bg_fill);
        painter.text(
            start,
            egui::Align2::CENTER_CENTER,
            n,
            egui::FontId::proportional(14.),
            ui.visuals().selection.stroke.color,
        );
    }
    ui.colored_label(
        ui.visuals().warn_fg_color,
        tr("wizard.mission.route_legend"),
    );
    for r in &spec.routes {
        if let Some(message) = &r.when {
            ui.monospace(format!("{} → {}   {message}", r.from, r.to));
        }
    }
}

pub(super) fn routes(
    ui: &mut egui::Ui,
    routes: &mut Vec<mission::Route>,
    from: usize,
    count: usize,
) {
    if from + 1 >= count {
        return;
    }
    let mut normal = routes
        .iter()
        .find(|r| r.from == from && r.when.is_none())
        .map_or(from + 1, |r| r.to);
    let original = normal;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("wizard.mission.route_default"));
        egui::ComboBox::from_id_salt("successor")
            .selected_text(normal.to_string())
            .show_ui(ui, |ui| {
                for n in from + 1..=count {
                    ui.selectable_value(&mut normal, n, n.to_string());
                }
            });
        if normal != original {
            routes.retain(|r| r.from != from || r.when.is_some());
            if normal != from + 1 {
                routes.push(mission::Route {
                    from,
                    to: normal,
                    when: None,
                });
            }
        }
        let mut branch = routes.iter().any(|r| r.from == from && r.when.is_some());
        if ui
            .checkbox(&mut branch, tr("wizard.mission.route_branch"))
            .changed()
        {
            routes.retain(|r| r.from != from || r.when.is_none());
            if branch {
                routes.push(mission::Route {
                    from,
                    to: if normal == from + 1 {
                        from + 2
                    } else {
                        from + 1
                    },
                    when: Some(String::new()),
                });
            }
        }
    });
    if let Some(r) = routes
        .iter_mut()
        .find(|r| r.from == from && r.when.is_some())
        && let Some(message) = r.when.as_mut()
    {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                tr("wizard.mission.route_message"),
            );
            ui.add(
                doctor_toolkit_mods::theme::line_edit(message)
                    .hint_text("alarm_triggered")
                    .desired_width(180.),
            );
            ui.label("→");
            egui::ComboBox::from_id_salt("branch")
                .selected_text(r.to.to_string())
                .show_ui(ui, |ui| {
                    for n in from + 1..=count {
                        if n != normal {
                            ui.selectable_value(&mut r.to, n, n.to_string());
                        }
                    }
                });
        });
    }
}
