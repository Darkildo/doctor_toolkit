//! Shared graph picker for the district and block wizards.
use crate::app::{
    BrowserApp,
    tasks::{Ended, Later, Touches},
};
use doctor_toolkit::level::new_district::{
    DistrictPlan,
    connections::{self, MAX_LINKS, Options, Site, Support},
};
use doctor_toolkit::resource::graph::road::Connection;
use doctor_toolkit_mods::i18n::{tr, trf};
use egui::{RichText, Ui};

#[derive(Default)]
pub(super) struct Picker {
    pending: Option<Later<(DistrictPlan, Options)>>,
    ready: Option<(DistrictPlan, Options)>,
    pedestrians: bool,
    choice: usize,
    error: Option<String>,
    reset: bool,
}

fn same_site(a: &DistrictPlan, b: &DistrictPlan) -> bool {
    a.level == b.level
        && a.land == b.land
        && a.model == b.model
        && a.roads == b.roads
        && a.walks == b.walks
}

pub(super) fn summary(links: &[Connection]) -> String {
    if links.is_empty() {
        tr("wizard.block.isolated").to_owned()
    } else {
        trf("wizard.join.count", &[("n", &links.len())])
    }
}

fn label(c: &Connection) -> String {
    let key = c.graph.split(':').next().unwrap_or(&c.graph);
    let node = c.node.map_or("≈".to_owned(), |n| n.to_string());
    format!("({:.1}, {:.1}) ↔ {key} #{node}", c.point[0], c.point[2])
}

impl Picker {
    pub(super) fn invalidate(&mut self, links: &mut Vec<Connection>) {
        self.reset |= !links.is_empty();
        links.clear();
        self.ready = None;
        self.error = None;
    }

    pub(super) fn geometry_changed(&mut self, before: &DistrictPlan, after: &mut DistrictPlan) {
        if before.connect == after.connect && !same_site(before, after) {
            self.invalidate(&mut after.connect);
        }
    }

    fn start(&mut self, app: &mut BrowserApp, plan: DistrictPlan) -> Result<(), String> {
        let game = app.game.clone().ok_or(tr("edits.no_game"))?;
        let index = app.index.clone().ok_or(tr("edits.no_game"))?;
        let ws = match &app.workspace {
            Some(ws) => ws.reader(),
            None => app.workspace_for_reading()?,
        };
        let (tx, later) = Later::channel();
        if !app.run_task(
            tr("wizard.join.scan").to_owned(),
            Touches::Nothing,
            move || {
                let found = connections::scan(&game, &index, &ws, &plan)?;
                Ok((plan, found))
            },
            move |_, ended| {
                let _ = tx.send(ended);
            },
        ) {
            return Err(tr("status.wait_for_job").to_owned());
        }
        self.ready = None;
        self.choice = 0;
        self.reset = false;
        self.pending = Some(later);
        Ok(())
    }

    pub(super) fn ui(&mut self, ui: &mut Ui, app: &mut BrowserApp, plan: &mut DistrictPlan) {
        ui.separator();
        ui.strong(tr("wizard.join.title"));
        if self.reset {
            ui.colored_label(ui.visuals().warn_fg_color, tr("wizard.join.reset"));
        }
        if let Some(done) = Later::take(&mut self.pending) {
            match done {
                Ended::Done((asked, found)) if same_site(&asked, plan) => {
                    self.pedestrians = found.cars.is_empty();
                    self.ready = Some((asked, found));
                }
                Ended::Failed(e) => self.error = Some(e),
                _ => {}
            }
        }
        let mut remove = None;
        for (i, c) in plan.connect.iter().enumerate() {
            ui.horizontal_wrapped(|ui| {
                if ui.small_button(tr("wizard.join.remove")).clicked() {
                    remove = Some(i);
                }
                ui.label(label(c)).on_hover_text(&c.graph);
            });
        }
        if let Some(i) = remove {
            plan.connect.remove(i);
        }
        if plan.roads.is_empty() && plan.walks.is_empty() {
            return;
        }
        ui.small(tr("wizard.district.connect_note"));
        ui.horizontal_wrapped(|ui| {
            if ui
                .add_enabled(
                    app.can_start_task() && self.pending.is_none(),
                    egui::Button::new(tr("wizard.join.scan")),
                )
                .clicked()
            {
                self.error = self.start(app, plan.clone()).err();
            }
            if self.pending.is_some() {
                ui.spinner();
            }
            ui.label(summary(&plan.connect));
        });
        if let Some(error) = &self.error {
            ui.colored_label(ui.visuals().error_fg_color, error);
        }
        let Some((scanned, found)) = &self.ready else {
            return;
        };
        if !same_site(scanned, plan) {
            return;
        }
        ui.horizontal(|ui| {
            for (p, key) in [(false, "wizard.join.cars"), (true, "wizard.join.people")] {
                if ui
                    .selectable_value(&mut self.pedestrians, p, tr(key))
                    .changed()
                {
                    self.choice = 0;
                }
            }
        });
        let sites = if self.pedestrians {
            &found.people
        } else {
            &found.cars
        };
        if sites.is_empty() {
            ui.label(tr("wizard.join.none"));
            return;
        }
        ui.small(tr("wizard.join.map"));
        map(ui, plan, sites, &mut self.choice);
        let text = |site: &Site| {
            format!(
                "{:.1} m · #{} {}",
                site.length,
                site.from,
                label(&site.connection)
            )
        };
        egui::ComboBox::from_id_salt("city-site")
            .selected_text(text(&sites[self.choice]))
            .show_ui(ui, |ui| {
                for (i, site) in sites.iter().enumerate() {
                    ui.selectable_value(&mut self.choice, i, text(site));
                }
            });
        let site = &sites[self.choice];
        let [x, y, z] = site.target;
        let delta = y - site.connection.point[1];
        ui.label(
            RichText::new(format!("X {x:.1}   Y {y:.1}   Z {z:.1}   ΔY {delta:+.1} m")).monospace(),
        );
        if site.restricted {
            ui.colored_label(ui.visuals().warn_fg_color, tr("wizard.join.restricted"));
        }
        match site.support {
            Support::TooFar => {
                ui.colored_label(ui.visuals().error_fg_color, tr("wizard.join.far"));
            }
            Support::Gap([x, _, z]) => {
                ui.colored_label(
                    ui.visuals().warn_fg_color,
                    trf(
                        "wizard.join.gap",
                        &[("x", &format!("{x:.1}")), ("z", &format!("{z:.1}"))],
                    ),
                );
            }
            Support::Sampled => {
                ui.small(tr("wizard.join.sampled"));
                let add =
                    plan.connect.len() < MAX_LINKS && !plan.connect.contains(&site.connection);
                if ui
                    .add_enabled(add, egui::Button::new(tr("wizard.join.add")))
                    .clicked()
                {
                    plan.connect.push(site.connection.clone());
                }
            }
        }
    }
}

