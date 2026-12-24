//! New character: what he does and whom of the game he is made after; his
//! name and look with a preview; what his role needs; the place in a level
//! view. The description is a [`CharacterSpec`]; [`npc::create`] records it
//! as one operation and [`npc::check`] looks at the result.

use std::collections::BTreeMap;

use doctor_toolkit::game::{GameInstance, ResourceIndex};
use doctor_toolkit::hash::sdbm;
use doctor_toolkit::npc::{
    self, Appearance, Base, BaseKind, CharacterSpec, Checked, Created, Crew, Goods, Look, Mix,
    POSES, Place, Role, SPECIALTIES, Status, Text,
};
use doctor_toolkit::workspace::Workspace;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Color32, RichText};

use super::outfit::preview_width;
use super::{Start, Task, Tx};
use crate::app::BrowserApp;
use crate::character_view::CharacterView;
use crate::level_view::{LevelView, Spot};

const TYPE_PARTSDB: u32 = sdbm(b"partsdb");
/// Distance of the camera that looks at the chosen place, metres.
const SPOT_DISTANCE: f32 = 8.0;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum RoleKind {
    Passerby,
    Standing,
    Trader,
    Enemy,
    Crew,
}

impl RoleKind {
    pub const ALL: [Self; 5] = [
        Self::Passerby,
        Self::Standing,
        Self::Trader,
        Self::Enemy,
        Self::Crew,
    ];

    pub fn slug(self) -> &'static str {
        match self {
            Self::Passerby => "passerby",
            Self::Standing => "standing",
            Self::Trader => "trader",
            Self::Enemy => "enemy",
            Self::Crew => "crew",
        }
    }

    fn title(self) -> &'static str {
        tr(match self {
            Self::Passerby => "wizard.character.role.passerby",
            Self::Standing => "wizard.character.role.standing",
            Self::Trader => "wizard.character.role.trader",
            Self::Enemy => "wizard.character.role.enemy",
            Self::Crew => "wizard.character.role.crew",
        })
    }

    fn hint(self) -> &'static str {
        tr(match self {
            Self::Passerby => "wizard.character.role.passerby_hint",
            Self::Standing => "wizard.character.role.standing_hint",
            Self::Trader => "wizard.character.role.trader_hint",
            Self::Enemy => "wizard.character.role.enemy_hint",
            Self::Crew => "wizard.character.role.crew_hint",
        })
    }

    /// The characters of the game that suit the role best.
    fn kind(self) -> BaseKind {
        match self {
            Self::Passerby => BaseKind::Citizen,
            Self::Standing => BaseKind::Worker,
            Self::Trader => BaseKind::Merchant,
            Self::Enemy => BaseKind::Soldier,
            Self::Crew => BaseKind::Recruit,
        }
    }
}

/// When he appears.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum When {
    Loaded,
    Delay,
    Message,
}

/// The rows of a map of names, in the order they were added.
type Rows = Vec<(String, String)>;

pub(crate) struct Character {
    pub role: RoleKind,
    pub bases: Vec<Base>,
    pub filter: String,
    /// Show the characters of every kind, not only those of the role.
    pub every_kind: bool,
    pub base: Option<usize>,
    pub id: String,
    pub name: String,
    /// Name by language.
    pub names: Rows,
    pub biography: String,
    pub biographies: Rows,
    /// What the base wears, and why it cannot be shown.
    appearance: Option<Appearance>,
    pub item: Option<String>,
    /// Slot → variant, where it is not the base's.
    pub parts: BTreeMap<String, String>,
    pub materials: Rows,
    /// Names of a new mixed item: the item and its two sources.
    pub mix: Option<[String; 3]>,
    pub health: Option<f32>,
    pub weapon: Option<String>,
    pub dialogue: String,
    pub pose: Option<String>,
    pub goods: Vec<(String, u32)>,
    pub attack: bool,
    pub specialties: Vec<&'static str>,
    pub rank: i32,
    pub licence: u8,
    pub join_after: Option<f32>,
    /// A crew member may appear nowhere: he joins by a message.
    pub nowhere: bool,
    pub position: Option<[f32; 3]>,
    pub heading: f32,
    /// Stream whose objects put him into the world.
    pub stream: String,
    pub when: When,
    pub delay: f32,
    pub message: String,
    /// Id of the level view of the wizard (in `BrowserApp::levels`).
    pub level: u64,
    /// Zones to load in it (preset).
    zones: Vec<String>,
    /// The next click in the view gives the place.
    pointing: bool,
    /// The middle of the view was asked for while the collision is built.
    waiting: bool,
    note: Option<String>,
    preview: Option<CharacterView>,
    /// The look the preview shows.
    shown: Option<(String, Look)>,
    error: Option<String>,
    pub made: Option<Created>,
    pub checked: Option<Checked>,
}

fn text(text: &str, rows: &Rows) -> Option<Text> {
    let text = text.trim();
    (!text.is_empty()).then(|| Text {
        text: text.to_owned(),
        translations: rows
            .iter()
            .filter(|(_, t)| !t.trim().is_empty())
            .map(|(code, t)| (code.clone(), t.trim().to_owned()))
            .collect(),
    })
}

