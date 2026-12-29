//! Schedule is author metadata. Furnishings, geometry, access controls and
//! the local navigation graph are actually installed in the block stream.
use super::*;
use doctor_toolkit::{
    level::{
        block::Purpose,
        building_access::{self, Leaf},
        building_library::{Furnishing, Layout},
    },
    resource::simgroup::Guid,
};
use egui::{Color32, Rect, Sense, Stroke, vec2};

fn purpose(p: Purpose) -> &'static str {
    tr(match p {
        Purpose::Facade => "wizard.block.facade",
        Purpose::Interior => "wizard.block.inside",
        Purpose::Story => "wizard.block.story",
        Purpose::Business => "wizard.block.shop",
        Purpose::Bank => "wizard.block.bank",
    })
}

pub(super) fn label(lot: &Lot) -> String {
    let u = lot.usage();
    let hours = if u.opens == u.closes {
        tr("wizard.block.all_day").to_owned()
    } else {
        format!("{:02}:00–{:02}:00", u.opens, u.closes)
    };
    format!("#{} · {} · {hours}", lot.id, purpose(u.purpose))
}

pub(super) fn schedule(ui: &mut Ui, lot: &mut Lot) {
    let initial = lot.usage();
    let mut usage = initial;
    ui.horizontal_wrapped(|ui| {
        ui.label(tr("wizard.block.purpose"));
        egui::ComboBox::from_id_salt("lot-purpose")
            .selected_text(purpose(usage.purpose))
            .show_ui(ui, |ui| {
                for p in [
                    Purpose::Facade,
                    Purpose::Interior,
                    Purpose::Story,
                    Purpose::Business,
                    Purpose::Bank,
                ] {
                    ui.selectable_value(&mut usage.purpose, p, purpose(p));
                }
            });
        ui.label(tr("wizard.block.hours"));
        ui.add(DragValue::new(&mut usage.opens).range(0..=23).suffix(":00"));
        ui.label("–");
        ui.add(
            DragValue::new(&mut usage.closes)
                .range(0..=23)
                .suffix(":00"),
        );
        if usage.opens == usage.closes {
            ui.small(tr("wizard.block.all_day"));
        }
        if usage.purpose == Purpose::Bank {
            let b = &mut lot.building;
            if ui.button(tr("wizard.block.bank_fit")).clicked() {
                if b.depth < 10. {
                    // Grow towards the rear, not out onto the sidewalk.
                    let [dx, dz] = lot.facing.direction();
                    lot.position[0] -= dx * (10. - b.depth) * 0.5;
                    lot.position[2] -= dz * (10. - b.depth) * 0.5;
                    b.depth = 10.;
                }
                b.vault = true;
                b.furnishing = Layout::Guard.fit(b);
                b.access.navigation = true;
            }
        }
    });
    if initial != usage {
        lot.business = usage.purpose.reserves_business();
        lot.usage = Some(usage);
    }
    ui.small(tr("wizard.block.schedule_hint"));
}

pub(super) fn position(title: &str, [x, y, z]: [f32; 3]) -> String {
    format!("{} · X {x:.2}  Y {:.2}  Z {z:.2}", tr(title), y + 0.04)
}

pub(super) fn access(ui: &mut Ui, lot: &mut Lot) {
    ui.collapsing(tr("wizard.block.entrances"), |ui| {
        let b = &mut lot.building;
        ui.horizontal_wrapped(|ui| {
            for (leaf, key) in [
                (Leaf::None, "house.no_door"),
                (Leaf::Closed, "house.closed"),
                (Leaf::Locked, "house.locked"),
                (Leaf::Open, "house.open"),
            ] {
                if ui
                    .selectable_value(&mut b.access.leaf, leaf, tr(key))
                    .changed()
                    && leaf == Leaf::None
                {
                    b.access.trigger = false;
                }
            }
            if b.access.leaf != Leaf::None {
                ui.checkbox(&mut b.access.trigger, tr("house.auto_unlock"))
                    .on_hover_text(tr("house.trigger_info"));
            }
            ui.checkbox(&mut b.access.navigation, tr("house.paths"));
        });
        ui.horizontal_wrapped(|ui| {
            ui.add_enabled(
                b.depth >= 10.,
                egui::Checkbox::new(&mut b.vault, tr("wizard.block.vault")),
            )
            .on_disabled_hover_text(tr("wizard.block.bank_depth"));
            ui.label(tr("house.furnish"));
            for (kind, key) in [
                (Layout::Guard, "house.post"),
                (Layout::Storage, "house.storage"),
                (Layout::Office, "house.office"),
            ] {
                if ui
                    .button(tr(key))
                    .on_hover_text(tr("house.all_floors"))
                    .clicked()
                {
                    b.furnishing = kind.fit(b);
                }
            }
            if ui
                .button(tr("house.empty"))
                .on_hover_text(tr("house.all_floors"))
                .clicked()
            {
                b.furnishing = Furnishing::default();
            }
        });
        ui.label(position("wizard.block.entry", lot.entrance()));
        if let Some(exit) = lot.exit() {
            ui.label(position("wizard.block.exit", exit));
        }
        routes(ui, lot);
    });
    if lot.building.vault {
        ui.small(tr("wizard.block.bank_note"));
    }
    if locked(lot) {
        ui.colored_label(ui.visuals().warn_fg_color, tr("wizard.block.route_risk"));
    }
}

