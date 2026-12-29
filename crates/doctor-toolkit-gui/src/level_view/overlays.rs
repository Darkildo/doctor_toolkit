//! Optional diagnostics in the 3D view. Stream extents, edit marks and
//! links follow scene visibility. World cells are independent of geometry.
mod grids;

use super::{LevelView, Mark, ObjRef, Side, Workspace};
use crate::render::{LineVertex, math::Aabb};
use doctor_toolkit::resource::simgroup::{Guid, SimGroup, Value};
use doctor_toolkit_mods::i18n::tr;
use egui::{Color32, Rect, Vec2};
use std::collections::{BTreeMap, HashSet};

type Color = [u8; 4];
const ZONE: Color = [81, 197, 255, 255];
const STREAM: Color = [74, 200, 155, 255];
const NEW: Color = [210, 242, 69, 255];
/// The amber of what the user changed, as in the lists.
const EDITED: Color = [217, 164, 65, 255];
const WARNING: Color = [236, 139, 87, 255];
/// The blue of what is chosen (`theme::FOCUS`).
const CHOSEN: Color = [61, 139, 253, 255];
/// Frames of chosen objects drawn at once.
const FRAMES: usize = 256;
const LINK: Color = [210, 165, 255, 255];
const LIMIT: usize = 2048;

#[derive(Default, Clone, Copy, PartialEq)]
pub(super) struct Options {
    pub(super) paused: bool,
    pub(super) zones: bool,
    pub(super) streams: bool,
    pub(super) edits: bool,
    pub(super) links: bool,
}

impl Options {
    fn any(self) -> bool {
        self.zones || self.streams || self.edits || self.links
    }
}

#[derive(Default)]
pub(super) struct Layers {
    pub(super) options: Options,
    pub(super) grids: grids::Grids,
    cached: Option<(u64, Options, Side)>,
    pub(super) drawing: Drawing,
    /// Frames of the chosen objects, for the generation of the scene.
    frames: Option<(u64, Vec<LineVertex>)>,
}

#[derive(Default)]
pub(super) struct Drawing {
    pub(super) lines: Vec<LineVertex>,
    zones: usize,
    streams: usize,
    new: usize,
    edited: usize,
    links: usize,
}

impl Drawing {
    fn wire(&mut self, bounds: Aabb, color: Color) {
        let corner = |i: usize| {
            std::array::from_fn(|k| {
                if i & (1 << k) == 0 {
                    bounds.min[k]
                } else {
                    bounds.max[k]
                }
            })
        };
        for bit in [1, 2, 4] {
            for i in (0..8).filter(|i| i & bit == 0) {
                self.lines.push(LineVertex::new(corner(i), color));
                self.lines.push(LineVertex::new(corner(i | bit), color));
            }
        }
    }

    fn clipped(&self) -> bool {
        [self.zones, self.streams, self.new, self.edited, self.links]
            .into_iter()
            .any(|count| count > LIMIT)
    }
}

/// The box of a part in the world, or a small one at its place when it has
/// none; `None`: not a place.
fn part_bounds(local: Option<Aabb>, world: &[f32; 16]) -> Option<Aabb> {
    let mut b = local.map_or(Aabb::EMPTY, |b| b.transformed(world));
    if b.is_empty() {
        let p = [world[12], world[13], world[14]];
        b = Aabb {
            min: p.map(|v| v - 0.2),
            max: p.map(|v| v + 0.2),
        };
    }
    (b.min.iter().chain(&b.max).all(|n| n.is_finite())).then_some(b)
}

/// The corners of a box, a little outside of it: a frame that leaves the
/// object itself in sight.
fn corner_frame(b: &Aabb, out: &mut Vec<LineVertex>) {
    let (min, max) = (b.min.map(|v| v - 0.03), b.max.map(|v| v + 0.03));
    let arm: [f32; 3] = std::array::from_fn(|k| (max[k] - min[k]) * 0.22);
    for corner in 0..8usize {
        let far = |k: usize| corner >> k & 1 == 1;
        let at: [f32; 3] = std::array::from_fn(|k| if far(k) { max[k] } else { min[k] });
        for k in 0..3 {
            let mut end = at;
            end[k] += if far(k) { -arm[k] } else { arm[k] };
            out.push(LineVertex::new(at, CHOSEN));
            out.push(LineVertex::new(end, CHOSEN));
        }
    }
}

