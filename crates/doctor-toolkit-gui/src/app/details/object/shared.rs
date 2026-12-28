//! Shared typed properties across the editable selection. Each field is
//! addressed by packet slot, class and index. Reset uses each object's own
//! original value. Never broadcast the primary object's complete packet.
use super::{LevelAction, LevelView, ObjRef, tr, trf};
use doctor_toolkit::resource::simgroup::{Kind, Packet, Schema, SimGroup, Value};
use doctor_toolkit::resource::simgroup_edit::parse_value;
use std::collections::BTreeMap;

#[derive(Default)]
pub(super) struct Shared {
    revision: (u64, u64),
    targets: Vec<ObjRef>,
    fields: Vec<Field>,
    problem: Option<String>,
}

struct Field {
    slot: usize,
    class: u32,
    index: u16,
    kind: Kind,
    label: String,
    original: Vec<Option<Value>>,
    changed: bool,
    mixed: bool,
    origin: &'static str,
    text: String,
    draft: bool,
}

fn packet(group: &SimGroup, object: usize, slot: usize) -> Option<&Packet> {
    group
        .packets
        .get(*group.objects.get(object)?.packets.get(slot)?)
}

fn value(packet: &Packet, index: u16) -> Option<Value> {
    packet
        .attrs
        .iter()
        .find(|a| a.index == index)
        .map(|a| a.value.clone())
}

fn text(value: &Value) -> String {
    match value {
        Value::String(s) => s.clone(),
        Value::Vec3([x, y, z]) => format!("{x}, {y}, {z}"),
        _ => value.to_string(),
    }
}

impl Shared {
    fn read(level: &LevelView, id: u64, targets: Vec<ObjRef>) -> Self {
        let mut fields = Vec::new();
        let groups = &level.level().unwrap().groups;
        let first = targets[0];
        let group = &groups[first.group].group;
        for (slot, source) in group
            .object_packets(&group.objects[first.object])
            .enumerate()
        {
            let class = source.class.0;
            let packets: Option<Vec<_>> = targets
                .iter()
                .map(|r| {
                    packet(&groups[r.group].group, r.object, slot).filter(|p| p.class.0 == class)
                })
                .collect();
            let Some(packets) = packets else { continue };
            let count = packets.iter().map(|p| p.attr_count).min().unwrap();
            let originals: Vec<_> = targets
                .iter()
                .map(|&r| {
                    let (group, object) = level.original_object(r)?;
                    packet(group, object, slot).filter(|p| p.class.0 == class)
                })
                .collect();
            for index in 0..count {
                let Some(info) = Schema::gf2().get(class, index) else {
                    continue;
                };
                // Transforms have their own editor. References need explicit
                // validation and stay in the model and logic sections.
                if matches!(info.kind, Kind::Matrix | Kind::Guid) {
                    continue;
                }
                let values: Vec<_> = packets.iter().map(|p| value(p, index)).collect();
                let original: Vec<_> = originals
                    .iter()
                    .map(|p| p.and_then(|p| value(p, index)))
                    .collect();
                let changed = values != original;
                let mixed = values.iter().any(|v| v != &values[0]);
                let origin = if changed {
                    "multi.project"
                } else if values.iter().all(Option::is_none) {
                    "multi.default"
                } else {
                    "multi.base"
                };
                let component = source
                    .class_name
                    .map(str::to_owned)
                    .unwrap_or_else(|| source.class.to_string());
                let name = info
                    .name
                    .map(str::to_owned)
                    .unwrap_or_else(|| format!("#{index}"));
                fields.push(Field {
                    slot,
                    class,
                    index,
                    kind: info.kind,
                    label: format!("{component} · {name}"),
                    original,
                    changed,
                    mixed,
                    origin,
                    text: if mixed {
                        String::new()
                    } else {
                        values[0].as_ref().map(text).unwrap_or_default()
                    },
                    draft: false,
                });
            }
        }
        Self {
            targets,
            revision: (id, level.revision()),
            fields,
            problem: None,
        }
    }

