//! A schematic point map. There is no inferred territorial boundary.
mod defense;
use doctor_toolkit::npc::families::{
    Catalog, Tree,
    influence::{CITIES, Map, Owners, Site},
};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Align2, Color32, FontId, Pos2, Rect, ScrollArea, Sense, Stroke, Ui, pos2, vec2};
use std::collections::BTreeMap;

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Layer {
    #[default]
    Strategy,
    City,
    Save,
}

impl Layer {
    fn owner(self, site: &Site, owners: Option<&Owners>) -> Option<u32> {
        match self {
            Self::City => Some(site.city_owner),
            Self::Strategy => site.strategy.as_ref().map(|r| r.owner),
            Self::Save => owners?.get(&site.id).map(|o| o.current),
        }
    }
}

type Loaded = ((usize, u64), Result<Map, String>);
#[derive(Default)]
pub(super) struct View {
    pub(super) open: bool,
    pub(super) loaded: Option<Loaded>,
    owners: Option<Result<Owners, String>>,
    pub(super) venue_names: BTreeMap<i32, String>,
    pub(super) journal: Option<Result<doctor_toolkit::level::city::campaign::Journal, String>>,
    pub(super) flags: Option<Result<Vec<doctor_toolkit::save::SavedVariable>, String>>,
    city: usize,
    layer: Layer,
    selected: Option<i32>,
    query: String,
    family: Option<u32>,
    request: Option<Request>,
    defense: defense::Form,
    pub(super) mission: Option<doctor_toolkit::mission::MissionSpec>,
    pub(super) roads: [doctor_toolkit::npc::families::influence::roads::Roads; 3],
    camera: Camera,
}

struct Camera {
    roads: bool,
    pan: egui::Vec2,
    zoom: f32,
}
impl Default for Camera {
    fn default() -> Self {
        Self {
            roads: true,
            pan: egui::Vec2::ZERO,
            zoom: 1.,
        }
    }
}
impl Camera {
    fn reset(&mut self) {
        self.zoom = 1.;
        self.pan = egui::Vec2::ZERO;
    }
    fn controls(&mut self, ui: &mut Ui, available: bool, skipped: usize) {
        if available {
            if ui
                .checkbox(&mut self.roads, tr("influence.roads"))
                .changed()
            {
                self.reset();
            }
            if skipped > 0 {
                ui.weak(trf("influence.skipped", &[("n", &skipped)]));
            }
        } else {
            ui.weak(tr("influence.no_roads"));
        }
        let old = self.zoom;
        if ui.small_button("−").clicked() {
            self.zoom = (old / 1.5).max(1.);
        }
        if ui.small_button("+").clicked() {
            self.zoom = (old * 1.5).min(12.);
        }
        self.pan *= self.zoom / old;
        if ui.small_button(tr("influence.fit")).clicked() {
            self.reset();
        }
    }
}

fn brooklyn(ui: &mut Ui, report: &doctor_toolkit::level::city::campaign::Progress) {
    let count = report.jobs.iter().filter(|j| j.done == Some(true)).count();
    let known = report.owners.values().flatten().count();
    ui.horizontal_wrapped(|ui| {
        ui.strong(trf(
            "wizard.campaign.progress",
            &[
                ("jobs", &count),
                ("total", &report.jobs.len()),
                ("owned", &report.controlled),
                ("known", &known),
            ],
        ));
        if let Some(job) = report.jobs.iter().find(|job| Some(job.id) == report.next) {
            let key = if job.id == "bkvault" {
                "bank"
            } else {
                job.id.trim_start_matches("bk")
            };
            let title = tr(&format!("wizard.campaign.{key}"));
            ui.label(trf(
                "wizard.campaign.next",
                &[
                    ("title", &title),
                    ("x", &job.start[0]),
                    ("z", &job.start[2]),
                ],
            ));
        } else if report.complete {
            ui.label(tr("wizard.campaign.complete"));
        } else {
            ui.colored_label(ui.visuals().warn_fg_color, tr("wizard.campaign.unknown"));
        }
    });
}