/// Runs `read` with the game, its index and the workspace as the editor has
/// it (one that is not saved when there is none).
fn reading<T>(
    app: &BrowserApp,
    read: impl FnOnce(&GameInstance, &ResourceIndex, &Workspace) -> doctor_toolkit::Result<T>,
) -> Result<T, String> {
    let game = app.game.clone().ok_or(tr("edits.no_game"))?;
    let index = app.index.clone().ok_or(tr("edits.no_game"))?;
    let result = match &app.workspace {
        Some(ws) => read(&game, &index, ws),
        None => read(&game, &index, &app.workspace_for_reading()?),
    };
    result.map_err(|e| e.to_string())
}

impl Character {
    pub fn new(app: &mut BrowserApp, _start: &Start) -> Self {
        let level = app.new_pane_id();
        let language = doctor_toolkit_mods::i18n::language();
        let (bases, error) = match reading(app, |g, i, ws| npc::bases(g, i, ws, language)) {
            Ok(bases) => (bases, None),
            Err(e) => (Vec::new(), Some(e)),
        };
        let languages = reading(app, |g, i, _| npc::languages(g, i)).unwrap_or_default();
        let rows: Rows = languages
            .into_iter()
            // The columns of notes for the translators.
            .filter(|c| c != "SS" && c != "LL")
            .map(|code| (code, String::new()))
            .collect();
        Self {
            role: RoleKind::Passerby,
            bases,
            filter: String::new(),
            every_kind: false,
            base: None,
            id: String::new(),
            name: String::new(),
            names: rows.clone(),
            biography: String::new(),
            biographies: rows,
            appearance: None,
            item: None,
            parts: BTreeMap::new(),
            materials: Vec::new(),
            mix: None,
            health: None,
            weapon: None,
            dialogue: String::new(),
            pose: None,
            goods: vec![("health_pack".to_owned(), 200)],
            attack: false,
            specialties: Vec::new(),
            rank: 3,
            licence: 1,
            join_after: None,
            nowhere: false,
            position: None,
            heading: 0.0,
            stream: String::new(),
            when: When::Loaded,
            delay: 5.0,
            message: String::new(),
            level,
            zones: Vec::new(),
            pointing: false,
            waiting: false,
            note: None,
            preview: None,
            shown: None,
            error,
            made: None,
            checked: None,
        }
    }

    /// `role=`, `base=`, `id=`, `name=`, `name-<code>=`, `item=`,
    /// `part=<slot>:<variant>`, `mix=<name>:<item>+<item>`, `health=`,
    /// `weapon=`, `dialogue=`, `pose=`, `goods=<item>:<price>+…`, `attack`,
    /// `specialties=a+b`, `biography=`, `at=<x>/<y>/<z>`, `heading=`,
    /// `stream=`, `delay=`, `message=`, `zones=a+b`, `nowhere`.
    pub fn preset(&mut self, key: &str, value: &str, app: &mut BrowserApp) {
        let number = || value.parse::<f32>().ok();
        match key {
            "role" => {
                if let Some(role) = RoleKind::ALL.into_iter().find(|r| r.slug() == value) {
                    self.role = role;
                }
            }
            "base" => {
                let found = self
                    .bases
                    .iter()
                    .position(|b| b.designer_name.eq_ignore_ascii_case(value));
                match found {
                    Some(k) => self.choose(k, app),
                    None => {
                        self.error = Some(trf("wizard.character.no_base", &[("name", &value)]));
                    }
                }
            }
            "id" => self.id = value.to_owned(),
            "name" => self.name = value.to_owned(),
            "item" => self.item = Some(value.to_owned()),
            "part" => {
                if let Some((slot, variant)) = value.split_once(':') {
                    self.parts.insert(slot.to_owned(), variant.to_owned());
                }
            }
            "mix" => {
                if let Some((name, items)) = value.split_once(':')
                    && let Some((a, b)) = items.split_once('+')
                {
                    self.mix = Some([name.to_owned(), a.to_owned(), b.to_owned()]);
                }
            }
            "health" => self.health = number(),
            "weapon" => self.weapon = Some(value.to_owned()),
            "dialogue" => self.dialogue = value.to_owned(),
            "pose" => self.pose = Some(value.to_owned()),
            "goods" => {
                self.goods = value
                    .split('+')
                    .filter_map(|g| {
                        let (item, price) = g.split_once(':')?;
                        Some((item.to_owned(), price.parse().ok()?))
                    })
                    .collect();
            }
            "attack" => self.attack = true,
            "specialties" => {
                self.specialties = SPECIALTIES
                    .iter()
                    .map(|(name, ..)| *name)
                    .filter(|n| value.split('+').any(|v| v == *n))
                    .collect();
            }
            "biography" => self.biography = value.to_owned(),
            "at" => {
                let p: Vec<f32> = value.split('/').filter_map(|v| v.parse().ok()).collect();
                self.position = <[f32; 3]>::try_from(p).ok();
            }
            "heading" => self.heading = number().unwrap_or(0.0),
            "stream" => self.stream = value.to_owned(),
            "delay" => {
                self.when = When::Delay;
                self.delay = number().unwrap_or(0.0);
            }
            "message" => {
                self.when = When::Message;
                self.message = value.to_owned();
            }
            "zones" => self.zones = value.split('+').map(str::to_owned).collect(),
            "nowhere" => self.nowhere = true,
            _ => {
                if let Some(code) = key.strip_prefix("name-")
                    && let Some((_, text)) = self.names.iter_mut().find(|(c, _)| c == code)
                {
                    *text = value.to_owned();
                }
            }
        }
    }

