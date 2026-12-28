//! Focused neighbourhoods of the exact selected placement or all aliases.
//! A bounded page on each side keeps common textures and global materials
//! legible without discarding edges or choosing an arbitrary ID variant.

use std::collections::HashSet;

use doctor_toolkit::asset_catalog::Placement;
use doctor_toolkit::navigation::index::Coverage;
use egui::Color32;

use super::*;
use crate::node_graph::{
    ANY, Badge, Graph, GraphEvent, GraphView, Node, NodeId, Pin, Wire, WireStyle, layered,
};

const PAGE: usize = 5;
const ROOT: NodeId = NodeId(0);
const IN: Color32 = Color32::from_rgb(50, 105, 127);
const OUT: Color32 = Color32::from_rgb(99, 83, 149);
const MISSING: Color32 = Color32::from_rgb(143, 81, 39);

struct Link {
    source: bool,
    placement: ResourceKey,
    key: Option<ResourceKey>,
    name: String,
    label: String,
    search: String,
}

#[derive(Default)]
pub(super) struct Panel {
    pub visible: bool,
    pub coverage: Coverage,
    missing: usize,
    matches: usize,
    pub changed: HashSet<ResourceKey>,
    anchor: Option<(usize, usize, bool)>,
    all: bool,
    filter: String,
    direction: Direction,
    page: usize,
    pages: usize,
    links: Vec<Link>,
    shown: Vec<usize>,
    view: GraphView,
    graph: Graph,
}

#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Direction {
    #[default]
    Both,
    Uses,
    Users,
    Missing,
}

fn short(value: &str) -> String {
    if value.chars().count() > 25 {
        format!("{}…", value.chars().take(24).collect::<String>())
    } else {
        value.to_owned()
    }
}

fn placement_keys(p: &Placement) -> impl Iterator<Item = &ResourceKey> {
    std::iter::once(&p.key).chain(&p.companions)
}

impl Panel {
    fn collect(&mut self, selection: &Selection, catalog: &Catalog, nav: &GameIndex) {
        let group = &catalog.groups[selection.group];
        let keys = group
            .placements
            .iter()
            .enumerate()
            .filter(|(i, _)| self.all || *i == selection.placement)
            .flat_map(|(_, p)| placement_keys(p));
        let paths = nav.dependencies(keys);
        self.missing = paths.missing.len();
        self.links = paths
            .links
            .into_iter()
            .map(|edge| {
                let placement = nav.key(edge.placement);
                let key = edge.other.map(|id| nav.key(id));
                let name = edge
                    .other
                    .map_or_else(|| edge.reference.target.describe(), |id| nav.label(id));
                let label = edge.reference.label.clone();
                let search = format!(
                    "{name} {label} {placement} {}",
                    key.as_ref().map(ToString::to_string).unwrap_or_default()
                )
                .to_lowercase();
                Link {
                    source: edge.incoming,
                    placement,
                    key,
                    name,
                    label,
                    search,
                }
            })
            .collect();
    }

    fn badge(&self, node: &mut Node, changed: bool) {
        if changed {
            node.badges.push(Badge {
                text: "*".into(),
                color: Color32::LIGHT_GREEN,
                tooltip: tr("unique.graph_changed").into(),
            });
        }
    }