impl LevelView {
    /// Frames the chosen objects: in the light of the game they keep their
    /// own colours, and only the gizmo showed which one is chosen.
    pub(super) fn draw_selection(&mut self) {
        if self.filter.selection.is_empty() {
            self.overlays.frames = None;
            return;
        }
        if (self.overlays.frames.as_ref()).is_none_or(|(at, _)| *at != self.generation) {
            let mut boxes: BTreeMap<ObjRef, Aabb> = BTreeMap::new();
            {
                let gpu = self.gpu.as_ref().map(|g| g.lock());
                for &i in &self.visible {
                    let item = &self.items[i];
                    let Some(r) = item.object else { continue };
                    if !self.filter.selection.contains(&r)
                        || boxes.len() >= FRAMES && !boxes.contains_key(&r)
                    {
                        continue;
                    }
                    let mesh = gpu.as_ref().and_then(|g| g.mesh_data(item.mesh));
                    if let Some(b) = part_bounds(mesh.map(|m| m.bounds()), &item.world) {
                        boxes.entry(r).or_insert(Aabb::EMPTY).union(&b);
                    }
                }
            }
            let mut lines = Vec::with_capacity(boxes.len() * 48);
            for b in boxes.values() {
                corner_frame(b, &mut lines);
            }
            self.overlays.frames = Some((self.generation, lines));
        }
        if let Some((_, lines)) = &self.overlays.frames {
            self.scene.overlay_lines.extend_from_slice(lines);
        }
    }

    pub(super) fn layer_options(&mut self, ui: &mut egui::Ui) {
        let o = &mut self.overlays.options;
        let old = *o;
        let collision_changed = ui
            .checkbox(&mut self.show_collision, tr("level.collision"))
            .on_hover_text(tr("level.collision_hint"))
            .changed();
        ui.checkbox(&mut o.zones, tr("level_layers.zones"))
            .on_hover_text(tr("level_layers.zones_hint"));
        ui.checkbox(&mut o.streams, tr("level_layers.streams"))
            .on_hover_text(tr("level_layers.streams_hint"));
        ui.checkbox(&mut o.edits, tr("level_layers.edits"))
            .on_hover_text(tr("level_layers.edits_hint"));
        ui.checkbox(&mut o.links, tr("level_layers.links"))
            .on_hover_text(tr("level_layers.links_hint"));
        if collision_changed || *o != old || !o.any() && !self.show_collision {
            o.paused = false;
        }
        if o.any() || self.show_collision {
            ui.checkbox(&mut o.paused, tr("level_layers.pause"))
                .on_hover_text(tr("level_layers.pause_hint"));
        }
    }

    pub(super) fn draw_layers(&mut self, ws: Option<&Workspace>) {
        let options = self.overlays.options;
        if !options.any() || options.paused {
            if self.overlays.cached.take().is_some() {
                self.overlays.drawing = Drawing::default();
                self.last_render = None;
            }
            return;
        }
        if options.zones {
            self.request_grids(ws);
            if self.overlays.grids.poll() {
                self.overlays.cached = None;
            }
        }
        let key = (self.generation, options, self.side);
        if self.overlays.cached != Some(key) {
            self.overlays.drawing = self.collect_layers(options);
            self.overlays.cached = Some(key);
            self.last_render = None;
        }
        self.scene
            .overlay_lines
            .extend_from_slice(&self.overlays.drawing.lines);
    }

    fn collect_layers(&self, options: Options) -> Drawing {
        let mut drawing = Drawing::default();
        let Some(level) = self.level.as_ref() else {
            return drawing;
        };
        if options.zones {
            let boxes = &self.overlays.grids.cells.bounds;
            drawing.zones = boxes.len();
            for &b in boxes.iter().take(LIMIT) {
                drawing.wire(b, ZONE);
            }
        }
        let edits = options.edits && self.side == Side::Edited;
        let selected = self.filter.selected.filter(|_| options.links);
        if !options.streams && !edits && selected.is_none() {
            return drawing;
        }
        // Keep individual extents for changed objects and link endpoints
        // only. Reuse the renderer's local part bounds, never vertex data.
        let mut objects = BTreeMap::new();
        let mut streams = BTreeMap::new();
        {
            let gpu = self.gpu.as_ref().map(|g| g.lock());
            for &idx in &self.visible {
                let item = &self.items[idx];
                let Some(r) = item.object else { continue };
                let keep = selected.is_some() || edits && self.marks.contains_key(&r);
                if !options.streams && !keep {
                    continue;
                }
                let mesh = gpu.as_ref().and_then(|g| g.mesh_data(item.mesh));
                let Some(b) = part_bounds(mesh.map(|m| m.bounds()), &item.world) else {
                    continue;
                };
                if keep {
                    objects.entry(r).or_insert(Aabb::EMPTY).union(&b);
                }
                if options.streams {
                    let stream = level.groups[r.group].location.stream;
                    streams.entry(stream).or_insert(Aabb::EMPTY).union(&b);
                }
            }
        }
        drawing.streams = streams.len();
        for b in streams.into_values().take(LIMIT) {
            drawing.wire(b, STREAM);
        }
        if edits {
            for (&r, &b) in &objects {
                let (count, color) = match self.mark(r) {
                    Some(Mark::New) => (&mut drawing.new, NEW),
                    Some(Mark::Edited) => (&mut drawing.edited, EDITED),
                    None => continue,
                };
                *count += 1;
                if *count <= LIMIT {
                    // Separate a mark from an otherwise identical stream box.
                    drawing.wire(
                        Aabb {
                            min: b.min.map(|n| n - 0.04),
                            max: b.max.map(|n| n + 0.04),
                        },
                        color,
                    );
                }
            }
        }
        if let Some(primary) = selected
            && let Some(from) = objects.get(&primary)
        {
            let group = &level.groups[primary.group].group;
            let source = group.objects[primary.object].guid;
            let outgoing: HashSet<_> = links(group, primary).collect();
            for (r, target) in &objects {
                if r == &primary {
                    continue;
                }
                let other = &level.groups[r.group].group;
                if outgoing.contains(&other.objects[r.object].guid)
                    || links(other, *r).any(|g| g == source)
                {
                    drawing.links += 1;
                    if drawing.links <= LIMIT {
                        drawing.lines.push(LineVertex::new(from.center(), LINK));
                        drawing.lines.push(LineVertex::new(target.center(), LINK));
                    }
                }
            }
        }
        drawing
    }
}

