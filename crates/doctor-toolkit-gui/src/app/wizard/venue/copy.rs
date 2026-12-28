//! Fast path through the existing venue wizard. Keep the host/strategy
//! creation around copy_zone, so capturing the copy never awards the source.
use super::{BrowserApp, NewVenue, VenuePattern, reading, tr, trf};
use doctor_toolkit::level::{Location, TYPE_SIMGROUP, edit, new_venue, world_grid};
use doctor_toolkit::resource::wgi;
use egui::Color32;
use std::collections::{BTreeSet, HashSet};

const OUTSIDE: Color32 = Color32::from_rgb(240, 175, 65);
const INSIDE: Color32 = Color32::from_rgb(97, 192, 255);
const DOOR: Color32 = Color32::from_rgb(109, 230, 158);
type Point = [f32; 3];

struct Cell {
    lo: Point,
    hi: Point,
    colour: Color32,
}

#[derive(Default)]
pub(super) struct CopyPlace {
    pub enabled: bool,
    pub stem: String,
    pub preview: Option<Preview>,
}

pub(super) struct Preview {
    pub revision: u64,
    pub number: i32,
    pub zones: Vec<String>,
    cells: Vec<Cell>,
    points: Vec<(Point, Color32)>,
    missing: usize,
}

impl Preview {
    fn read(app: &BrowserApp, p: &VenuePattern) -> Result<Self, String> {
        reading(app, |game, index, ws| {
            let grids = world_grid::level_grids(game, ws, &p.level)?;
            let mut cells = Vec::new();
            let mut zones: BTreeSet<_> = p.streams.iter().cloned().collect();
            let mut own = HashSet::new();
            let mut interior = HashSet::new();
            for name in &p.streams {
                let Some(s) = game.find_stream(name) else {
                    continue;
                };
                own.insert(s);
                let hash = world_grid::stream_hash(game, ws, name)?;
                let Some(cell) = grids
                    .iter()
                    .find_map(|g| g.grid.find_cell(hash).map(|k| &g.grid.cells[k]))
                    .filter(|c| c.has_box())
                else {
                    continue;
                };
                let inside = cell.lod_mask & wgi::lod::INTERIOR != 0;
                if inside {
                    interior.insert(s);
                }
                cells.push(Cell {
                    lo: std::array::from_fn(|i| cell.box_min[i]),
                    hi: std::array::from_fn(|i| cell.box_max[i]),
                    colour: if inside { INSIDE } else { OUTSIDE },
                });
            }
            // Shared district groups contribute just the objects listed
            // by the copier. Don't show the whole district as a copy.
            let mut extra = HashSet::new();
            for address in &p.objects {
                let (name, r, n) = doctor_toolkit::level::copy_zone::parse_object(address)?;
                if let Some(s) = game.find_stream(&name) {
                    zones.insert(name);
                    extra.insert((s, r, n));
                }
            }
            let mut points = Vec::new();
            let shared: HashSet<_> = extra.iter().map(|&(s, r, _)| (s, r)).collect();
            for entry in index
                .entries
                .iter()
                .filter(|e| e.header.type_id == TYPE_SIMGROUP)
            {
                let (s, r) = (entry.stream as usize, entry.resource as usize);
                if !own.contains(&s) && !shared.contains(&(s, r)) {
                    continue;
                }
                let g = edit::current_group(
                    game,
                    ws,
                    Location {
                        stream: s,
                        resource: r,
                    },
                )?;
                for (n, obj) in g.objects.iter().enumerate() {
                    if !own.contains(&s) && !extra.contains(&(s, r, n)) {
                        continue;
                    }
                    let Some(m) = g.transform(obj) else { continue };
                    let at = [m[3][0], m[3][1], m[3][2]];
                    if !at.iter().all(|v| v.is_finite()) {
                        continue;
                    }
                    let door = g
                        .object_packets(obj)
                        .any(|p| p.class.0 == doctor_toolkit::hash::sdbm(b"door"));
                    points.push((
                        at,
                        if door {
                            DOOR
                        } else if interior.contains(&s) {
                            INSIDE
                        } else {
                            OUTSIDE
                        },
                    ));
                }
            }
            Ok(Self {
                revision: ws.manifest().revision,
                number: new_venue::free_id(game, ws)?,
                zones: zones.into_iter().collect(),
                missing: p.streams.len() - cells.len(),
                cells,
                points,
            })
        })
    }