    fn rebuild(&mut self, current: &Placement, name: &str) {
        let query = self.filter.to_lowercase();
        let mut sides = [Vec::new(), Vec::new()];
        for (i, link) in self.links.iter().enumerate() {
            let allowed = match self.direction {
                Direction::Both => true,
                Direction::Users => link.source,
                Direction::Uses => !link.source,
                Direction::Missing => link.key.is_none(),
            };
            if allowed
                && query
                    .split_whitespace()
                    .all(|word| link.search.contains(word))
            {
                sides[usize::from(link.source)].push(i);
            }
        }
        self.matches = sides[0].len() + sides[1].len();
        self.pages = sides
            .iter()
            .map(|v| v.len().div_ceil(PAGE))
            .max()
            .unwrap_or_default()
            .max(1);
        self.page = self.page.min(self.pages - 1);
        self.shown = sides
            .into_iter()
            .flat_map(|side| side.into_iter().skip(self.page * PAGE).take(PAGE))
            .collect();
        self.graph = Graph::default();
        let mut root = Node::new(ROOT, short(name));
        root.header_color = Color32::from_rgb(55, 119, 89);
        root.subtitle = short(&current.key.stream);
        root.lines.push(format!("{:08x}", current.key.name_id()));
        self.badge(
            &mut root,
            placement_keys(current).any(|k| self.changed.contains(k)),
        );
        for (at, &i) in self.shown.iter().enumerate() {
            let link = &self.links[i];
            let id = NodeId(at as u64 + 1);
            let mut node = Node::new(id, short(&link.name));
            if let Some(key) = &link.key {
                node.header_color = if link.source { IN } else { OUT };
                node.subtitle = format!("{} · {:08x}", key.type_name(), key.name_id());
                node.lines.push(short(&key.stream));
                self.badge(&mut node, self.changed.contains(key));
            } else {
                node.header_color = MISSING;
                node.subtitle = tr("unique.graph_missing").into();
            }
            if self.all {
                node.lines
                    .push(format!("↔ {}", short(&link.placement.stream)));
            }
            let pin = Pin::new(short(&link.label), ANY)
                .tooltip(format!("{} · {}", link.label, link.placement));
            let mut wire = if link.source {
                node.outputs.push(pin);
                let idx = root.inputs.len();
                root.inputs.push(Pin::new("", ANY));
                Wire::new((id, 0), (ROOT, idx))
            } else {
                node.inputs.push(pin);
                let idx = root.outputs.len();
                root.outputs.push(Pin::new("", ANY));
                Wire::new((ROOT, idx), (id, 0))
            };
            wire.label = Some(link.label.clone());
            wire.color = node.header_color.gamma_multiply(1.45);
            if link.key.is_none() {
                wire.style = WireStyle::Dashed;
            }
            self.graph.nodes.push(node);
            self.graph.wires.push(wire);
        }
        self.graph.nodes.push(root);
        let pos = layered(&self.graph, None, &Default::default());
        for node in &mut self.graph.nodes {
            node.pos = pos[&node.id];
        }
        self.view = GraphView::default();
        self.view.can_connect = Some(Box::new(|_, _, _| false));
        self.view.show_minimap = false;
        self.view.frame_all();
    }