enum Request {
    Assign(i32, Option<usize>),
    Show(usize),
}

fn name(c: &Catalog, hash: Option<u32>) -> String {
    match hash {
        None => tr("influence.absent").into(),
        Some(0) => tr("influence.none").into(),
        Some(h) => c
            .family(h)
            .map_or_else(|| format!("{h:08x}"), |f| f.name.clone()),
    }
}

fn color(c: &Catalog, owner: Option<u32>) -> Color32 {
    let Some(owner) = owner else {
        return Color32::from_gray(74);
    };
    if owner == 0 {
        return Color32::from_gray(152);
    }
    let [r, g, b] = match c.family(owner).map(|f| f.name.as_str()) {
        Some("corleone") => [75, 213, 162],
        Some("rosato_carmine") => [255, 114, 100],
        Some("rosato_tony") => [255, 166, 63],
        Some("granados") => [100, 176, 255],
        Some("mangano") => [190, 147, 255],
        Some("almeida") => [246, 213, 77],
        _ => [218, 137, 182],
    };
    Color32::from_rgb(r, g, b)
}

fn title(site: &Site, names: &BTreeMap<i32, String>) -> String {
    format!(
        "#{} · {}",
        site.id,
        names
            .get(&site.id)
            .map(String::as_str)
            .or(site.name)
            .unwrap_or(tr("influence.site"))
    )
}

impl View {
    pub(super) fn reset_defense(&mut self) {
        self.defense = Default::default();
    }

    pub(super) fn load_owners(&mut self, owners: Result<Owners, String>) {
        self.layer = if owners.is_ok() {
            Layer::Save
        } else {
            Layer::Strategy
        };
        self.family = None;
        self.owners = Some(owners);
    }