    pub fn draw(&self, view: &crate::level_view::LevelView, ui: &egui::Ui, delta: Point) {
        let moved = |p: Point| std::array::from_fn(|i| p[i] + delta[i]);
        for cell in &self.cells {
            view.draw_zone_box(ui, moved(cell.lo), moved(cell.hi), cell.colour);
        }
        view.draw_zone_points(ui, self.points.iter().map(|&(p, c)| (moved(p), c)));
    }

    fn legend(&self, ui: &mut egui::Ui) {
        ui.horizontal_wrapped(|ui| {
            ui.colored_label(OUTSIDE, tr("wizard.venue.outside"));
            ui.colored_label(INSIDE, tr("wizard.venue.inside"));
            ui.colored_label(DOOR, tr("wizard.venue.doors"));
            ui.small(tr("wizard.venue.box_note"));
            if self.missing > 0 {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    trf("wizard.venue.no_box", &[("n", &self.missing)]),
                );
            }
        });
    }
}

impl NewVenue {
    pub(super) fn prepare_copy(&mut self, app: &BrowserApp) -> Result<(), String> {
        if let Some(old) = &self.copy.preview
            && app
                .workspace
                .as_ref()
                .map_or(0, |ws| ws.manifest().revision)
                != old.revision
        {
            self.patterns = None;
            self.read_patterns(app);
        }
        let pattern = self.pattern().ok_or(tr("wizard.venue.need_pattern"))?;
        if !pattern.problems.is_empty() {
            return Err(pattern.problems.join("; "));
        }
        let preview = Preview::read(app, pattern)?;
        if self.name.trim().is_empty() {
            self.name = trf("wizard.venue.copy_name", &[("id", &pattern.id)]);
        }
        self.copy.preview = Some(preview);
        Ok(())
    }

    pub(super) fn copy_stream(&self) -> Result<Option<String>, String> {
        let stem = self.copy.stem.trim();
        if stem.is_empty() {
            return Ok(None);
        }
        if stem.len() > 48
            || !stem
                .bytes()
                .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'_')
        {
            return Err(tr("wizard.venue.bad_stem").into());
        }
        Ok(Some(format!("{}/new/{stem}", self.city)))
    }

    pub(super) fn copy_settings(&mut self, ui: &mut egui::Ui) {
        egui::ScrollArea::vertical().show(ui, |ui| {
            ui.label(tr("wizard.venue.name"));
            ui.add(doctor_toolkit_mods::theme::line_edit(&mut self.name));
            ui.label(tr("wizard.venue.stream"));
            ui.add(
                doctor_toolkit_mods::theme::line_edit(&mut self.copy.stem)
                    .hint_text(tr("wizard.venue.automatic")),
            );
            let Some(preview) = &self.copy.preview else {
                return;
            };
            let Some(pattern) = self.pattern() else {
                return;
            };
            ui.label(trf(
                "wizard.venue.copy_links",
                &[("id", &preview.number), ("n", &pattern.objects.len())],
            ));
            for stream in &pattern.streams {
                ui.monospace(stream);
            }
            ui.collapsing(tr("wizard.venue.attachments"), |ui| {
                for address in &pattern.objects {
                    ui.monospace(address);
                }
                if let Some(marker) = &pattern.marker {
                    ui.monospace(marker);
                }
            });
            ui.small(tr("wizard.venue.copy_help"));
        });
    }

    pub(super) fn copy_place(&self, ui: &mut egui::Ui, app: &mut BrowserApp) {
        let Some(preview) = &self.copy.preview else {
            return;
        };
        let Some(pattern) = self.pattern() else {
            return;
        };
        ui.horizontal_wrapped(|ui| {
            if ui.button(tr("wizard.venue.load_source")).clicked()
                && let (Some(level), Some(game)) =
                    (app.levels.get_mut(&self.level), app.game.as_ref())
            {
                level.load_streams(preview.zones.iter().filter_map(|s| game.find_stream(s)));
                level.look_at_spot(pattern.entrance, super::SPOT_DISTANCE);
            }
            if let Some(delta) = self.offset() {
                ui.monospace(format!(
                    "Δ XYZ  {:+.2}  {:+.2}  {:+.2} m",
                    delta[0], delta[1], delta[2]
                ));
            }
        });
        preview.legend(ui);
    }

    pub(super) fn offset(&self) -> Option<Point> {
        let old = self.pattern()?.entrance;
        let new = self.entrance?;
        Some(std::array::from_fn(|i| new[i] - old[i]))
    }
}