    /// Takes base `k`: what he wears is the start of the new look.
    pub fn choose(&mut self, k: usize, app: &BrowserApp) {
        self.base = Some(k);
        self.item = None;
        self.parts.clear();
        self.mix = None;
        self.preview = None;
        self.shown = None;
        let guid = self.bases[k].guid.to_string();
        match reading(app, |g, i, ws| npc::appearance_of(g, i, ws, &guid)) {
            Ok(a) => {
                self.appearance = Some(a);
                self.error = None;
            }
            Err(e) => {
                self.appearance = None;
                self.error = Some(e);
            }
        }
    }

    fn chosen(&self) -> Option<&Base> {
        self.bases.get(self.base?)
    }

    fn look(&self) -> Look {
        if let Some([name, first, second]) = &self.mix {
            return Look {
                mix: Some(Mix {
                    name: name.trim().to_owned(),
                    first: first.clone(),
                    second: second.clone(),
                }),
                ..Look::default()
            };
        }
        Look {
            item: self.item.clone(),
            parts: self.parts.clone(),
            materials: self
                .materials
                .iter()
                .filter(|(from, to)| !from.trim().is_empty() && !to.trim().is_empty())
                .map(|(from, to)| (from.trim().to_owned(), to.trim().to_owned()))
                .collect(),
            mix: None,
        }
    }

    /// The description the fields give; incomplete while they are.
    pub fn spec(&self) -> CharacterSpec {
        let role = match self.role {
            RoleKind::Passerby => Role::Passerby {},
            RoleKind::Standing => Role::Standing {
                pose: self.pose.clone(),
            },
            RoleKind::Trader => Role::Trader {
                pose: self.pose.clone(),
                goods: self
                    .goods
                    .iter()
                    .map(|(item, price)| Goods {
                        item: item.trim().to_owned(),
                        price: *price,
                    })
                    .collect(),
            },
            RoleKind::Enemy => Role::Enemy {
                attack: self.attack,
            },
            RoleKind::Crew => Role::Crew(Crew {
                specialties: self.specialties.iter().map(|s| (*s).to_owned()).collect(),
                rank: self.rank,
                licence: self.licence,
                biography: text(&self.biography, &self.biographies),
                join_after: self.join_after,
            }),
        };
        let nowhere = self.nowhere && self.role == RoleKind::Crew;
        let dialogue = self.dialogue.trim();
        CharacterSpec {
            id: self.id.trim().to_owned(),
            base: self
                .chosen()
                .map(|b| b.guid.to_string())
                .unwrap_or_default(),
            name: text(&self.name, &self.names),
            look: self.look(),
            role,
            place: self.position.filter(|_| !nowhere).map(|position| Place {
                stream: self.stream.clone(),
                group: None,
                position,
                heading: self.heading,
                delay: (self.when == When::Delay).then_some(self.delay),
                message: (self.when == When::Message).then(|| self.message.trim().to_owned()),
            }),
            health: self.health,
            weapon: self.weapon.clone(),
            dialogue: (!dialogue.is_empty()).then(|| dialogue.to_owned()),
        }
    }

    // -------------------------------------------------------- the steps