// Same orientation as the district canvas. Frame the junction, not the
// whole island, so close candidates can be selected on the map.
fn map(ui: &mut Ui, plan: &DistrictPlan, sites: &[Site], choice: &mut usize) {
    use egui::{Color32, Rect, Sense, vec2};
    let (response, p) = ui.allocate_painter(vec2(ui.available_width(), 166.), Sense::click());
    let rect = response.rect;
    let mut bounds = Rect::NOTHING;
    for site in sites {
        for [x, _, z] in [site.connection.point, site.target] {
            bounds.extend_with(egui::pos2(x, z));
        }
    }
    let scale = (rect.shrink(14.).size() / bounds.size().max(vec2(24., 24.)))
        .min_elem()
        .max(0.001);
    let at = |[x, z]: [f32; 2]| rect.center() - (egui::pos2(x, z) - bounds.center()) * scale;
    let node = |[x, _, z]: [f32; 3]| at([x, z]);
    p.rect_filled(rect, 4., Color32::from_rgb(28, 44, 62));
    for part in &plan.land {
        p.rect_filled(
            Rect::from_two_pos(at(part.min), at(part.max)),
            0.,
            Color32::from_rgb(55, 80, 74),
        );
    }
    for (points, closed, w) in plan
        .roads
        .iter()
        .map(|r| (&r.points, r.closed, r.width()))
        .chain(plan.walks.iter().map(|w| (&w.points, w.closed, 1.5)))
    {
        for (a, b) in points
            .iter()
            .zip(points.iter().cycle().skip(1))
            .take(if closed {
                points.len()
            } else {
                points.len().saturating_sub(1)
            })
        {
            p.line_segment(
                [at(*a), at(*b)],
                ((scale * w).clamp(1., 16.), Color32::from_gray(116)),
            );
        }
    }
    let hovered = response.hover_pos().and_then(|pos| {
        sites
            .iter()
            .enumerate()
            .map(|(i, s)| (i, node(s.target).distance(pos)))
            .filter(|(_, d)| *d < 10.)
            .min_by(|a, b| a.1.total_cmp(&b.1))
            .map(|(i, _)| i)
    });
    if response.clicked()
        && let Some(i) = hovered
    {
        *choice = i;
    }
    for (i, s) in sites.iter().enumerate() {
        let c = if s.support == Support::Sampled {
            Color32::from_rgb(99, 213, 167)
        } else {
            Color32::from_rgb(255, 182, 89)
        };
        let from = node(s.connection.point);
        let to = node(s.target);
        if i == *choice || Some(i) == hovered || plan.connect.contains(&s.connection) {
            p.line_segment([from, to], (if i == *choice { 2.5 } else { 1. }, c));
            p.circle_filled(from, 3., Color32::WHITE);
            if let Support::Gap(point) = s.support {
                p.circle_filled(node(point), 4., Color32::LIGHT_RED);
            }
        }
        p.circle_filled(to, 3.5, c);
    }
    p.circle_stroke(node(sites[*choice].target), 7., (1.5, Color32::WHITE));
    if let Some(i) = hovered {
        response
            .on_hover_cursor(egui::CursorIcon::PointingHand)
            .on_hover_text(label(&sites[i].connection));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use doctor_toolkit::level::block::BlockSpec;

    #[test]
    fn only_a_geometry_change_resets_city_endpoints() {
        let mut picker = Picker::default();
        let mut before = BlockSpec::default().district().unwrap();
        before.connect.push(Connection {
            point: [0.; 3],
            graph: "sample".to_owned(),
            node: Some(1),
        });
        let mut after = before.clone();
        after.lod = Some("medium".to_owned());
        picker.geometry_changed(&before, &mut after);
        assert_eq!(before.connect, after.connect);
        after.roads[0].points[0][0] += 1.;
        picker.geometry_changed(&before, &mut after);
        assert!(after.connect.is_empty() && picker.reset);
    }
}