    pub(super) fn ui(
        &mut self,
        ui: &mut egui::Ui,
        id: u64,
        level: &LevelView,
        query: &str,
        modified: bool,
        out: &mut Vec<LevelAction>,
    ) {
        let selected = level.selection();
        let targets: Vec<_> = selected
            .iter()
            .copied()
            .filter(|&r| level.can_edit_object(r))
            .collect();
        if self.targets != targets || self.revision != (id, level.revision()) {
            *self = if targets.len() > 1 {
                Self::read(level, id, targets)
            } else {
                Self {
                    targets,
                    revision: (id, level.revision()),
                    ..Self::default()
                }
            };
        }
        ui.weak(trf(
            "multi.count",
            &[("count", &self.targets.len()), ("total", &selected.len())],
        ));
        if let Some(problem) = &self.problem {
            ui.colored_label(
                doctor_toolkit_mods::theme::status(ui, doctor_toolkit_mods::BAD),
                problem,
            );
        }
        let mut any = false;
        for f in &mut self.fields {
            if (modified && !f.changed)
                || !(f.label.to_lowercase().contains(query)
                    || tr("multi.title").to_lowercase().contains(query))
            {
                continue;
            }
            any = true;
            let mut action = None;
            ui.push_id((f.slot, f.class, f.index), |ui| {
                ui.horizontal_wrapped(|ui| {
                    ui.strong(&f.label);
                    ui.weak(tr(f.origin));
                    if f.mixed {
                        ui.weak(tr("multi.mixed"));
                    }
                });
                ui.horizontal_wrapped(|ui| {
                    let hint = if f.mixed {
                        "multi.mixed"
                    } else {
                        "multi.default"
                    };
                    let response = ui.add(
                        doctor_toolkit_mods::theme::line_edit(&mut f.text)
                            .desired_width(135.)
                            .hint_text(tr(hint)),
                    );
                    f.draft |= response.changed();
                    if ui
                        .add_enabled(f.draft, egui::Button::new(tr("multi.apply")))
                        .clicked()
                        || (f.draft
                            && response.lost_focus()
                            && ui.input(|i| i.key_pressed(egui::Key::Enter)))
                    {
                        action = Some(false);
                    }
                    if ui
                        .add_enabled(f.changed, egui::Button::new("↶"))
                        .on_hover_text(tr("multi.reset"))
                        .clicked()
                    {
                        action = Some(true);
                    }
                });
            });
            if let Some(reset) = action {
                match f.action(level, &self.targets, reset) {
                    Ok(change) => {
                        out.extend(change);
                        f.draft = false;
                        self.problem = None;
                    }
                    Err(problem) => self.problem = Some(problem),
                }
                break;
            }
        }
        if !any {
            ui.weak(tr("multi.empty"));
        }
    }
}

impl Field {
    fn action(
        &self,
        level: &LevelView,
        targets: &[ObjRef],
        reset: bool,
    ) -> Result<Option<LevelAction>, String> {
        let stale = || tr("multi.stale").to_owned();
        if targets.len() != self.original.len()
            || targets
                .iter()
                .any(|&r| !level.can_edit_object(r) || !level.is_selected(r))
        {
            return Err(stale());
        }
        let new = if reset {
            None
        } else {
            parse_value(self.kind, &self.text).map_err(|e| e.to_string())?
        };
        if matches!(&new,Some(Value::Float(n)) if !n.is_finite())
            || matches!(&new,Some(Value::Vec3(v)) if v.iter().any(|n|!n.is_finite()))
        {
            return Err(tr("multi.number").to_owned());
        }
        let groups = &level.level().ok_or_else(stale)?.groups;
        let mut changed = BTreeMap::new();
        for (&r, base) in targets.iter().zip(&self.original) {
            let (g, dirty) = changed
                .entry(r.group)
                .or_insert_with(|| (groups[r.group].group.clone(), false));
            if packet(g, r.object, self.slot)
                .is_none_or(|p| p.class.0 != self.class || p.attr_count <= self.index)
            {
                return Err(stale());
            }
            let wanted = if reset { base } else { &new };
            *dirty |= g
                .set_attr(r.object, self.slot, self.index, wanted.clone())
                .map_err(|e| e.to_string())?;
        }
        let label = trf(
            "multi.record",
            &[("name", &self.label), ("count", &targets.len())],
        );
        let actions: Vec<_> = changed
            .into_iter()
            .filter(|(_, (_, dirty))| *dirty)
            .map(|(i, (g, _))| LevelAction::Save {
                group: groups[i].location,
                data: g.encode(),
                label: label.clone(),
            })
            .collect();
        Ok((!actions.is_empty()).then_some(LevelAction::Many { actions, label }))
    }
}