    fn base_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        self.preview_panel(ui, app);
        egui::CentralPanel::default().show(ui, |ui| {
            ui.label(tr("wizard.character.what"));
            ui.horizontal_wrapped(|ui| {
                for role in RoleKind::ALL {
                    ui.radio_value(&mut self.role, role, role.title())
                        .on_hover_text(role.hint());
                }
            });
            ui.label(RichText::new(self.role.hint()).weak());
            ui.separator();
            ui.label(tr("wizard.character.pick"));
            ui.horizontal(|ui| {
                ui.label(tr("wizard.filter"));
                ui.text_edit_singleline(&mut self.filter);
                // A crew member is made after a recruit only.
                ui.add_enabled(
                    self.role != RoleKind::Crew,
                    egui::Checkbox::new(&mut self.every_kind, tr("wizard.character.every_kind")),
                );
            });
            let filter = self.filter.to_lowercase();
            let every = self.every_kind && self.role != RoleKind::Crew;
            let mut chosen = None;
            egui::ScrollArea::vertical()
                .id_salt("character-bases")
                .auto_shrink(false)
                .show(ui, |ui| {
                    for (k, b) in self.bases.iter().enumerate() {
                        if !every && b.kind != self.role.kind() {
                            continue;
                        }
                        let label = format!(
                            "{}  ·  {}  ·  {}{}",
                            b.name.as_deref().unwrap_or("-"),
                            b.designer_name,
                            b.set,
                            b.item.as_ref().map_or(String::new(), |i| format!("/{i}"))
                        );
                        if !filter.is_empty() && !label.to_lowercase().contains(&filter) {
                            continue;
                        }
                        if ui.selectable_label(self.base == Some(k), label).clicked() {
                            chosen = Some(k);
                        }
                    }
                });
            if let Some(k) = chosen {
                self.choose(k, app);
            }
        });
    }

    fn look_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        self.preview_panel(ui, app);
        egui::CentralPanel::default().show(ui, |ui| {
            egui::ScrollArea::vertical()
                .id_salt("character-look")
                .auto_shrink(false)
                .show(ui, |ui| {
                    egui::Grid::new("character-name")
                        .num_columns(2)
                        .show(ui, |ui| {
                            ui.label(tr("wizard.character.id"));
                            ui.text_edit_singleline(&mut self.id)
                                .on_hover_text(tr("wizard.character.id_hint"));
                            ui.end_row();
                            ui.label(tr("wizard.character.name"));
                            ui.text_edit_singleline(&mut self.name)
                                .on_hover_text(tr("wizard.character.name_hint"));
                            ui.end_row();
                        });
                    languages_ui(ui, "character-names", &mut self.names);
                    ui.separator();
                    self.clothes_ui(ui);
                });
        });
    }

    fn clothes_ui(&mut self, ui: &mut egui::Ui) {
        let Some(a) = &self.appearance else {
            ui.label(RichText::new(tr("wizard.character.no_look")).weak());
            return;
        };
        let items: Vec<String> = a.items().into_iter().map(str::to_owned).collect();
        let combo = |ui: &mut egui::Ui, id: &str, value: &mut String| {
            egui::ComboBox::from_id_salt(id)
                .selected_text(value.as_str())
                .show_ui(ui, |ui| {
                    for i in &items {
                        ui.selectable_value(value, i.clone(), i);
                    }
                });
        };
        let mut mixed = self.mix.is_some();
        if items.len() > 1
            && ui
                .checkbox(&mut mixed, tr("wizard.character.mix"))
                .on_hover_text(tr("wizard.character.mix_hint"))
                .changed()
        {
            self.mix = mixed.then(|| [self.id.clone(), items[0].clone(), items[1].clone()]);
        }
        if let Some([name, first, second]) = &mut self.mix {
            ui.horizontal(|ui| {
                ui.label(tr("wizard.character.mix_name"));
                ui.add(egui::TextEdit::singleline(name).desired_width(120.0));
                combo(ui, "mix-first", first);
                ui.label("+");
                combo(ui, "mix-second", second);
            });
            return;
        }
        if !items.is_empty() {
            let worn = a.item.clone().unwrap_or_default();
            let mut item = self.item.clone().unwrap_or_else(|| worn.clone());
            ui.horizontal(|ui| {
                ui.label(tr("wizard.character.item"));
                combo(ui, "item", &mut item);
            });
            self.item = (item != worn).then_some(item);
        }
        if self.role == RoleKind::Crew {
            ui.label(RichText::new(tr("wizard.character.crew_clothes")).weak());
        } else {
            ui.label(tr("wizard.character.parts"));
            egui::Grid::new("character-parts")
                .num_columns(2)
                .show(ui, |ui| {
                    for (k, worn) in a.worn() {
                        let slot = &a.db.slots[k];
                        let usual = worn.join(", ");
                        let mut variant = self.parts.get(slot).cloned();
                        ui.label(slot);
                        egui::ComboBox::from_id_salt(("part", k))
                            .width(280.0)
                            .selected_text(variant.as_deref().unwrap_or(&usual))
                            .show_ui(ui, |ui| {
                                let base = trf("wizard.character.part_base", &[("part", &usual)]);
                                ui.selectable_value(&mut variant, None, base);
                                for name in a.variants(k) {
                                    ui.selectable_value(&mut variant, Some(name.to_owned()), name);
                                }
                            });
                        ui.end_row();
                        match variant {
                            Some(v) => self.parts.insert(slot.clone(), v),
                            None => self.parts.remove(slot),
                        };
                    }
                });
        }
        egui::CollapsingHeader::new(tr("wizard.character.materials"))
            .id_salt("character-materials")
            .show(ui, |ui| {
                ui.label(RichText::new(tr("wizard.character.materials_hint")).weak());
                let mut removed = None;
                for (k, (from, to)) in self.materials.iter_mut().enumerate() {
                    ui.horizontal(|ui| {
                        ui.add(egui::TextEdit::singleline(from).desired_width(170.0));
                        ui.label("→");
                        ui.add(egui::TextEdit::singleline(to).desired_width(170.0));
                        if ui.small_button("×").clicked() {
                            removed = Some(k);
                        }
                    });
                }
                if let Some(k) = removed {
                    self.materials.remove(k);
                }
                if ui.button(tr("wizard.character.add_row")).clicked() {
                    self.materials.push(Default::default());
                }
            });
    }

    /// The picture of the character on the right.
    fn preview_panel(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        egui::Panel::right("character-preview")
            .resizable(true)
            .default_size(420.0)
            .show(ui, |ui| {
                self.update_preview(app);
                if let Some(error) = &self.error {
                    ui.colored_label(Color32::YELLOW, error);
                }
                match &mut self.preview {
                    Some(view) => {
                        let room = ui.available_size();
                        let width = preview_width(room).min(room.x);
                        view.picture(ui, egui::vec2(width, (room.y - 24.0).max(200.0)));
                    }
                    None => {
                        ui.label(RichText::new(tr("wizard.character.no_preview")).weak());
                    }
                }
            });
    }

    /// Assembles the character anew when the look changed.
    pub fn update_preview(&mut self, app: &BrowserApp) {
        let (Some(a), Some(base)) = (&self.appearance, self.chosen()) else {
            return;
        };
        let mut spec = self.spec();
        if spec.id.is_empty() {
            "preview".clone_into(&mut spec.id);
        }
        let shown = (base.designer_name.clone(), spec.look.clone());
        if self.shown.as_ref() == Some(&shown) {
            return;
        }
        self.shown = Some(shown);
        let dressed = match a.with(&spec) {
            Ok(dressed) => {
                self.error = None;
                dressed
            }
            // The old picture stays; the text says what is wrong.
            Err(e) => {
                self.error = Some(e.to_string());
                return;
            }
        };
        let selection = dressed.selection();
        if self.preview.is_none()
            && let Some(game) = &app.game
            && let Ok(bytes) = dressed.db.encode()
        {
            self.preview = CharacterView::load(
                game,
                dressed.location.0,
                TYPE_PARTSDB,
                &bytes,
                app.gpu.as_ref(),
                app.workspace_dir().as_deref(),
            );
        }
        if let Some(view) = &mut self.preview {
            view.wear(dressed.db, dressed.set, selection);
        }
    }

    fn role_step(&mut self, ui: &mut egui::Ui) {
        let base = self.chosen().cloned();
        ui.label(RichText::new(self.role.title()).strong());
        ui.label(RichText::new(self.role.hint()).weak());
        ui.separator();
        egui::ScrollArea::vertical()
            .id_salt("character-role")
            .auto_shrink(false)
            .show(ui, |ui| {
                ui.horizontal(|ui| {
                    let usual = base.as_ref().map_or(100.0, |b| b.health);
                    let mut own = self.health.is_some();
                    if ui
                        .checkbox(&mut own, tr("wizard.character.health"))
                        .changed()
                    {
                        self.health = own.then_some(usual);
                    }
                    match &mut self.health {
                        Some(health) => {
                            ui.add(egui::DragValue::new(health).range(1.0..=1.0e6).speed(10.0));
                        }
                        None => {
                            ui.label(
                                RichText::new(trf(
                                    "wizard.character.health_base",
                                    &[("health", &usual)],
                                ))
                                .weak(),
                            );
                        }
                    }
                });
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.character.weapon"));
                    let usual = tr("wizard.character.as_base");
                    egui::ComboBox::from_id_salt("character-weapon")
                        .selected_text(self.weapon.as_deref().unwrap_or(usual))
                        .show_ui(ui, |ui| {
                            ui.selectable_value(&mut self.weapon, None, usual);
                            for w in npc::weapons() {
                                ui.selectable_value(&mut self.weapon, Some(w.to_owned()), w);
                            }
                        });
                });
                if matches!(self.role, RoleKind::Standing | RoleKind::Trader) {
                    ui.horizontal(|ui| {
                        ui.label(tr("wizard.character.pose"));
                        let mut pose = self.pose.clone().unwrap_or_else(|| POSES[0].to_owned());
                        egui::ComboBox::from_id_salt("character-pose")
                            .selected_text(pose.as_str())
                            .show_ui(ui, |ui| {
                                for p in POSES {
                                    ui.selectable_value(&mut pose, p.to_owned(), p);
                                }
                            });
                        self.pose = Some(pose);
                    });
                }
                match self.role {
                    RoleKind::Enemy => {
                        ui.checkbox(&mut self.attack, tr("wizard.character.attack"))
                            .on_hover_text(tr("wizard.character.attack_hint"));
                    }
                    RoleKind::Trader => self.goods_ui(ui),
                    RoleKind::Crew => self.crew_ui(ui),
                    _ => {}
                }
                ui.horizontal(|ui| {
                    ui.label(tr("wizard.character.dialogue"));
                    ui.add(
                        egui::TextEdit::singleline(&mut self.dialogue)
                            .hint_text("gf2/globalfolder/dlg/…")
                            .desired_width(360.0),
                    )
                    .on_hover_text(tr("wizard.character.dialogue_hint"));
                });
            });
    }

    fn goods_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("wizard.character.goods"));
        let mut removed = None;
        for (k, (item, price)) in self.goods.iter_mut().enumerate() {
            ui.horizontal(|ui| {
                egui::ComboBox::from_id_salt(("goods", k))
                    .width(260.0)
                    .selected_text(item.as_str())
                    .show_ui(ui, |ui| {
                        for name in ["health_pack"].into_iter().chain(npc::weapons()) {
                            ui.selectable_value(item, name.to_owned(), name);
                        }
                    });
                ui.add(egui::DragValue::new(price).range(0..=1_000_000).prefix("$"));
                if ui.small_button("×").clicked() {
                    removed = Some(k);
                }
            });
        }
        if let Some(k) = removed {
            self.goods.remove(k);
        }
        if self.goods.len() < 3 && ui.button(tr("wizard.character.add_row")).clicked() {
            self.goods.push(("health_pack".to_owned(), 200));
        }
        ui.label(RichText::new(tr("wizard.character.goods_hint")).weak());
    }

    fn crew_ui(&mut self, ui: &mut egui::Ui) {
        ui.label(tr("wizard.character.specialties"));
        ui.horizontal_wrapped(|ui| {
            for (name, ..) in SPECIALTIES {
                let mut on = self.specialties.contains(&name);
                if ui.checkbox(&mut on, name).changed() {
                    self.specialties.retain(|s| *s != name);
                    if on {
                        self.specialties.push(name);
                    }
                }
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("wizard.character.rank"));
            for (rank, key) in [
                (3, "wizard.character.rank_soldier"),
                (4, "wizard.character.rank_capo"),
                (5, "wizard.character.rank_underboss"),
            ] {
                ui.radio_value(&mut self.rank, rank, tr(key));
            }
        });
        ui.horizontal(|ui| {
            ui.label(tr("wizard.character.licence"));
            ui.add(egui::Slider::new(&mut self.licence, 1..=3));
        });
        ui.label(tr("wizard.character.biography"));
        ui.add(
            egui::TextEdit::multiline(&mut self.biography)
                .desired_rows(3)
                .desired_width(520.0),
        );
        languages_ui(ui, "character-biographies", &mut self.biographies);
        ui.horizontal(|ui| {
            let mut own = self.join_after.is_some();
            if ui
                .checkbox(&mut own, tr("wizard.character.join_after"))
                .on_hover_text(tr("wizard.character.join_after_hint"))
                .changed()
            {
                self.join_after = own.then_some(10.0);
            }
            if let Some(seconds) = &mut self.join_after {
                ui.add(egui::DragValue::new(seconds).range(0.0..=3600.0));
            }
        });
        ui.checkbox(&mut self.nowhere, tr("wizard.character.nowhere"))
            .on_hover_text(tr("wizard.character.nowhere_hint"));
    }

    fn place_step(&mut self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        if self.nowhere && self.role == RoleKind::Crew {
            ui.label(trf(
                "wizard.character.joins_by",
                &[("message", &format!("{}_join", self.id.trim()))],
            ));
            return;
        }
        self.prepare_level(app, ui.ctx());
        ui.label(RichText::new(tr("wizard.character.place_how")).weak());
        let mut look = false;
        ui.horizontal_wrapped(|ui| {
            ui.toggle_value(&mut self.pointing, tr("wizard.character.point"))
                .on_hover_text(tr("wizard.character.point_hint"));
            self.waiting |= ui.button(tr("wizard.character.middle")).clicked();
            let mut position = self.position.unwrap_or_default();
            let mut changed = false;
            for (axis, value) in ["x ", "y ", "z "].into_iter().zip(&mut position) {
                changed |= ui
                    .add(egui::DragValue::new(value).prefix(axis).speed(0.05))
                    .changed();
            }
            if changed {
                self.set_position(position, app);
            }
            ui.label(tr("wizard.character.heading"));
            ui.add(
                egui::DragValue::new(&mut self.heading)
                    .range(-360.0..=360.0)
                    .suffix("°"),
            );
            look = ui
                .add_enabled(
                    self.position.is_some(),
                    egui::Button::new(tr("wizard.character.show_place")),
                )
                .clicked();
        });
        ui.horizontal_wrapped(|ui| {
            self.stream_ui(ui, app);
            ui.separator();
            ui.label(tr("wizard.character.when"));
            for (when, key) in [
                (When::Loaded, "wizard.character.when_loaded"),
                (When::Delay, "wizard.character.when_delay"),
                (When::Message, "wizard.character.when_message"),
            ] {
                ui.radio_value(&mut self.when, when, tr(key));
            }
            match self.when {
                When::Loaded => {}
                When::Delay => {
                    ui.add(egui::DragValue::new(&mut self.delay).range(0.0..=3600.0));
                }
                When::Message => {
                    ui.add(egui::TextEdit::singleline(&mut self.message).desired_width(200.0));
                }
            }
        });
        if let Some(note) = &self.note {
            ui.colored_label(Color32::YELLOW, note);
        }
        if look && let (Some(at), Some(level)) = (self.position, app.levels.get_mut(&self.level)) {
            level.look_at_spot(at, SPOT_DISTANCE);
        }
        app.level_with_panels(ui, self.level);
        self.point(ui, app);
    }

    /// The stream whose objects put him into the world.
    fn stream_ui(&mut self, ui: &mut egui::Ui, app: &BrowserApp) {
        ui.label(tr("wizard.character.stream"));
        let streams = self.streams(app);
        egui::ComboBox::from_id_salt("character-stream")
            .width(260.0)
            .selected_text(self.stream.as_str())
            .show_ui(ui, |ui| {
                for name in streams {
                    ui.selectable_value(&mut self.stream, name.clone(), name);
                }
            })
            .response
            .on_hover_text(tr("wizard.character.stream_hint"));
    }

    /// The loaded zones with objects, and the streams above them.
    pub fn streams(&self, app: &BrowserApp) -> Vec<String> {
        let (Some(game), Some(level)) = (&app.game, app.levels.get(&self.level)) else {
            return Vec::new();
        };
        let mut out: Vec<String> = Vec::new();
        for s in level.streams_with_objects() {
            let name = game.streams()[s].stream_name();
            let mut above = name.as_str();
            while let Some((up, _)) = above.rsplit_once('/') {
                above = up;
                if game.find_stream(above).is_some() && !out.iter().any(|o| o == above) {
                    out.push(above.to_owned());
                }
            }
            if !out.contains(&name) {
                out.push(name);
            }
        }
        out.sort();
        out
    }

    /// Puts him at `at`; the zone is that of the nearest object unless one
    /// was chosen among those loaded.
    pub fn set_position(&mut self, at: [f32; 3], app: &BrowserApp) {
        self.position = Some(at);
        if self.stream.is_empty()
            && let (Some(game), Some(level)) = (&app.game, app.levels.get(&self.level))
            && let Some(s) = level.zone_near(at)
        {
            self.stream = game.streams()[s].stream_name();
        }
    }

    /// Takes the place pointed at and draws the mark over the view.
    fn point(&mut self, ui: &egui::Ui, app: &mut BrowserApp) {
        let Some(level) = app.levels.get_mut(&self.level) else {
            return;
        };
        let click = ui
            .input(|i| {
                i.pointer
                    .primary_clicked()
                    .then(|| i.pointer.interact_pos())
            })
            .flatten()
            .filter(|&p| self.pointing && level.in_view(p));
        if click.is_some() || self.waiting {
            match level.ground_at(click) {
                Spot::Ground(at) => {
                    self.waiting = false;
                    self.pointing = false;
                    self.note = None;
                    self.set_position(at, app);
                }
                Spot::Nothing => {
                    self.waiting = false;
                    self.note = Some(tr("wizard.character.no_ground").to_owned());
                }
                Spot::Building => {
                    self.note = Some(tr("wizard.character.building").to_owned());
                    ui.ctx().request_repaint();
                }
            }
        }
        if let (Some(at), Some(level)) = (self.position, app.levels.get(&self.level)) {
            level.draw_spot(ui, at, self.heading, self.name.trim());
        }
    }

    fn prepare_level(&mut self, app: &mut BrowserApp, ctx: &egui::Context) {
        if app.levels.contains_key(&self.level) {
            return;
        }
        let mut level = LevelView::new(app.gpu.clone(), ctx);
        level.forget_preset();
        if !self.zones.is_empty() {
            level.load_on_open(std::mem::take(&mut self.zones));
        }
        if let (Some(game), Some(index)) = (&app.game, &app.index) {
            level.open_game(game.clone(), index.clone());
        }
        app.levels.insert(self.level, level);
    }

    /// After the record: what was made, how he is tied to a conversation or
    /// a mission, and what the check says.
    pub fn done_ui(&mut self, ui: &mut egui::Ui) {
        let Some(made) = &self.made else { return };
        ui.label(trf(
            "wizard.character.made",
            &[("name", &made.designer_name)],
        ));
        let a = &made.anchors;
        egui::Grid::new("character-anchors")
            .num_columns(2)
            .show(ui, |ui| {
                for (key, value) in [
                    ("wizard.character.anchor_sim", Some(&a.sim_npc)),
                    ("wizard.character.anchor_appear", a.appear.as_ref()),
                    ("wizard.character.anchor_appeared", a.appeared.as_ref()),
                    ("wizard.character.anchor_died", a.died.as_ref()),
                    ("wizard.character.anchor_join", a.join.as_ref()),
                ]
                .into_iter()
                .chain(
                    a.outcomes
                        .iter()
                        .map(|o| ("wizard.character.anchor_outcome", Some(o))),
                ) {
                    if let Some(value) = value {
                        ui.label(tr(key));
                        ui.add(egui::Label::new(RichText::new(value).monospace()).selectable(true));
                        ui.end_row();
                    }
                }
            });
        ui.label(RichText::new(tr("wizard.character.anchors_hint")).weak());
        for note in &made.notes {
            ui.label(format!("• {note}"));
        }
        if let Some(error) = &self.error {
            ui.colored_label(Color32::YELLOW, error);
        }
        let Some(checked) = &self.checked else { return };
        ui.add_space(8.0);
        ui.label(RichText::new(tr("wizard.character.check")).strong());
        for item in &checked.items {
            let line = format!("{}: {}", item.what, item.text);
            match item.status {
                Status::Ok => ui.label(format!("✔ {line}")),
                Status::Problem => {
                    ui.colored_label(Color32::from_rgb(230, 90, 80), format!("✖ {line}"))
                }
                Status::NotChecked => ui.label(RichText::new(format!("? {line}")).weak()),
            };
        }
    }
}