fn links(group: &SimGroup, r: ObjRef) -> impl Iterator<Item = Guid> + '_ {
    let object = &group.objects[r.object];
    object
        .links
        .iter()
        .copied()
        .chain(
            group
                .object_packets(object)
                .flat_map(|packet| &packet.attrs)
                .filter_map(|attr| {
                    if let Value::Guid(id) = &attr.value {
                        Some(*id)
                    } else {
                        None
                    }
                }),
        )
        .filter(|id| id.0 != [0; 16])
}

impl LevelView {
    // Keep the legend in screen space, clear of the tools and stats at
    // top left. Counts refer to filtered objects, before frustum culling.
    pub(super) fn layer_legend(&self, ui: &egui::Ui, rect: Rect) {
        let o = self.overlays.options;
        if !self.show_collision && !o.any() {
            return;
        }
        let mut rows = Vec::new();
        let mut row = |color: Color, key: &str, count: Option<usize>| {
            let name = tr(key);
            let text = count.map_or_else(|| name.to_owned(), |v| format!("{name}  {v}"));
            rows.push((
                Color32::from_rgba_unmultiplied(color[0], color[1], color[2], color[3]),
                text,
            ));
        };
        let d = &self.overlays.drawing;
        if o.paused {
            row([220; 4], "level_layers.pause", None);
        } else {
            if self.show_collision {
                row(crate::collision_view::COLOR, "level_layers.collider", None);
            }
            if o.zones {
                let grids = &self.overlays.grids;
                if grids.loading() {
                    row(ZONE, "level_layers.reading", None);
                } else {
                    row(ZONE, "level_layers.zones", Some(d.zones));
                    if grids.cells.errors > 0 {
                        row(
                            WARNING,
                            "level_layers.read_errors",
                            Some(grids.cells.errors),
                        );
                    }
                }
            }
            if o.streams {
                row(STREAM, "level_layers.streams", Some(d.streams));
            }
            if o.edits {
                row(NEW, "level_layers.new", Some(d.new));
                row(EDITED, "level_layers.edited", Some(d.edited));
            }
            if o.links {
                row(LINK, "level_layers.links", Some(d.links));
            }
            if d.clipped() {
                row(WARNING, "level_layers.limited", None);
            }
        }
        let painter = ui.painter_at(rect);
        let mut text = egui::text::LayoutJob::default();
        for (index, (color, label)) in rows.iter().enumerate() {
            if index > 0 {
                text.append("\n", 0., Default::default());
            }
            text.append(
                "■  ",
                0.,
                egui::TextFormat::simple(egui::FontId::proportional(12.), *color),
            );
            text.append(
                label,
                0.,
                egui::TextFormat::simple(egui::FontId::proportional(12.), Color32::WHITE),
            );
        }
        let galley = painter.layout_job(text);
        let at = rect.left_bottom() + Vec2::new(12., -12. - galley.size().y);
        painter.rect_filled(
            Rect::from_min_size(at, galley.size()).expand(5.),
            4.,
            Color32::from_black_alpha(185),
        );
        painter.galley(at, galley, Color32::WHITE);
    }
}

impl Layers {
    pub(super) fn invalidate(&mut self) {
        self.grids = grids::Grids::default();
        self.cached = None;
        self.frames = None;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_frame_has_the_corners_of_the_box_and_leaves_its_middle_open() {
        let b = Aabb {
            min: [0.; 3],
            max: [10., 2., 4.],
        };
        let mut lines = Vec::new();
        corner_frame(&b, &mut lines);
        assert_eq!(lines.len(), 8 * 3 * 2);
        for line in lines.chunks(2) {
            assert!(line.iter().all(|v| v.color == CHOSEN));
            let long: f32 = (0..3)
                .map(|k| (line[0].position[k] - line[1].position[k]).abs() / (b.max[k] - b.min[k]))
                .sum();
            assert!((0.15..0.3).contains(&long), "{long}");
        }
    }

    #[test]
    fn a_part_without_a_mesh_has_a_small_box_at_its_place() {
        let mut world = [0.; 16];
        world[12..15].copy_from_slice(&[3., 4., 5.]);
        let b = part_bounds(None, &world).unwrap();
        assert!(b.min[0] < 3. && b.max[0] > 3. && b.max[1] - b.min[1] < 1.);
        world[13] = f32::NAN;
        assert!(part_bounds(None, &world).is_none());
    }
}