    pub(super) fn show(
        &mut self,
        ui: &mut Ui,
        catalog: &Catalog,
        stamp: (usize, u64),
        draft: Option<&Tree>,
    ) {
        let Some((at, data)) = &self.loaded else {
            return;
        };
        if *at != stamp {
            ui.colored_label(ui.visuals().warn_fg_color, tr("influence.refresh"));
            return;
        }
        let map = match data {
            Ok(map) => map,
            Err(e) => {
                ui.colored_label(ui.visuals().error_fg_color, e);
                return;
            }
        };
        let owners = match &self.owners {
            Some(Ok(o)) => Some(o),
            Some(Err(e)) => {
                ui.colored_label(ui.visuals().warn_fg_color, e);
                None
            }
            None => None,
        };
        let prior = (self.city, self.layer);
        ui.horizontal_wrapped(|ui| {
            for (i, key) in [
                "wizard.venue.city.queens",
                "wizard.venue.city.miami",
                "wizard.venue.city.cuba",
            ]
            .iter()
            .enumerate()
            {
                ui.selectable_value(&mut self.city, i, tr(key));
            }
            ui.separator();
            ui.selectable_value(&mut self.layer, Layer::Strategy, tr("influence.strategy"));
            ui.selectable_value(&mut self.layer, Layer::City, tr("influence.city"));
            ui.add_enabled_ui(owners.is_some(), |ui| {
                ui.selectable_value(&mut self.layer, Layer::Save, tr("influence.saved"));
            });
        });
        if prior.0 != self.city {
            self.camera.reset();
        }
        if prior != (self.city, self.layer) {
            self.family = None;
            self.selected = None;
            self.query.clear();
        }
        if self.city == 0
            && self.layer == Layer::Save
            && let (Some(journal), Some(flags), Some(owners)) = (&self.journal, &self.flags, owners)
        {
            match (journal, flags) {
                (Ok(journal), Ok(flags)) => match journal.lookup(flags, owners) {
                    Ok(report) => brooklyn(ui, &report),
                    Err(e) => {
                        ui.colored_label(ui.visuals().warn_fg_color, e.to_string());
                    }
                },
                (Err(e), _) | (_, Err(e)) => {
                    ui.colored_label(ui.visuals().warn_fg_color, e);
                }
            }
        }
        if !map.unmapped.is_empty() {
            ui.colored_label(
                ui.visuals().warn_fg_color,
                format!("{} {:?}", tr("influence.orphan"), map.unmapped),
            );
        }
        ui.weak(tr("influence.hint"));
        let city: Vec<_> = map
            .sites
            .iter()
            .filter(|s| s.level == CITIES[self.city])
            .collect();
        let owner = |s: &Site| self.layer.owner(s, owners);
        let mut totals = BTreeMap::new();
        for s in &city {
            if let Some(h) = owner(s) {
                *totals.entry(h).or_insert(0usize) += 1;
            }
        }
        let roads = &self.roads[self.city];
        ui.horizontal_wrapped(|ui| {
            self.camera
                .controls(ui, !roads.segments.is_empty(), roads.skipped);
            ui.separator();
            ui.selectable_value(&mut self.family, None, tr("influence.all"));
            for (hash, count) in totals {
                let text = format!("● {} · {count}", name(catalog, Some(hash)));
                ui.selectable_value(
                    &mut self.family,
                    Some(hash),
                    egui::RichText::new(text).color(color(catalog, Some(hash))),
                );
            }
        });
        ui.separator();
        let height = ui.available_height().max(250.);
        ui.horizontal_top(|ui| {
            let width = (ui.available_width() * 0.6).max(265.);
            let mut shown: Vec<_> = city
                .iter()
                .copied()
                .filter(|s| {
                    (self.layer != Layer::Strategy || s.strategy.is_some())
                        && self.family.is_none_or(|h| owner(s) == Some(h))
                })
                .collect();
            let query = self.query.trim().to_lowercase();
            if !query.is_empty() {
                shown.retain(|s| title(s, &self.venue_names).to_lowercase().contains(&query));
            }
            if !shown.iter().any(|s| Some(s.id) == self.selected) {
                self.selected = shown.first().map(|s| s.id);
            }
            let (response, paint) =
                ui.allocate_painter(vec2(width, height), Sense::click_and_drag());
            let rect = response.rect;
            paint.rect_filled(rect, 6., Color32::from_rgb(25, 33, 45));
            for i in 1..10 {
                let x = rect.left() + rect.width() * (i as f32 / 10.);
                let y = rect.top() + rect.height() * (i as f32 / 10.);
                let stroke = Stroke::new(1., Color32::from_rgb(39, 49, 62));
                paint.vline(x, rect.y_range(), stroke);
                paint.hline(rect.x_range(), y, stroke);
            }
            let limit = rect.size() * (self.camera.zoom - 1.) * 0.5;
            self.camera.pan = (self.camera.pan + response.drag_delta()).clamp(-limit, limit);
            let area = Rect::from_center_size(
                rect.center() + self.camera.pan,
                rect.shrink(27.).size() * self.camera.zoom,
            );
            let segments = if self.camera.roads {
                roads.segments.as_slice()
            } else {
                &[]
            };
            let project = projection(&city, segments, area);
            let stroke = Stroke::new(
                (self.camera.zoom.sqrt() * 1.25).min(4.),
                Color32::from_rgb(73, 91, 112),
            );
            for segment in segments {
                let [a, b] = segment.map(&project);
                if rect.intersects(Rect::from_two_pos(a, b)) {
                    paint.line_segment([a, b], stroke);
                }
            }
            paint.text(
                rect.left_top() + vec2(12., 9.),
                Align2::LEFT_TOP,
                "↑ N",
                FontId::proportional(14.),
                Color32::LIGHT_GRAY,
            );
            if let Some(row) = shown
                .iter()
                .find(|s| Some(s.id) == self.selected)
                .and_then(|s| s.strategy.as_ref())
            {
                let at = |id: i32| shown.iter().find(|s| s.id == id)?.point.map(&project);
                if let Some(p) = at(row.id) {
                    for id in row.neighbours {
                        if id != 0
                            && let Some(q) = at(id)
                        {
                            paint.line_segment([p, q], Stroke::new(1.6, Color32::LIGHT_GRAY));
                        }
                    }
                }
            }
            let mut closest = None;
            let mut best = 14.;
            for site in &shown {
                let Some(p) = site.point.map(&project) else {
                    continue;
                };
                if let Some(mouse) = response.hover_pos()
                    && mouse.distance(p) < best
                {
                    closest = Some(*site);
                    best = mouse.distance(p);
                }
                let selected = Some(site.id) == self.selected;
                if selected {
                    paint.circle_stroke(p, 11., Stroke::new(2., Color32::WHITE));
                }
                paint.circle_filled(
                    p,
                    if selected { 7. } else { 5.5 },
                    color(catalog, owner(site)),
                );
                if selected {
                    paint.text(
                        p + vec2(0., -13.),
                        Align2::CENTER_BOTTOM,
                        format!("#{}", site.id),
                        FontId::proportional(14.),
                        Color32::WHITE,
                    );
                }
            }
            if let Some(site) = closest {
                if response.clicked() {
                    self.selected = Some(site.id);
                }
                response.on_hover_text(format!(
                    "{}\n{}",
                    title(site, &self.venue_names),
                    name(catalog, owner(site))
                ));
            }
            ui.separator();
            let side = ui.available_width().max(230.);
            ui.allocate_ui_with_layout(
                vec2(side, height),
                egui::Layout::top_down(egui::Align::Min),
                |ui| {
                    ui.set_width(side);
                    ScrollArea::vertical()
                        .id_salt("family-map")
                        .max_height(height)
                        .show(ui, |ui| {
                            ui.set_width(ui.available_width());
                            ui.add(
                                doctor_toolkit_mods::theme::line_edit(&mut self.query)
                                    .hint_text(tr("influence.search")),
                            );
                            if let Some(s) = shown.iter().find(|s| Some(s.id) == self.selected) {
                                ui.strong(title(s, &self.venue_names));
                                details(ui, catalog, s, owners);
                                if s.starting_defense().is_some() && s.entrance.is_some() {
                                    ui.horizontal_wrapped(|ui| {
                                        ui.label(tr("wizard.mission.from_site"));
                                        self.mission = crate::app::wizard::site_mission(ui, s);
                                    });
                                }
                                self.defense.show(
                                    ui,
                                    catalog,
                                    s,
                                    &map.families,
                                    self.layer == Layer::Save,
                                );
                                if let Some(tree) = draft {
                                    curator(ui, tree, s.id, &mut self.request);
                                }
                            }
                            ui.separator();
                            ui.label(trf("influence.count", &[("n", &shown.len())]));
                            for s in shown {
                                let label = format!("● {}", title(s, &self.venue_names));
                                ui.selectable_value(
                                    &mut self.selected,
                                    Some(s.id),
                                    egui::RichText::new(label).color(color(catalog, owner(s))),
                                )
                                .on_hover_text(name(catalog, owner(s)));
                            }
                        });
                },
            );
        });
    }
}