pub(super) fn locked(lot: &Lot) -> bool {
    lot.building.access.leaf == Leaf::Locked && !lot.building.access.trigger
}

fn routes(ui: &mut Ui, lot: &Lot) {
    let b = &lot.building;
    if !b.access.navigation {
        ui.weak(tr("wizard.block.no_route"));
        return;
    }
    let graph = match building_access::route(b, [0.; 3], Guid([1; 16])) {
        Ok(g) => g,
        Err(e) => {
            ui.colored_label(ui.visuals().error_fg_color, e.to_string());
            return;
        }
    };
    ui.small(tr("wizard.block.route_hint"));
    ui.horizontal_wrapped(|ui| {
        for i in 0..b.storeys + u8::from(b.roof_access) {
            ui.vertical(|ui| {
                let y = 0.04 + f32::from(i) * b.height;
                let top = y + b.height - 0.01;
                let here = |v: f32| v >= y - 0.01 && v < top;
                ui.label(format!(
                    "{} {} · Y {:.2}",
                    tr("wizard.block.route_floor"),
                    i + 1,
                    lot.position[1] + y
                ));
                let size = vec2(178., 126.);
                let (response, painter) = ui.allocate_painter(size, Sense::hover());
                let scale = (size.x / (b.width + 4.)).min(size.y / (b.depth + 6.));
                let centre = response.rect.center() + vec2(0., scale);
                let world = |x: f32, z: f32| centre + vec2(x, -z) * scale;
                let body = Rect::from_center_size(centre, vec2(b.width, b.depth) * scale);
                painter.rect_filled(body, 1., Color32::from_rgb(50, 72, 93));
                if i == 0 && b.vault {
                    painter.rect_filled(
                        Rect::from_two_pos(world(-b.width * 0.5, -2.), world(-2., 2.)),
                        0.,
                        Color32::from_rgb(105, 93, 67),
                    );
                }
                for n in &graph.nodes {
                    let [x, h, z] = n.position;
                    if !here(h) {
                        continue;
                    }
                    for link in &n.links {
                        let [a, k, c] = graph.nodes[link.to as usize].position;
                        if k >= y - 0.01 {
                            painter.line_segment(
                                [world(x, z), world(a, c)],
                                Stroke::new(
                                    1.6,
                                    if here(k) {
                                        Color32::LIGHT_GREEN
                                    } else {
                                        Color32::LIGHT_GRAY
                                    },
                                ),
                            );
                        }
                    }
                    painter.circle_filled(world(x, z), 2.6, Color32::WHITE);
                }
            });
        }
    });
}

#[test]
fn the_bank_shows_emergency_access_paths_and_schedule_without_editing_the_plan() {
    let path = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../examples/blocks/bank.json");
    let plan = block::load(&path).unwrap();
    let mut lot = plan.lots[0].clone();
    assert!(label(&lot).contains("09:00–17:00"));
    assert!(!locked(&lot));
    let ctx = egui::Context::default();
    let mut output = ctx.run_ui(Default::default(), |ui| {
        schedule(ui, &mut lot);
        routes(ui, &lot);
        super::view::top(
            ui,
            &plan,
            true,
            &mut Some(lot.id),
            18,
            &mut Default::default(),
        );
    });
    output.textures_delta.clear();
    assert_eq!(lot, plan.lots[0]);
    lot.building.access.leaf = Leaf::Locked;
    assert!(locked(&lot));
    lot.building.access.trigger = true;
    assert!(!locked(&lot));
}

use doctor_toolkit::{
    car::density::{CAR_CAP, PEDESTRIAN_CAP},
    level::block::population::PopulationProfile,
};

const PERIODS: [&str; 3] = [
    "logic.density_day",
    "logic.density_night",
    "logic.density_weather",
];

pub(super) fn population(ui: &mut Ui, profile: &mut Option<PopulationProfile>) {
    let mut enabled = profile.is_some();
    if ui
        .checkbox(&mut enabled, tr("wizard.block.population"))
        .changed()
    {
        *profile = enabled.then(PopulationProfile::default);
    }
    let Some(p) = profile else {
        return;
    };
    ui.small(tr("wizard.block.population_note"));
    egui::Grid::new("block-population")
        .striped(true)
        .show(ui, |ui| {
            ui.label("");
            ui.label(tr("logic.density_cars"));
            ui.label(tr("logic.density_pedestrians"));
            ui.end_row();
            for (key, limits) in PERIODS
                .into_iter()
                .zip([&mut p.day, &mut p.night, &mut p.weather])
            {
                ui.label(tr(key));
                ui.add(DragValue::new(&mut limits.cars).range(1..=CAR_CAP));
                ui.add(DragValue::new(&mut limits.pedestrians).range(1..=PEDESTRIAN_CAP));
                ui.end_row();
            }
        });
}

pub(super) fn population_summary(p: PopulationProfile) -> Vec<String> {
    let mut lines = vec![tr("wizard.block.population_note").into()];
    for (key, limits) in PERIODS.into_iter().zip([p.day, p.night, p.weather]) {
        lines.push(format!(
            "{} · {} {} · {} {}",
            tr(key),
            tr("logic.density_cars"),
            limits.cars,
            tr("logic.density_pedestrians"),
            limits.pedestrians
        ));
    }
    lines
}