    fn link(&self, id: NodeId) -> Option<&Link> {
        let i = (id.0 as usize).checked_sub(1)?;
        self.links.get(*self.shown.get(i)?)
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        selection: &Selection,
        catalog: &Catalog,
        nav: &GameIndex,
        name: &str,
    ) -> Option<Action> {
        let group = &catalog.groups[selection.group];
        let current = &group.placements[selection.placement];
        let mut action = None;
        let mut changed = false;
        ui.horizontal_wrapped(|ui| {
            for (direction, label) in [
                (Direction::Both, "unique.graph_all"),
                (Direction::Users, "unique.used_by"),
                (Direction::Uses, "unique.uses"),
                (Direction::Missing, "unique.graph_missing"),
            ] {
                changed |= ui
                    .selectable_value(&mut self.direction, direction, tr(label))
                    .changed();
            }
            if group.placements.len() > 1 {
                ui.checkbox(&mut self.all, tr("unique.graph_aliases"));
                if !self.all {
                    egui::ComboBox::from_id_salt("dependency_placement")
                        .selected_text(format!(
                            "{}/{}",
                            selection.placement + 1,
                            group.placements.len()
                        ))
                        .show_ui(ui, |ui| {
                            for (i, p) in group.placements.iter().enumerate() {
                                if ui
                                    .selectable_label(i == selection.placement, p.key.to_string())
                                    .clicked()
                                    && i != selection.placement
                                {
                                    action = Some(Action::Jump(p.key.clone()));
                                }
                            }
                        });
                }
            }
        });
        let anchor = (selection.group, selection.placement, self.all);
        if self.anchor != Some(anchor) {
            self.collect(selection, catalog, nav);
            self.anchor = Some(anchor);
            changed = true;
        }
        let mut redraw = false;
        ui.horizontal_wrapped(|ui| {
            changed |= ui
                .add(
                    doctor_toolkit_mods::theme::line_edit(&mut self.filter)
                        .desired_width(185.)
                        .hint_text(tr("unique.graph_filter")),
                )
                .changed();
            if self.pages > 1 {
                if ui
                    .add_enabled(self.page > 0, egui::Button::new("◀"))
                    .clicked()
                {
                    self.page -= 1;
                    redraw = true;
                }
                ui.label(format!("{}/{}", self.page + 1, self.pages));
                if ui
                    .add_enabled(self.page + 1 < self.pages, egui::Button::new("▶"))
                    .clicked()
                {
                    self.page += 1;
                    redraw = true;
                }
            }
            if ui.button(tr("unique.graph_fit")).clicked() {
                self.view.frame_all();
            }
        });
        if changed {
            self.page = 0;
        }
        if changed || redraw {
            self.rebuild(current, name);
        }
        let c = self.coverage;
        ui.horizontal_wrapped(|ui| {
            ui.label(trf(
                "dependency_view.matches",
                &[("n", &self.matches), ("total", &self.links.len())],
            ));
            let gaps = c.unreadable_streams
                + c.unreadable_records
                + c.unscanned_records
                + c.unresolved
                + self.missing;
            if gaps != 0 {
                ui.colored_label(ui.visuals().warn_fg_color, tr("dependency_view.partial"))
                    .on_hover_text(trf(
                        "dependency_view.coverage",
                        &[
                            ("streams", &c.unreadable_streams),
                            ("records", &c.unreadable_records),
                            ("unscanned", &c.unscanned_records),
                            ("unresolved", &c.unresolved),
                            ("missing", &self.missing),
                        ],
                    ));
            }
        });
        let selected = self
            .view
            .selection()
            .iter()
            .next()
            .and_then(|&id| self.link(id));
        if let Some(link) = selected {
            let target = link
                .key
                .as_ref()
                .map_or_else(|| link.name.clone(), ToString::to_string);
            ui.horizontal(|ui| {
                if self.all
                    && link.placement.stream != current.key.stream
                    && ui.small_button(tr("dependency_view.placement")).clicked()
                {
                    action = Some(Action::Jump(link.placement.clone()));
                }
                if let Some(key) = &link.key
                    && catalog.group_for(key).is_some()
                    && ui.small_button(tr("dependency_view.follow")).clicked()
                {
                    action = Some(Action::Jump(key.clone()));
                }
                let arrow = if link.source { "←" } else { "→" };
                let text = format!("{} · {} {arrow} {target}", link.label, link.placement);
                ui.add(egui::Label::new(&text).truncate())
                    .on_hover_text(&text);
            });
        } else if self.shown.is_empty() {
            ui.weak(tr("asset_db.no_results"));
        } else {
            ui.weak(tr("unique.graph_hint"));
        }
        let response = self.view.show(ui, &mut self.graph, &mut |_, _| {});
        for event in response.events {
            if let GraphEvent::Activate(id) = event
                && let Some(key) = self.link(id).and_then(|l| l.key.as_ref())
                && catalog.group_for(key).is_some()
            {
                return Some(Action::Jump(key.clone()));
            }
        }
        action
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::app::shell_tests::{fixture, frame, seen};
    use doctor_toolkit::testing as mini;
    use doctor_toolkit::workspace::{ResourceEdit, StorageChoice};

    #[test]
    fn graph_follows_exact_links_and_shows_unresolved_workspace_targets() {
        let mut f = fixture("unique-graph-rewire");
        let game = f.app.game.clone().unwrap();
        let stream = game.find_stream(mini::LEVEL).unwrap();
        f.app
            .workspace_mut()
            .unwrap()
            .set_resources(
                &game,
                "Rewire",
                stream,
                &[ResourceEdit {
                    index: mini::MATERIAL,
                    data: mini::material(mini::MATERIAL_NAME, 0xDEADC0DE),
                    storage: StorageChoice::Keep,
                }],
            )
            .unwrap();
        f.app.open_unique_assets(game, None);
        f.wait();
        let browser = f.app.unique_assets.as_mut().unwrap();
        let mat = browser
            .nav
            .key(browser.nav.locate(stream, mini::MATERIAL).unwrap());
        browser.jump(&mat, false);
        browser.graph.visible = true;
        f.frame();
        let output = frame(&f.ctx, &mut f.app, vec![]);
        assert!(!seen(&output, tr("unique.graph")).is_empty());
        let browser = f.app.unique_assets.as_mut().unwrap();
        assert!(browser.graph.changed.contains(&mat));
        assert!(
            browser
                .graph
                .links
                .iter()
                .any(|e| e.key.is_none() && e.search.contains("deadc0de"))
        );
        assert!(!browser.graph.graph.node(ROOT).unwrap().badges.is_empty());
        let mesh = browser
            .graph
            .links
            .iter()
            .find(|e| e.source && e.key.as_ref().is_some_and(|k| k.name_id() == mini::MESH_ID))
            .unwrap()
            .key
            .clone()
            .unwrap();
        browser.graph.direction = Direction::Missing;
        browser.graph.filter = "DEADC0DE".into();
        let s = browser.selection.as_ref().unwrap();
        let current = &browser.catalog.groups[s.group].placements[s.placement];
        browser.graph.rebuild(current, "material");
        assert_eq!(browser.graph.shown.len(), 1);
        assert!(browser.graph.link(NodeId(1)).unwrap().key.is_none());
        browser.jump(&mesh, true);
        assert_eq!(browser.key(), Some(&mesh));
        assert_eq!(browser.back.last(), Some(&mat));
    }
    #[test]
    fn all_placements_keep_their_own_sources_and_filter_by_stream() {
        let mut f = fixture("unique-graph-copies");
        let dir = f.game_dir();
        std::fs::copy(dir.join("gf2/level.str"), dir.join("gf2/other.str")).unwrap();
        f.open(&dir);
        let game = f.app.game.clone().unwrap();
        f.app.open_unique_assets(game, None);
        f.wait();
        let browser = f.app.unique_assets.as_mut().unwrap();
        let mat = browser
            .nav
            .ids()
            .find(|&id| {
                browser.nav.record(id).header.type_id == doctor_toolkit::hash::sdbm(b"material")
            })
            .unwrap();
        browser.jump(&browser.nav.key(mat), false);
        let selection = browser.selection.as_ref().unwrap();
        let current = &browser.catalog.groups[selection.group].placements[selection.placement];
        browser.graph.all = true;
        browser
            .graph
            .collect(selection, &browser.catalog, &browser.nav);
        assert!(
            browser
                .graph
                .links
                .iter()
                .any(|e| e.placement.stream == "gf2/level")
        );
        assert!(
            browser
                .graph
                .links
                .iter()
                .any(|e| e.placement.stream == "gf2/other")
        );
        browser.graph.direction = Direction::Users;
        browser.graph.filter = "gf2/other".into();
        browser.graph.rebuild(current, "material");
        // The yard refers to both material aliases. Filtering by the
        // destination must retain its cross-stream incoming link.
        let mut sources = HashSet::new();
        for &i in &browser.graph.shown {
            let link = &browser.graph.links[i];
            assert!(link.source);
            assert_eq!(link.placement.stream, "gf2/other");
            sources.insert(link.key.as_ref().unwrap().stream.as_str());
        }
        assert!(sources.contains("gf2/other"));
        assert!(sources.contains("gf2/town/yard"));
    }
}
