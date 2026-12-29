//! Both views show the exact same lots, entrances and streets as the plan.
use doctor_toolkit::level::block::{BlockPlan, BlockSpec, Lot};
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{Color32, FontId, Rect, Sense, Stroke, StrokeKind, Ui, vec2};

use crate::model_view::GeometryPreview;

const HOUSE: Color32 = Color32::from_rgb(99, 166, 207);
const BUSINESS: Color32 = Color32::from_rgb(240, 171, 83);
const PIN: Color32 = Color32::from_rgb(124, 234, 178);
const BACKGROUND: Color32 = Color32::from_rgb(27, 38, 51);

fn colour(lot: &Lot) -> Color32 {
    if lot.business { BUSINESS } else { HOUSE }
}

pub(super) fn top(
    ui: &mut Ui,
    plan: &BlockPlan,
    new_land: bool,
    selected: &mut Option<u32>,
    hour: u8,
    group: &mut std::collections::BTreeSet<u32>,
) {
    let h = (ui.clip_rect().bottom() - ui.cursor().top() - 8.).clamp(245., 680.);
    let (response, painter) = ui.allocate_painter(vec2(ui.available_width(), h), Sense::click());
    let rect = response.rect;
    painter.rect_filled(rect, 5., BACKGROUND);
    let s = &plan.spec;
    let [x, z] = s.min;
    let [w, d] = s.size;
    let scale = ((rect.width() - 16.) / w).min((h - 16.) / d).max(0.01);
    let world = |[a, b]: [f32; 2]| rect.center() + vec2(x + w / 2. - a, z + d / 2. - b) * scale;
    let site = Rect::from_two_pos(world(s.min), world([x + w, z + d]));
    painter.rect_filled(site, 0., Color32::from_rgb(57, 78, 76));
    if new_land && let Ok(district) = s.district() {
        for road in &district.roads {
            let mut line: Vec<_> = road.points.iter().copied().map(world).collect();
            line.extend(line.first().copied());
            for (width, c) in [
                (road.width() + 2. * s.sidewalk, Color32::from_gray(121)),
                (road.width(), Color32::from_gray(54)),
                (0.25, Color32::from_gray(177)),
            ] {
                painter.line(line.clone(), Stroke::new((width * scale).max(0.5), c));
            }
        }
    }
    let hover = response.hover_pos();
    let mut over = None;
    let road_width = doctor_toolkit::level::new_district::Street::new(Vec::new()).width();
    for lot in &plan.lots {
        let [lo, hi] = lot.bounds();
        let bounds = Rect::from_two_pos(world(lo), world(hi));
        let pinned = s.pins.iter().any(|p| p.id == lot.id);
        let hit = hover.is_some_and(|p| bounds.contains(p));
        if hit {
            over = Some(lot);
        }
        let edge = if group.contains(&lot.id) {
            Stroke::new(2., Color32::from_rgb(190, 215, 255))
        } else if *selected == Some(lot.id) || hit {
            Stroke::new(2., Color32::WHITE)
        } else if pinned {
            Stroke::new(2., PIN)
        } else {
            Stroke::new(0.75, BACKGROUND)
        };
        painter.rect(
            bounds,
            1.,
            colour(lot).gamma_multiply(0.52),
            edge,
            StrokeKind::Outside,
        );
        let [px, _, pz] = lot.position;
        let [dx, dz] = lot.facing.direction();
        let width = lot.building.width;
        let depth = lot.building.depth;
        let size = vec2(
            dz.abs() * width + dx.abs() * depth,
            dx.abs() * width + dz.abs() * depth,
        ) * scale;
        let body = Rect::from_center_size(world([px, pz]), size);
        painter.rect_filled(
            body,
            1.,
            if lot.usage().active_at(hour) {
                colour(lot)
            } else {
                colour(lot).gamma_multiply(0.35)
            },
        );
        let [ex, _, ez] = lot.entrance();
        let to = |p: f32, dir: f32, lo: f32, len: f32| {
            let inset = s.sidewalk * 1.5 + road_width;
            if dir == 0. {
                p
            } else if dir > 0. {
                lo + len - inset
            } else {
                lo + inset
            }
        };
        let start = world([ex, ez]);
        let end = world([to(ex, dx, x, w), to(ez, dz, z, d)]);
        painter.line_segment(
            [start, end],
            Stroke::new(
                (lot.building.door * scale).max(1.),
                Color32::from_white_alpha(85),
            ),
        );
        painter.circle_filled(start, 2.5, Color32::WHITE);
        let exit = lot.exit().map(|[a, _, b]| world([a, b]));
        if let Some(p) = exit {
            painter.circle_filled(p, 2.5, Color32::LIGHT_RED);
        }
        let label = painter.layout_no_wrap(lot.id.to_string(), FontId::monospace(11.), BACKGROUND);
        let area = Rect::from_center_size(body.center(), label.size());
        if body.shrink(1.).contains_rect(area)
            && !area.expand(4.).contains(start)
            && exit.is_none_or(|p| !area.expand(4.).contains(p))
        {
            painter.galley(area.min, label, BACKGROUND);
        }
    }
    if response.clicked() {
        if ui.input(|i| i.modifiers.shift)
            && let Some(lot) = over
        {
            if !group.insert(lot.id) {
                group.remove(&lot.id);
            }
        } else {
            *selected = over.map(|lot| lot.id);
        }
    }
    if let Some(lot) = over {
        response.on_hover_text(format!(
            "{} · {}",
            super::life::label(lot),
            tr("wizard.block.select")
        ));
    }
}

