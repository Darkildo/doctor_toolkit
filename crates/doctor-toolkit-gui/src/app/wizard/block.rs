//! A block is previewed from its portable recipe. The wizard never edits
//! streams before the user accepts the summary.
mod city;
mod house;
mod life;
mod variants;
mod view;

use std::path::Path;

use doctor_toolkit::level::{
    TYPE_SIMGROUP,
    block::{self, BlockPlan, BlockSpec, Facing, Lot, Style},
    block_apply,
    new_district::{Piece, Surface},
};
use doctor_toolkit::mission::rescue::{CrewHint, Hint};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{DragValue, Ui};

use super::{Start, Task, Tx, district::NewDistrict, venue::CITIES};
use crate::app::{
    BrowserApp, Level,
    tasks::{Ended, Later, Touches},
};
use doctor_toolkit::{
    game::{GameInstance, ResourceIndex},
    workspace::Workspace,
};

pub(crate) struct NewBlock {
    spec: BlockSpec,
    city: Option<city::Draft>,
    /// The block an opened file took the place of: its plan, stream and
    /// whether it makes land.
    replaced: Option<(BlockSpec, String, bool)>,
    multiple: bool,
    seed: String,
    site: NewDistrict,
    joins: super::connections::Picker,
    new_land: bool,
    stream: String,
    selected: Option<u32>,
    perspective: bool,
    hour: u8,
    variants: variants::Variants,
    preview: Option<view::Preview>,
    error: Option<String>,
    notes: Vec<String>,
    pending: Option<Later<Vec<String>>>,
}

/// Everything needed to build the exact preview the user confirmed.
enum Draft {
    Block(Box<BlockPlan>),
    City(
        doctor_toolkit::level::city::Project,
        Option<Box<doctor_toolkit::level::city::campaign::Campaign>>,
    ),
}
struct Placement {
    plan: Draft,
    index: std::sync::Arc<ResourceIndex>,
    stream: Option<String>,
}