/// One line per language, folded.
fn languages_ui(ui: &mut egui::Ui, id: &str, rows: &mut Rows) {
    egui::CollapsingHeader::new(tr("wizard.character.languages"))
        .id_salt(id)
        .show(ui, |ui| {
            egui::Grid::new((id, "grid")).num_columns(2).show(ui, |ui| {
                for (code, text) in rows {
                    ui.label(code.as_str());
                    ui.add(egui::TextEdit::singleline(text).desired_width(420.0));
                    ui.end_row();
                }
            });
        });
}

impl Task for Character {
    fn steps(&self) -> &'static [&'static str] {
        &[
            "wizard.character.step.base",
            "wizard.character.step.look",
            "wizard.character.step.role",
            "wizard.character.step.place",
        ]
    }

    fn ui(&mut self, step: usize, ui: &mut egui::Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        match step {
            0 => self.base_step(ui, app),
            1 => self.look_step(ui, app),
            2 => self.role_step(ui),
            _ => self.place_step(ui, app),
        }
    }

    fn check(&self, step: usize, _app: &BrowserApp) -> Result<(), String> {
        match step {
            0 => {
                let base = self.chosen().ok_or_else(|| {
                    self.error
                        .clone()
                        .unwrap_or_else(|| tr("wizard.character.need_base").to_owned())
                })?;
                if self.role == RoleKind::Crew && base.kind != BaseKind::Recruit {
                    return Err(tr("wizard.character.need_recruit").to_owned());
                }
                Ok(())
            }
            1 => {
                // The rest of the description is not there yet.
                let mut spec = self.spec();
                spec.role = Role::Passerby {};
                spec.place = Some(Place {
                    stream: String::new(),
                    group: None,
                    position: [0.0; 3],
                    heading: 0.0,
                    delay: None,
                    message: None,
                });
                spec.validate().map_err(|e| e.to_string())?;
                match (&self.appearance, &self.error) {
                    (Some(_), Some(error)) => Err(error.clone()),
                    _ => Ok(()),
                }
            }
            2 => {
                let mut spec = self.spec();
                spec.place = Some(Place {
                    stream: String::new(),
                    group: None,
                    position: [0.0; 3],
                    heading: 0.0,
                    delay: None,
                    message: None,
                });
                spec.validate().map_err(|e| e.to_string())
            }
            _ => {
                let nowhere = self.nowhere && self.role == RoleKind::Crew;
                if !nowhere && self.position.is_none() {
                    return Err(tr("wizard.character.need_place").to_owned());
                }
                if !nowhere && self.stream.is_empty() {
                    return Err(tr("wizard.character.need_stream").to_owned());
                }
                self.spec().validate().map_err(|e| e.to_string())
            }
        }
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        let spec = self.spec();
        let base = self.chosen();
        let as_base = || tr("wizard.character.as_base").to_owned();
        let mut out = vec![
            trf(
                "wizard.character.summary.who",
                &[
                    ("id", &spec.id),
                    ("role", &self.role.title()),
                    ("base", &base.map_or("", |b| b.designer_name.as_str())),
                ],
            ),
            trf(
                "wizard.character.summary.name",
                &[(
                    "name",
                    &spec.name.as_ref().map_or_else(as_base, |n| n.text.clone()),
                )],
            ),
        ];
        for (code, t) in spec.name.iter().flat_map(|n| &n.translations) {
            out.push(format!("{code}: {t}"));
        }
        let mut look: Vec<String> = Vec::new();
        look.extend(spec.look.item.clone());
        look.extend(
            spec.look
                .mix
                .as_ref()
                .map(|m| format!("{} = {} + {}", m.name, m.first, m.second)),
        );
        look.extend(spec.look.parts.iter().map(|(s, v)| format!("{s}: {v}")));
        look.extend(
            spec.look
                .materials
                .iter()
                .map(|(a, b)| format!("{a} → {b}")),
        );
        let look = if look.is_empty() {
            as_base()
        } else {
            look.join(", ")
        };
        out.push(trf("wizard.character.summary.look", &[("look", &look)]));
        out.push(trf(
            "wizard.character.summary.strength",
            &[
                (
                    "health",
                    &spec.health.or(base.map(|b| b.health)).unwrap_or_default(),
                ),
                ("weapon", &spec.weapon.clone().unwrap_or_else(as_base)),
            ],
        ));
        if let Role::Trader { goods, .. } = &spec.role {
            let goods: Vec<String> = goods
                .iter()
                .map(|g| format!("{} ${}", g.item, g.price))
                .collect();
            out.push(trf(
                "wizard.character.summary.goods",
                &[("goods", &goods.join(", "))],
            ));
        }
        if let Some(crew) = spec.crew() {
            out.push(trf(
                "wizard.character.summary.crew",
                &[("specialties", &crew.specialties.join(", "))],
            ));
        }
        match &spec.place {
            Some(p) => {
                let [x, y, z] = p.position.map(|c| format!("{c:.2}"));
                out.push(trf(
                    "wizard.character.summary.place",
                    &[("x", &x), ("y", &y), ("z", &z), ("stream", &p.stream)],
                ));
                if let Some(message) = &p.message {
                    out.push(trf(
                        "wizard.character.summary.message",
                        &[("message", message)],
                    ));
                }
            }
            None => out.push(trf(
                "wizard.character.joins_by",
                &[("message", &format!("{}_join", spec.id))],
            )),
        }
        out
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        let spec = self.spec();
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        let index = app.index.clone().ok_or(tr("edits.no_game"))?;
        let taken: std::collections::HashSet<_> =
            app.levels.values().flat_map(|l| l.guids()).collect();
        let ws = app.workspace_mut()?;
        let made = npc::create(&game, &index, ws, &spec, &|g| taken.contains(g))
            .map_err(|e| e.to_string())?;
        match npc::check(&game, &index, ws, &made.designer_name, &[]) {
            Ok(checked) => self.checked = Some(checked),
            Err(e) => self.error = Some(e.to_string()),
        }
        let label = trf(
            "wizard.character.label",
            &[("name", &made.designer_name), ("role", &self.role.title())],
        );
        self.made = Some(made);
        Ok(label)
    }
}