impl super::FamilyWindow {
    pub(super) fn handle_curator(&mut self) {
        match self.map.request.take() {
            Some(Request::Assign(site, member)) => {
                if let Some(mut next) = self.draft.clone()
                    && next.assign_venue(site, member)
                {
                    self.changed(next);
                }
            }
            Some(Request::Show(i)) => {
                self.saved_view = false;
                self.selected = Some(i);
                self.target = None;
                self.preview = None;
                self.map.open = false;
            }
            None => (),
        }
    }
}

fn curator(ui: &mut Ui, tree: &Tree, id: i32, request: &mut Option<Request>) {
    let current = tree.curator(id);
    if current.is_none() && !tree.members.iter().any(|m| m.rank == 4) {
        ui.weak(tr("influence.need_capo"));
        return;
    }
    ui.separator();
    ui.strong(format!("{} · {}", tr("influence.curator"), tree.label));
    ui.weak(tr("influence.draft"));
    let mut choice = current;
    egui::ComboBox::from_id_salt(("curator", id))
        .selected_text(current.map_or("—", |i| tree.members[i].label.as_str()))
        .show_ui(ui, |ui| {
            ui.selectable_value(&mut choice, None, "—");
            for (i, m) in tree.members.iter().enumerate().filter(|(_, m)| m.rank == 4) {
                ui.selectable_value(&mut choice, Some(i), &m.label)
                    .on_hover_text(m.sim.to_string());
            }
        });
    if choice != current {
        *request = Some(Request::Assign(id, choice));
    } else if let Some(i) = current
        && ui.link(tr("influence.open_card")).clicked()
    {
        *request = Some(Request::Show(i));
    }
}