fn rescue_hint_key(hint: Hint<'_>) -> &'static str {
    match hint {
        Hint::Crew(CrewHint::MissingBiography) => "wizard.campaign.no_bio",
        Hint::Crew(CrewHint::FreeSlot { .. }) => "wizard.campaign.soldier_slot",
        Hint::Crew(CrewHint::DefaultPortrait) => "wizard.campaign.default_portrait",
        Hint::Crew(CrewHint::SharedPortrait { .. }) => "wizard.campaign.shared_portrait",
        Hint::Escort => "wizard.campaign.escort",
        Hint::ExitAlone => "wizard.campaign.solo",
        Hint::UnlockDoor => "wizard.campaign.unlock",
    }
}

impl Placement {
    fn record(
        self,
        game: &GameInstance,
        ws: &mut Workspace,
    ) -> doctor_toolkit::Result<Vec<String>> {
        let plan = match self.plan {
            Draft::City(project, Some(recipe)) => {
                let report =
                    recipe.install_with_hints(&project, game, &self.index, ws, false, |hint| {
                        tr(rescue_hint_key(hint)).to_owned()
                    })?;
                let mut notes = vec![trf(
                    "wizard.campaign.done",
                    &[
                        ("sites", &report.businesses.len()),
                        ("shelters", &report.shelters.len()),
                        ("jobs", &report.missions.len()),
                    ],
                )];
                notes.extend(report.notes);
                return Ok(notes);
            }
            Draft::City(project, None) => {
                let made = project.create(game, &self.index, ws)?;
                let mut notes = vec![trf(
                    "wizard.city.done",
                    &[
                        ("resources", &made.total.count),
                        ("kib", &made.total.uncompressed_bytes.div_ceil(1024)),
                    ],
                )];
                for d in made.districts {
                    notes.push(d.stream);
                    notes.extend(d.notes);
                }
                return Ok(notes);
            }
            Draft::Block(plan) => plan,
        };
        if let Some(stream) = self.stream {
            block_apply::apply(game, &self.index, ws, &plan, &stream)?;
            return Ok(vec![stream]);
        }
        let district = block_apply::create(game, &self.index, ws, &plan)?;
        let mut notes = vec![district.stream];
        notes.extend(district.notes);
        Ok(notes)
    }
}

fn save(spec: &BlockSpec, path: &Path) -> Result<(), String> {
    block::generate(spec).map_err(|e| e.to_string())?;
    let bytes = serde_json::to_vec_pretty(spec).map_err(|e| e.to_string())?;
    doctor_toolkit::atomic::write(path, &bytes).map_err(|e| e.to_string())
}

/// Keep hand-edited lots relative to the site when moving a template.
fn relocate(spec: &mut BlockSpec, min: [f32; 2], height: f32) {
    for pin in &mut spec.pins {
        pin.position[0] += min[0] - spec.min[0];
        pin.position[1] = height;
        pin.position[2] += min[1] - spec.min[1];
    }
    spec.height = height;
    spec.min = min;
}

impl NewBlock {
    pub fn new(app: &mut BrowserApp, start: &Start) -> Self {
        let spec = BlockSpec::default();
        Self {
            city: None,
            multiple: false,
            replaced: None,
            seed: spec.seed.to_string(),
            spec,
            site: NewDistrict::new(app, start),
            joins: Default::default(),
            new_land: true,
            stream: String::new(),
            selected: None,
            perspective: false,
            hour: 12,
            variants: Default::default(),
            preview: None,
            error: None,
            notes: Vec::new(),
            pending: None,
        }
    }

    pub(super) fn brooklyn(&mut self) -> Result<(), String> {
        self.city = Some(city::Draft::brooklyn()?);
        self.multiple = true;
        self.error = None;
        Ok(())
    }

    fn open(&mut self, path: &Path) {
        match block::load(path) {
            Ok(plan) => {
                self.replaced = Some((self.spec.clone(), self.stream.clone(), self.new_land));
                self.stream.clear();
                self.new_land = true;
                self.take(plan.spec);
            }
            Err(e) => self.error = Some(format!("{} — {e}", path.display())),
        }
    }

    /// The block of before the file, and that of the file again.
    fn swap_replaced(&mut self) {
        if let Some((spec, stream, new_land)) = self.replaced.take() {
            self.replaced = Some((self.spec.clone(), self.stream.clone(), self.new_land));
            self.stream = stream;
            self.new_land = new_land;
            self.take(spec);
        }
    }

    fn take(&mut self, spec: BlockSpec) {
        self.seed = spec.seed.to_string();
        self.spec = spec;
        self.joins = Default::default();
        self.selected = None;
        self.variants = Default::default();
        self.preview = None;
        self.site.frame_site();
        self.error = None;
    }

    pub fn preset(&mut self, key: &str, value: &str) {
        match key {
            "city" => match city::Draft::load(Path::new(value)) {
                Ok(city) => {
                    self.city = Some(city);
                    self.multiple = true;
                    self.error = None;
                }
                Err(e) => self.error = Some(e),
            },
            "brooklyn" => self.error = self.brooklyn().err(),
            "campaign" => {
                if let Some(city) = &mut self.city {
                    self.error = city.load_recipe(Path::new(value)).err();
                }
            }
            "plan" => {
                self.multiple = false;
                self.open(Path::new(value))
            }
            "id" => self.spec.id = value.to_owned(),
            "seed" => self.set_seed(value.to_owned()),
            "stream" => {
                self.new_land = false;
                self.stream = value.to_owned();
            }
            "3d" => self.perspective = true,
            _ => {}
        }
    }

    fn set_seed(&mut self, value: String) {
        self.seed = value;
        if let Ok(seed) = self.seed.parse() {
            self.spec.seed = seed;
        }
    }

    fn site_ui(&mut self, ui: &mut Ui, app: &BrowserApp) {
        let geometry = |s: &BlockSpec| (s.level.clone(), s.min, s.size, s.height);
        let before = geometry(&self.spec);
        let links = self.spec.connect.clone();
        ui.horizontal_wrapped(|ui| {
            for (city, name) in CITIES {
                if ui.radio(self.spec.level == city, tr(name)).clicked() && self.spec.level != city
                {
                    self.spec.level = city.to_owned();
                    self.stream.clear();
                }
            }
            ui.separator();
            ui.label(tr("wizard.district.id"))
                .on_hover_text(tr("wizard.district.id_hint"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.spec.id).desired_width(135.));
            if ui.button(tr("house.load")).clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .pick_file()
            {
                self.open(&path);
            }
            if self.replaced.is_some()
                && ui
                    .button(tr("wizard.replaced"))
                    .on_hover_text(tr("wizard.replaced_hint"))
                    .clicked()
            {
                self.swap_replaced();
            }
        });
        ui.horizontal_wrapped(|ui| {
            ui.radio_value(&mut self.new_land, true, tr("wizard.block.land"));
            ui.radio_value(&mut self.new_land, false, tr("wizard.block.existing"));
        });
        if self.new_land {
            ui.small(tr("wizard.block.land_hint"));
        } else {
            ui.small(tr("wizard.block.existing_hint"));
            self.stream_ui(ui, app);
            if self.spec.population.is_some()
                && ui.button(tr("wizard.block.no_population")).clicked()
            {
                self.spec.population = None;
            }
        }
        if !self.spec.pins.is_empty() && ui.button(tr("wizard.block.unpin")).clicked() {
            self.spec.pins.clear();
            self.error = None;
        }
        let spec = &mut self.spec;
        let mut min = spec.min;
        let mut height = spec.height;
        ui.horizontal_wrapped(|ui| {
            for (label, v) in ["X min ", "Z min "].into_iter().zip(&mut min) {
                ui.add(
                    DragValue::new(v)
                        .prefix(label)
                        .speed(0.5)
                        .range(-10_000.0..=10_000.0),
                );
            }
            ui.add(
                DragValue::new(&mut height)
                    .prefix("Y ")
                    .speed(0.1)
                    .range(-500.0..=500.0),
            );
            for (key, v) in ["house.width", "house.depth"]
                .into_iter()
                .zip(&mut spec.size)
            {
                ui.label(tr(key));
                ui.add(DragValue::new(v).range(64.0..=300.0));
            }
        });
        relocate(spec, min, height);
        let piece = Piece {
            min,
            max: [min[0] + spec.size[0], min[1] + spec.size[1]],
            height,
            slope: None,
            bottom: None,
            surface: Surface::Paving,
        };
        let h = (ui.clip_rect().bottom() - ui.cursor().top() - 8.).max(260.);
        let next = ui
            .allocate_ui(egui::vec2(ui.available_width(), h), |ui| {
                self.site.pick_site(ui, app, &spec.level, piece)
            })
            .inner;
        if let Some(next) = next {
            relocate(spec, next.min, height);
            spec.size = [0, 1].map(|i| (next.max[i] - next.min[i]).clamp(64., 300.));
        }
        if (!self.new_land || before != geometry(&self.spec)) && self.spec.connect == links {
            self.joins.invalidate(&mut self.spec.connect);
        }
    }

    fn stream_ui(&mut self, ui: &mut Ui, app: &BrowserApp) {
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("wizard.character.stream"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.stream).desired_width(300.));
            egui::ComboBox::from_id_salt("block-stream")
                .selected_text(tr("wizard.block.streams"))
                .show_ui(ui, |ui| {
                    let (Some(game), Some(index)) = (&app.game, &app.index) else {
                        return;
                    };
                    let prefix = format!("{}/", self.spec.level);
                    let names: std::collections::BTreeSet<_> = index
                        .entries
                        .iter()
                        .filter(|e| e.header.type_id == TYPE_SIMGROUP)
                        .map(|e| game.streams()[e.stream as usize].stream_name())
                        .filter(|s| s.starts_with(&prefix))
                        .collect();
                    for name in names {
                        ui.selectable_value(&mut self.stream, name.clone(), name);
                    }
                });
        });
    }

    fn parameters(&mut self, ui: &mut Ui) {
        ui.horizontal_wrapped(|ui| {
            for (style, key) in [
                (Style::Residential, "wizard.block.residential"),
                (Style::Commercial, "wizard.block.commercial"),
                (Style::Industrial, "wizard.block.industrial"),
            ] {
                ui.selectable_value(&mut self.spec.style, style, tr(key));
            }
            crate::level_view::architecture_selector(ui, &mut self.spec.streetscape, true);
            ui.separator();
            ui.label(tr("wizard.block.seed"));
            if ui
                .add(doctor_toolkit_mods::theme::line_edit(&mut self.seed).desired_width(88.))
                .changed()
                && let Ok(v) = self.seed.parse()
            {
                self.spec.seed = v;
            }
            if ui
                .button("‹")
                .on_hover_text(tr("wizard.block.previous"))
                .clicked()
            {
                self.set_seed(self.spec.seed.wrapping_sub(1).to_string());
            }
            if ui.button(tr("wizard.block.next")).clicked() {
                self.set_seed(self.spec.seed.wrapping_add(1).to_string());
            }
        });
        let s = &mut self.spec;
        ui.horizontal_wrapped(|ui| {
            ui.label(tr("wizard.block.density"));
            ui.add(DragValue::new(&mut s.density).range(0..=100).suffix("%"));
            ui.label(tr("house.storeys"));
            ui.add(DragValue::new(&mut s.min_storeys).range(1..=4));
            ui.label("–");
            s.max_storeys = s.max_storeys.max(s.min_storeys);
            ui.add(DragValue::new(&mut s.max_storeys).range(s.min_storeys..=4));
            ui.label(tr("wizard.block.business"));
            ui.add(DragValue::new(&mut s.businesses).range(0..=64));
            ui.label(tr("wizard.block.sidewalk"));
            ui.add(
                DragValue::new(&mut s.sidewalk)
                    .range(2.0..=8.0)
                    .speed(0.1)
                    .suffix(" m"),
            );
            ui.label(tr("wizard.block.setback"));
            ui.add(
                DragValue::new(&mut s.setback)
                    .range(0.0..=8.0)
                    .speed(0.1)
                    .suffix(" m"),
            );
        });
    }

    fn edit_lot(&mut self, ui: &mut Ui, mut lot: Lot) {
        let pinned = self.spec.pins.iter().any(|p| p.id == lot.id);
        let before = lot.clone();
        let mut keep = pinned;
        ui.horizontal_wrapped(|ui| {
            ui.strong(format!("#{}", lot.id));
            ui.checkbox(&mut keep, tr("wizard.block.pin"));
            ui.label(tr("house.storeys"));
            let min_storeys = lot
                .building
                .furnishing
                .items
                .iter()
                .map(|item| item.floor + 1)
                .max()
                .unwrap_or(1);
            let floors = ui.add(DragValue::new(&mut lot.building.storeys).range(min_storeys..=4));
            if min_storeys > 1 {
                floors.on_hover_text(tr("house.occupied_floors"));
            }
            ui.label(tr("house.door"));
            ui.add(
                DragValue::new(&mut lot.building.door)
                    .speed(0.1)
                    .range(1.2..=5.),
            );
            ui.label(tr("wizard.block.facing"));
            for dir in [Facing::North, Facing::East, Facing::South, Facing::West] {
                let arrow = match dir.direction() {
                    [0., 1.] => "↑",
                    [0., -1.] => "↓",
                    [1., 0.] => "←",
                    _ => "→",
                };
                ui.selectable_value(&mut lot.facing, dir, arrow);
            }
            for (k, label) in [(0, "X "), (2, "Z ")] {
                ui.add(
                    DragValue::new(&mut lot.position[k])
                        .prefix(label)
                        .speed(0.1),
                );
            }
        });
        life::schedule(ui, &mut lot);
        crate::level_view::facade_controls(ui, &mut lot.building);
        life::access(ui, &mut lot);
        if let Err(e) = house::template(ui, &mut lot) {
            self.error = Some(e);
            return;
        }
        if !lot.building.valid_sign() {
            self.error = Some(tr("house.sign_hint").to_owned());
            return;
        }
        if lot != before || keep != pinned {
            let mut candidate = self.spec.clone();
            candidate.pins.retain(|p| p.id != lot.id);
            if keep || lot != before {
                candidate.pins.push(lot);
            }
            match block::generate(&candidate) {
                Ok(_) => {
                    self.spec = candidate;
                    self.error = None;
                }
                Err(e) => self.error = Some(e.to_string()),
            }
        }
    }

    fn plan(&self) -> Result<BlockPlan, String> {
        if self.seed.parse::<u64>() != Ok(self.spec.seed) {
            return Err(tr("wizard.block.bad_seed").into());
        }
        block::generate(&self.spec).map_err(|e| e.to_string())
    }

    fn preview_ui(&mut self, ui: &mut Ui, app: &mut BrowserApp) {
        let width = self.spec.sidewalk;
        self.parameters(ui);
        if self.new_land {
            life::population(ui, &mut self.spec.population);
        }
        if self.spec.sidewalk != width {
            self.joins.invalidate(&mut self.spec.connect);
        }
        if self.new_land
            && let Ok(mut plan) = self.spec.district()
        {
            self.joins.ui(ui, app, &mut plan);
            self.spec.connect = plan.connect;
        }
        let plan = self.plan();
        ui.horizontal_wrapped(|ui| {
            ui.selectable_value(&mut self.perspective, false, tr("wizard.block.top"));
            ui.selectable_value(&mut self.perspective, true, "3D");
            if !self.perspective && self.spec.pins.iter().any(|l| l.usage.is_some()) {
                ui.label(tr("wizard.block.schedule"));
                ui.add(DragValue::new(&mut self.hour).range(0..=23).suffix(":00"))
                    .on_hover_text(tr("wizard.block.schedule_hint"));
            }
            if ui
                .add_enabled(
                    !self.spec.pins.is_empty(),
                    egui::Button::new(tr("wizard.block.unpin")),
                )
                .clicked()
            {
                self.spec.pins.clear();
                ui.ctx().request_repaint();
                self.error = None;
            }
            if ui
                .add_enabled(plan.is_ok(), egui::Button::new(tr("house.save")))
                .clicked()
                && let Some(path) = rfd::FileDialog::new()
                    .add_filter("JSON", &["json"])
                    .set_file_name("block.json")
                    .save_file()
            {
                self.error = save(&self.spec, &path).err();
            }
        });
        let Ok(plan) = plan else { return };
        self.variants_ui(ui, &plan);
        if self.spec != plan.spec {
            ui.ctx().request_repaint();
            return;
        }
        if let Some(lot) = plan.lots.iter().find(|l| Some(l.id) == self.selected) {
            self.edit_lot(ui, lot.clone());
        }
        if self.spec != plan.spec {
            ui.ctx().request_repaint();
            return;
        }
        ui.small(tr("wizard.block.legend"));
        ui.small(tr("wizard.block.reserved"));
        ui.label(counts(&plan));
        for w in &plan.warnings {
            ui.colored_label(ui.visuals().warn_fg_color, w);
        }
        if self.perspective {
            if self
                .preview
                .as_ref()
                .is_none_or(|v| v.spec != plan.spec || v.new_land != self.new_land)
            {
                self.preview = Some(view::Preview::new(&plan, self.new_land));
            }
            if let Some(v) = &mut self.preview {
                v.show(ui);
            }
        } else {
            self.show_plans(ui, &plan);
        }
    }

    fn prepare(&self, app: &BrowserApp) -> Result<Placement, String> {
        self.check(1, app)?;
        Ok(Placement {
            plan: if let Some(city) = self.active_city() {
                Draft::City(city.project.clone(), city.recipe())
            } else {
                Draft::Block(Box::new(self.plan()?))
            },
            index: app.index.clone().ok_or(tr("edits.no_game"))?,
            stream: (!self.new_land).then(|| self.stream.clone()),
        })
    }

    fn active_city(&self) -> Option<&city::Draft> {
        self.city.as_ref().filter(|_| self.multiple)
    }

    fn label(&self) -> String {
        if let Some(city) = self.active_city() {
            return format!("{} · {}", tr("wizard.city.title"), city.project.level);
        }
        format!("{} · {}", tr("wizard.block.title"), self.spec.id)
    }

    /// The block API itself makes one undo step. Keep the window responsive
    /// while the district is checked and the building models are imported.
    pub(super) fn submit(&mut self, app: &mut BrowserApp) -> Result<(), String> {
        if self.pending.is_some() || !app.can_start_task() {
            return Err(tr("status.wait_for_job").into());
        }
        let placement = self.prepare(app)?;
        let label = self.label();
        let (tx, later) = Later::channel();
        app.run_on_workspace(
            label.clone(),
            Touches::Nothing,
            move |game, ws| placement.record(game, ws),
            move |app, ended| {
                match &ended {
                    Ended::Done(_) => {
                        app.after_edit(None);
                        app.notify(Level::Info, trf("wizard.recorded", &[("label", &label)]));
                    }
                    Ended::Failed(error) => {
                        app.notify(Level::Error, trf("wizard.failed", &[("error", error)]))
                    }
                    Ended::Cancelled => {}
                }
                let _ = tx.send(ended);
            },
        );
        self.pending = Some(later);
        Ok(())
    }

    pub(super) fn campaign_summary(&mut self, ui: &mut Ui) -> bool {
        self.multiple && self.city.as_mut().is_some_and(|city| city.briefing(ui))
    }

    pub(super) fn busy(&self) -> bool {
        self.pending.is_some()
    }

    pub(super) fn poll(&mut self) -> Option<Ended<String>> {
        Some(match Later::take(&mut self.pending)? {
            Ended::Done(notes) => {
                self.notes = notes;
                Ended::Done(self.label())
            }
            Ended::Failed(error) => Ended::Failed(error),
            Ended::Cancelled => Ended::Cancelled,
        })
    }

    pub(super) fn done_ui(&self, ui: &mut Ui) {
        for note in &self.notes {
            ui.label(note);
        }
    }
}