#[test]
fn one_shared_attribute_is_recorded_once_and_restored_without_changing_positions() {
    use crate::app::Command;
    use crate::app::details::tests::{fixture, frame, r};
    use doctor_toolkit::resource::simgroup::CLASS_ENTITY;
    let mut f = fixture("common-values");
    let id = f.id;
    let refs = vec![r(0), r(2)];
    let level = f.app.levels.get_mut(&id).unwrap();
    level.set_selection(Some(r(0)), refs.iter().copied().collect());
    let original = level.level().unwrap().groups[0].group.clone();
    let mut changes = Shared::read(level, id, refs.clone());
    let field = changes
        .fields
        .iter_mut()
        .find(|field| field.class == CLASS_ENTITY && field.index == 0)
        .unwrap();
    assert_eq!(field.origin, "multi.default");
    field.text = "127".into();
    let change = field.action(level, &refs, false).unwrap().unwrap();
    let head = f.app.workspace.as_ref().unwrap().head();
    f.app.level_action(id, change);
    assert_eq!(f.app.workspace.as_ref().unwrap().head(), head + 1);
    let level = f.app.levels.get_mut(&id).unwrap();
    let group = &level.level().unwrap().groups[0].group;
    for (i, obj) in group.objects.iter().enumerate() {
        assert_eq!(
            group.attr(obj, CLASS_ENTITY, 0).cloned(),
            (i != 1).then_some(Value::Int(127))
        );
        assert_eq!(
            group.transform(obj),
            original.transform(&original.objects[i])
        );
    }
    let all = vec![r(0), r(1), r(2)];
    level.set_selection(Some(r(0)), all.iter().copied().collect());
    let changes = Shared::read(level, id, all.clone());
    let field = changes
        .fields
        .iter()
        .find(|field| field.class == CLASS_ENTITY && field.index == 0)
        .unwrap();
    assert!(field.mixed && field.changed);
    let reset = field.action(level, &all, true).unwrap().unwrap();
    f.app.level_action(id, reset);
    let group = &f.app.levels[&id].level().unwrap().groups[0].group;
    assert!(
        group
            .objects
            .iter()
            .all(|obj| group.attr(obj, CLASS_ENTITY, 0).is_none())
    );
    for _ in 0..2 {
        f.app.pending.push(Command::Undo);
        frame(&f.ctx, &mut f.app);
    }
    assert_eq!(f.app.workspace.as_ref().unwrap().head(), head);
    assert_eq!(
        f.app.levels[&id].level().unwrap().groups[0].group.encode(),
        original.encode()
    );
}

#[test]
fn newly_locked_and_hidden_objects_are_removed_from_property_and_transform_edits() {
    use crate::app::details::tests::{fixture, r};
    use crate::level_view::Node;
    let mut f = fixture("protected-properties");
    let level = f.app.levels.get_mut(&f.id).unwrap();
    let targets = vec![r(0), r(1), r(2)];
    level.set_selection(Some(r(0)), targets.iter().copied().collect());
    let fields = Shared::read(level, f.id, targets.clone());
    level.set_locked(Node::Object(r(1)), true);
    level.set_hidden(Node::Object(r(2)), true);
    assert!(fields.fields[0].action(level, &targets, false).is_err());
    assert_eq!(super::transform_objects(level, r(0)), [r(0)]);
    for n in [1, 2] {
        let mut t = super::Transform::from_matrix(&level.object(r(n)).unwrap().transform.unwrap());
        t.position[0] += 9.;
        assert!(super::transform_action(level, r(n), &t).is_none());
        assert!(super::model_action(level, r(n), f.group, 123).is_err());
    }
}