impl View {
    fn focus(&mut self, id: i32) {
        let Some((_, Ok(map))) = &self.loaded else {
            return;
        };
        let Some(site) = map.sites.iter().find(|s| s.id == id) else {
            return;
        };
        let Some(city) = CITIES.iter().position(|city| *city == site.level) else {
            return;
        };
        self.city = city;
        self.camera.reset();
        if self.layer == Layer::Strategy && site.strategy.is_none() {
            self.layer = Layer::City;
        }
        self.selected = Some(id);
        self.family = None;
        self.query.clear();
        self.open = true;
    }

    pub(super) fn assignments(&mut self, ui: &mut Ui, tree: &mut Tree, index: usize) {
        ui.separator();
        ui.strong(tr("influence.venues"));
        ui.weak(tr("influence.draft"));
        let mut clear = None;
        let mut focus = None;
        for id in &tree.members[index].venues {
            ui.horizontal_wrapped(|ui| {
                if ui
                    .small_button("×")
                    .on_hover_text(tr("influence.release"))
                    .clicked()
                {
                    clear = Some(*id);
                }
                let site = self
                    .loaded
                    .as_ref()
                    .and_then(|(_, m)| m.as_ref().ok())
                    .and_then(|m| m.sites.iter().find(|s| s.id == *id));
                if let Some(site) = site {
                    if ui.link(title(site, &self.venue_names)).clicked() {
                        focus = Some(*id);
                    }
                } else {
                    ui.colored_label(
                        ui.visuals().warn_fg_color,
                        format!("#{id} · {}", tr("influence.absent")),
                    );
                }
            });
        }
        if let Some(id) = clear {
            tree.assign_venue(id, None);
        }
        if let Some(site) = focus {
            self.focus(site);
        }
        if tree.members[index].rank == 4 && ui.button(tr("influence.pick")).clicked() {
            self.open = true;
        }
    }
}

fn details(ui: &mut Ui, c: &Catalog, s: &Site, owners: Option<&Owners>) {
    if let Some([x, z]) = s.point {
        ui.small(format!("X {x:.1}  Z {z:.1}"));
    } else {
        ui.weak(tr("influence.unplaced"));
    }
    let mut line = |key: &str, h: Option<u32>| {
        ui.label(format!("{} · {}", tr(key), name(c, h)));
    };
    line("influence.city", Some(s.city_owner));
    line("influence.strategy", s.strategy.as_ref().map(|r| r.owner));
    if let Some(owners) = owners {
        let saved = owners.get(&s.id);
        line("influence.first", saved.map(|o| o.first));
        line("influence.saved", saved.map(|o| o.current));
    }
    if let Some(row) = &s.strategy {
        if row.owner != s.city_owner {
            ui.colored_label(ui.visuals().warn_fg_color, tr("influence.diff"));
        }
        ui.label(trf(
            "influence.economy",
            &[
                ("income", &row.income),
                ("guards", &row.guards),
                ("max", &row.max_guards),
            ],
        ));
    }
}

fn projection(
    city: &[&Site],
    segments: &[[[f32; 2]; 2]],
    rect: Rect,
) -> impl Fn([f32; 2]) -> Pos2 + use<> {
    // Match the district editor: +X west, +Z north. Compute bounds in
    // double precision to avoid overflow on extreme mod coordinates.
    let mut min = [f64::INFINITY; 2];
    let mut max = [f64::NEG_INFINITY; 2];
    for point in city
        .iter()
        .filter_map(|s| s.point)
        .chain(segments.iter().flatten().copied())
    {
        for k in 0..2 {
            min[k] = min[k].min(point[k] as f64);
            max[k] = max[k].max(point[k] as f64);
        }
    }
    let scale = (rect.width() as f64 / (max[0] - min[0]).max(1.))
        .min(rect.height() as f64 / (max[1] - min[1]).max(1.));
    move |point| {
        let delta = |k: usize| (((max[k] + min[k]) / 2. - point[k] as f64) * scale) as f32;
        pos2(rect.center().x + delta(0), rect.center().y + delta(1))
    }
}