fn counts(plan: &BlockPlan) -> String {
    trf(
        "wizard.block.counts",
        &[
            ("lots", &plan.lots.len()),
            ("pins", &plan.spec.pins.len()),
            ("business", &plan.lots.iter().filter(|l| l.business).count()),
        ],
    )
}

impl Task for NewBlock {
    fn steps(&self) -> &'static [&'static str] {
        &["wizard.block.site", "wizard.block.layout"]
    }

    fn ui(&mut self, step: usize, ui: &mut Ui, app: &mut BrowserApp, _tx: &mut Tx) {
        if let Some(error) = &self.error {
            let mut clear = false;
            ui.horizontal_wrapped(|ui| {
                ui.colored_label(ui.visuals().error_fg_color, error);
                clear = ui.button(tr("wizard.block.keep")).clicked();
            });
            if clear {
                self.error = None;
            }
        }
        if step == 0 {
            ui.horizontal_wrapped(|ui| {
                ui.selectable_value(&mut self.multiple, false, tr("wizard.city.single"));
                ui.selectable_value(&mut self.multiple, true, tr("wizard.city.title"));
            });
            if self.multiple && self.city.is_none() {
                self.city = Some(city::Draft::from_block(&self.spec));
            }
        }
        egui::ScrollArea::vertical()
            .id_salt(("block", step, self.multiple))
            .show(ui, |ui| {
                if self.multiple
                    && let Some(city) = &mut self.city
                {
                    if let Err(e) = city.ui(step, ui, app) {
                        self.error = Some(e);
                    }
                } else if step == 0 {
                    self.site_ui(ui, app);
                } else {
                    self.preview_ui(ui, app);
                }
            });
    }

    fn check(&self, step: usize, app: &BrowserApp) -> Result<(), String> {
        if self.error.is_some() {
            return Err(tr("wizard.block.resolve").into());
        }
        let game = app.game.as_ref().ok_or(tr("edits.no_game"))?;
        if let Some(city) = self.active_city() {
            return city.ready();
        }
        if !self.new_land && self.spec.population.is_some() {
            return Err(tr("wizard.block.no_population").into());
        }
        if !self.new_land
            && (!self.stream.starts_with(&format!("{}/", self.spec.level))
                || game.find_stream(&self.stream).is_none()
                || app
                    .workspace
                    .as_ref()
                    .is_some_and(|ws| ws.new_stream(&self.stream).is_some()))
        {
            return Err(tr("wizard.block.bad_stream").into());
        }
        if step == 0 {
            self.spec.district().map_err(|e| e.to_string())?;
        } else {
            let plan = self.plan()?;
            if !self.new_land && plan.lots.is_empty() {
                return Err(tr("wizard.block.empty").into());
            }
        }
        Ok(())
    }

    fn record_label(&self) -> &'static str {
        if self.active_city().is_some_and(city::Draft::has_campaign) {
            tr("wizard.campaign.record")
        } else {
            tr("wizard.record")
        }
    }

    fn summary(&self, _app: &BrowserApp) -> Vec<String> {
        if let Some(city) = self.active_city() {
            return city.summary();
        }
        let Ok(plan) = self.plan() else {
            return Vec::new();
        };
        let spec = &plan.spec;
        let mut lines = vec![
            trf(
                "wizard.block.title_line",
                &[("id", &spec.id), ("level", &spec.level)],
            ),
            trf(
                "wizard.district.summary.land",
                &[
                    ("x", &spec.size[0]),
                    ("z", &spec.size[1]),
                    ("at_x", &(spec.min[0] + spec.size[0] / 2.)),
                    ("at_z", &(spec.min[1] + spec.size[1] / 2.)),
                ],
            ),
            format!(
                "{} {}   ·   Y {} m",
                tr("wizard.block.seed"),
                spec.seed,
                spec.height
            ),
            counts(&plan),
            tr("wizard.block.reserved").to_owned(),
        ];
        if self.new_land {
            lines.push(format!(
                "{} · {}/new/{}",
                tr("wizard.block.land"),
                spec.level,
                spec.id
            ));
            lines.push(tr("wizard.block.land_hint").to_owned());
            lines.push(tr("wizard.district.map_note").to_owned());
            lines.push(super::connections::summary(&spec.connect));
        } else {
            lines.push(format!("{} · {}", tr("wizard.block.existing"), self.stream));
            lines.push(tr("wizard.block.existing_hint").to_owned());
        }
        if let Some(p) = spec.population {
            lines.extend(life::population_summary(p));
        }
        if plan.lots.iter().any(|l| l.usage.is_some()) {
            lines.push(tr("wizard.block.schedule_hint").into());
        }
        if plan.lots.iter().any(|l| l.building.vault) {
            lines.push(tr("wizard.block.bank_note").into());
        }
        for lot in &plan.lots {
            if lot.usage.is_some() || lot.exit().is_some() || life::locked(lot) {
                lines.push(format!(
                    "{} · {}",
                    life::label(lot),
                    life::position("wizard.block.entry", lot.entrance())
                ));
                if let Some(p) = lot.exit() {
                    lines.push(life::position("wizard.block.exit", p));
                }
                if life::locked(lot) {
                    lines.push(tr("wizard.block.route_risk").into());
                }
            }
        }
        lines.extend(plan.warnings);
        lines
    }

    fn record(&mut self, app: &mut BrowserApp, _tx: &mut Tx) -> Result<String, String> {
        // A non-interactive wizard preset runs straight through all steps.
        let placement = self.prepare(app)?;
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        self.notes = placement
            .record(&game, app.workspace_mut()?)
            .map_err(|e| e.to_string())?;
        Ok(self.label())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn campaign_hints_use_player_language_and_hide_script_ids() {
        use doctor_toolkit_mods::i18n::{has_key, tr_in};
        for hint in [
            Hint::Crew(CrewHint::MissingBiography),
            Hint::Crew(CrewHint::FreeSlot {
                message: "bkvault_host_join",
            }),
            Hint::Crew(CrewHint::DefaultPortrait),
            Hint::Crew(CrewHint::SharedPortrait {
                base: "NPC_CRW_0001",
            }),
            Hint::Escort,
            Hint::ExitAlone,
            Hint::UnlockDoor,
        ] {
            let key = rescue_hint_key(hint);
            assert!(has_key(key));
            assert_ne!(tr_in("ru", key), tr_in("en", key));
            for lang in ["ru", "en"] {
                let text = tr_in(lang, key);
                assert!(!text.contains("_host_join") && !text.contains("NPC_CRW"));
            }
        }
        assert!(tr_in("ru", rescue_hint_key(Hint::Escort)).contains("дождитесь бойца"));
    }

    #[test]
    fn block_recipe_moves_pinned_buildings_without_changing_their_entrances() {
        let mut spec = BlockSpec::default();
        let mut pin = block::generate(&spec).unwrap().lots.remove(0);
        pin.building.door = 3.2;
        spec.pins.push(pin.clone());
        let target = [spec.min[0] + 8., spec.min[1] - 4.];
        relocate(&mut spec, target, 11.);
        spec.density = 0;
        spec.seed = u64::MAX;
        let dir = tempfile::tempdir().unwrap();
        let file = dir.path().join("block.json");
        save(&spec, &file).unwrap();
        let actual = block::load(&file).unwrap();
        assert_eq!(actual.lots.len(), 1);
        assert_eq!(actual.lots[0].building, pin.building);
        let [x, _, z] = pin.entrance();
        assert_eq!(actual.lots[0].entrance(), [x + 8., 11., z - 4.]);

        spec.pins[0].position = [0.; 3];
        assert!(save(&spec, &file).is_err());
        assert_eq!(block::load(&file).unwrap(), actual);
    }
}