pub(super) struct Preview {
    pub spec: BlockSpec,
    pub new_land: bool,
    model: Result<(GeometryPreview, usize), String>,
}

impl Preview {
    pub fn new(plan: &BlockPlan, new_land: bool) -> Self {
        Self {
            spec: plan.spec.clone(),
            new_land,
            model: geometry(plan, new_land).map_err(|e| e.to_string()),
        }
    }

    pub fn show(&mut self, ui: &mut Ui) {
        match &mut self.model {
            Ok((view, kib)) => {
                ui.small(trf("wizard.block.estimate", &[("kib", kib)]));
                view.show_plan(ui);
            }
            Err(error) => {
                ui.colored_label(ui.visuals().error_fg_color, &*error);
            }
        }
    }
}

fn transform(lot: &Lot, [a, b, c]: [f32; 3]) -> [f32; 3] {
    let [x, y, z] = lot.position;
    let [dx, dz] = lot.facing.direction();
    [x - a * dz - c * dx, y + b, z + a * dx - c * dz]
}

fn geometry(plan: &BlockPlan, new_land: bool) -> doctor_toolkit::Result<(GeometryPreview, usize)> {
    let mut triangles = Vec::new();
    let mut parts = 0;
    let mut vertices = 0;
    if new_land {
        let street = plan.street_model()?;
        for part in street.parts {
            let name = part
                .material
                .map(|i| street.materials[i].name.as_str())
                .unwrap_or_default();
            let rgb = match name {
                "road" | "queens_parking_asphalt02" | "archie_asphalt02" => [65, 75, 90],
                "grass" | "queens_grass_weedy01" => [118, 147, 87],
                "paving" => [192, 192, 176],
                "cobblestone01" | "queens_cobblestone04" => [164, 151, 129],
                "queens_roadlines_white_01" | "Lit_sign_static_01_white_bright" => [242, 244, 227],
                "LuciousEntVenue_yellowmark" => [249, 190, 57],
                "ship_container_01_green" => [60, 108, 97],
                "ship_container_01_red"
                | "filler_119_v1_awningCloth"
                | "filler_117_v1_brick_01" => [160, 77, 59],
                "business_015_v1_awningCloth" => [76, 113, 159],
                "tree_generic01_trunk" | "counter_wood" | "bench_park_wood01" => [133, 99, 68],
                name if name.starts_with("tree_") || name.starts_with("grass_") => [57, 118, 81],
                _ => [102, 111, 125],
            };
            let mesh = part.geometry;
            vertices += mesh.positions.len();
            triangles.extend(
                mesh.triangles
                    .into_iter()
                    .map(|t| (t.map(|i| mesh.positions[i as usize]), rgb)),
            );
            parts += 1;
        }
    }
    for lot in &plan.lots {
        for part in lot.building.scene()?.parts {
            let c = colour(lot);
            let rgb = if part.name == "decks" {
                [198, 208, 210]
            } else {
                [c.r(), c.g(), c.b()]
            };
            let geometry = part.geometry;
            vertices += geometry.positions.len();
            let points: Vec<_> = geometry
                .positions
                .into_iter()
                .map(|p| transform(lot, p))
                .collect();
            triangles.extend(
                geometry
                    .triangles
                    .into_iter()
                    .map(|t| (t.map(|i| points[i as usize]), rgb)),
            );
            parts += 1;
        }
    }
    // XYZ, normal and UV as f32 and three u32 indices per triangle.
    let kib = (vertices * 32 + triangles.len() * 12).div_ceil(1024);
    Ok((
        GeometryPreview::from_coloured_triangles(plan.spec.id.clone(), parts, triangles),
        kib,
    ))
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::level::block::{Facing, generate};

    #[test]
    fn street_kit_adds_visible_geometry_to_new_land_only() {
        let base = BlockSpec {
            density: 0,
            businesses: 0,
            ..Default::default()
        };
        let bare = generate(&base).unwrap();
        let decorated = generate(&BlockSpec {
            streetscape: Some(doctor_toolkit::level::building::Architecture::Park),
            ..base
        })
        .unwrap();
        let street = decorated.street_model().unwrap();
        assert!(
            !street
                .parts
                .iter()
                .any(|p| p.object.ends_with("@collision"))
        );
        assert!(street.parts.iter().any(|p| p.object == "waterfront"));
        assert!(geometry(&decorated, true).unwrap().1 > geometry(&bare, true).unwrap().1);
        assert_eq!(
            geometry(&decorated, false).unwrap().1,
            geometry(&bare, false).unwrap().1
        );
    }

    #[test]
    fn block_preview_places_the_door_on_the_selected_face() {
        let mut lot = generate(&BlockSpec::default()).unwrap().lots.remove(0);
        for dir in [Facing::North, Facing::South, Facing::East, Facing::West] {
            lot.facing = dir;
            assert_eq!(
                transform(&lot, [0., 0., -lot.building.depth / 2.]),
                lot.entrance()
            );
        }
    }
}