#[test]
fn saves_do_not_fall_back_to_city_owners_and_missing_positions_are_listed() {
    use doctor_toolkit::npc::families::influence::Owner;
    let site = Site {
        id: 19,
        name: None,
        level: CITIES[0].into(),
        point: None,
        entrance: None,
        guid: "mock".into(),
        kind: 6,
        city_owner: 42,
        strategy: None,
    };
    let owners = Owners::from([(
        19,
        Owner {
            first: 17,
            current: 23,
        },
    )]);
    assert_eq!(Layer::City.owner(&site, None), Some(42));
    assert_eq!(Layer::Strategy.owner(&site, None), None);
    assert_eq!(Layer::Save.owner(&site, None), None);
    assert_eq!(Layer::Save.owner(&site, Some(&owners)), Some(23));
    let mut f = crate::app::shell_tests::fixture("family-map");
    let stamp = f.app.history_place();
    let w = &mut f.app.family_tree;
    w.open = true;
    w.map.open = true;
    w.map.loaded = Some((
        stamp,
        Ok(Map {
            sites: vec![site],
            unmapped: vec![],
            families: vec![],
        }),
    ));
    w.map.load_owners(Ok(owners));
    for _ in 0..3 {
        f.frame();
    }
    let out = crate::app::shell_tests::frame_of(&f.ctx, &mut f.app, vec![], vec2(1280., 800.));
    for text in [
        tr("influence.map"),
        tr("influence.unplaced"),
        tr("influence.saved"),
    ] {
        assert!(
            !crate::app::shell_tests::seen(&out, text).is_empty(),
            "{text}"
        );
    }
    assert_eq!(f.app.history_place(), stamp);
}

#[test]
fn assigning_a_capo_and_returning_to_their_card_keeps_the_saved_owner() {
    use doctor_toolkit::npc::families::influence::Owner;
    let mut w = super::tests::populated();
    assert!(w.draft.as_mut().unwrap().move_to(0, 4));
    let owners = Owners::from([(
        19,
        Owner {
            first: 17,
            current: 23,
        },
    )]);
    let site = Site {
        id: 19,
        name: None,
        level: CITIES[2].into(),
        point: None,
        entrance: None,
        guid: "mock".into(),
        kind: 6,
        city_owner: 42,
        strategy: None,
    };
    w.map.loaded = Some((
        (0, 0),
        Ok(Map {
            sites: vec![site],
            unmapped: vec![],
            families: vec![],
        }),
    ));
    w.map.load_owners(Ok(owners));
    w.map.focus(19);
    assert!(w.map.open);
    assert_eq!(w.map.city, 2);
    w.map.request = Some(Request::Assign(19, Some(0)));
    w.handle_curator();
    assert_eq!(w.draft.as_ref().unwrap().curator(19), Some(0));
    assert_eq!(w.undo.len(), 1);
    w.map.request = Some(Request::Show(0));
    w.handle_curator();
    assert_eq!(w.selected, Some(0));
    assert!(!w.map.open);
    assert_eq!(w.map.owners.unwrap().unwrap()[&19].current, 23);
}

#[test]
fn streets_and_venues_use_the_same_north_and_west_axes() {
    let roads = [[[250., 0.], [-100., 0.]], [[0., 160.], [0., -50.]]];
    let frame = Rect::from_min_size(Pos2::ZERO, vec2(350., 210.));
    let project = projection(&[], &roads, frame);
    assert_eq!(project([250., 160.]), frame.left_top());
    assert_eq!(project([-100., -50.]), frame.right_bottom());
}
