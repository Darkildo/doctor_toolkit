//! For one removal, offer surviving objects that load together and can
//! actually serve the same role. The default does not change any links.
use super::{Change, Guid, LevelGroup, Value, controls, links, tr, venue};
use doctor_toolkit::{
    Error, Result,
    game::GameInstance,
    import::file::FileTarget,
    level::{Location, edit, refs::Reference},
    workspace::{ResourceKey, Workspace},
};
use std::collections::BTreeMap;

pub(super) struct Redirect {
    from: Guid,
    candidates: Vec<(Guid, String)>,
    choice: Option<Guid>,
    groups: Vec<(FileTarget, Vec<u8>, usize)>,
}

fn changed() -> Error {
    Error::InvalidArgument(tr("relocate.changed").into())
}

fn target(game: &GameInstance, ws: &Workspace, key: &ResourceKey) -> Result<FileTarget> {
    if ws.change(key).is_some_and(|c| c.is_added() && !c.removed) {
        return Ok(FileTarget::Added(key.clone()));
    }
    let stream = game.find_stream(&key.stream).ok_or_else(changed)?;
    let opened = game.open_stream(stream)?;
    let mut found = opened
        .layout()
        .resources
        .iter()
        .enumerate()
        .filter(|(_, r)| ResourceKey::new(&key.stream, &r.header) == *key);
    let (resource, _) = found.next().ok_or_else(changed)?;
    if found.next().is_some() {
        return Err(changed());
    }
    Ok(FileTarget::Game {
        stream,
        resource,
        key: key.clone(),
    })
}

fn candidates(group: &LevelGroup, old: usize) -> Vec<(Guid, String)> {
    let source = &group.objects[old];
    let business = |i: usize| {
        let obj = &group.group.objects[i];
        match obj.class_name() {
            Some("Door") => match group.group.attr(obj, obj.class, 9) {
                Some(Value::Int(v)) => Some(*v),
                _ => None,
            },
            _ => venue(group, i),
        }
    };
    let messages: Vec<_> = controls(group, old).collect();
    group
        .objects
        .iter()
        .enumerate()
        .filter_map(|(i, other)| {
            if other.class != source.class
                || other.guid == source.guid
                || other.guid.is_nil()
                || other.model != source.model
                || business(i) != business(old)
                || links(group, i).any(|g| g == source.guid)
                || controls(group, i).ne(messages.iter().copied())
                || other.has_matrix != source.has_matrix
            {
                return None;
            }
            let coords = other.transform.map_or(String::new(), |m| {
                format!(" · X {:.1} Y {:.1} Z {:.1}", m[3][0], m[3][1], m[3][2])
            });
            let label = if other.name.is_empty() {
                other.class_name.unwrap_or("—")
            } else {
                &other.name
            };
            Some((other.guid, format!("#{i} · {label}{coords}")))
        })
        .collect()
}

impl Redirect {
    pub(super) fn read(
        game: &GameInstance,
        ws: &Workspace,
        location: Location,
        old: usize,
        from: Guid,
        references: &[Reference],
    ) -> Result<Option<Self>> {
        let group = LevelGroup::new(location, edit::current_group(game, ws, location)?);
        if group.objects.get(old).is_none_or(|o| o.guid != from) {
            return Err(changed());
        }
        let candidates = candidates(&group, old);
        let mut counts = BTreeMap::new();
        for r in references {
            *counts.entry(&r.key).or_insert(0usize) += 1;
        }
        let mut groups = Vec::new();
        if !candidates.is_empty() {
            for (key, n) in counts {
                doctor_toolkit::work::check()?;
                let dest = target(game, ws, key)?;
                let data = dest.current(game, ws)?;
                groups.push((dest, data, n));
            }
        }
        Ok(Some(Self {
            from,
            candidates,
            choice: None,
            groups,
        }))
    }

    pub(super) fn ui(&mut self, ui: &mut egui::Ui) -> bool {
        if self.candidates.is_empty() {
            ui.colored_label(ui.visuals().warn_fg_color, tr("relocate.no_match"));
            return false;
        }
        let old = self.choice;
        let keep = tr("relocate.no_replacement");
        let text = self
            .candidates
            .iter()
            .find(|r| Some(r.0) == old)
            .map_or(keep, |r| r.1.as_str());
        ui.strong(tr("relocate.replace"));
        egui::ComboBox::from_id_salt("retarget")
            .selected_text(text)
            .width(ui.available_width().min(500.))
            .show_ui(ui, |ui| {
                ui.selectable_value(&mut self.choice, None, keep);
                for (id, name) in &self.candidates {
                    ui.selectable_value(&mut self.choice, Some(*id), name)
                        .on_hover_text(id.to_string());
                }
            });
        if let Some(id) = self.choice {
            ui.monospace(id.to_string());
            ui.small(tr("relocate.guid_only"));
        } else {
            ui.colored_label(ui.visuals().warn_fg_color, tr("relocate.dangling"));
        }
        old != self.choice
    }

    pub(super) fn changes(self) -> Vec<Change> {
        let Some(to) = self.choice else {
            return Vec::new();
        };
        self.groups
            .into_iter()
            .map(|(target, data, count)| Change::redirect(target, data, self.from, to, count))
            .collect()
    }
}

#[test]
fn replacing_a_waypoint_redirects_venue_attributes_and_links_and_undoes_in_one_step() {
    use doctor_toolkit::{level::refs, testing as mini};
    let temp = tempfile::tempdir().unwrap();
    let dir = temp.path();
    mini::write_game(dir).unwrap();
    mini::write_languages(dir).unwrap();
    mini::write_extra_streams(dir).unwrap();
    mini::write_tunable_globals(dir).unwrap();
    mini::write_characters(dir).unwrap();
    mini::venue::write_venue(dir).unwrap();
    let game = GameInstance::open(dir).unwrap();
    let mut ws = Workspace::create(dir.join("draft"), &game).unwrap();
    let location = Location {
        stream: game.find_stream(mini::venue::VENUE_STREAMS[0]).unwrap(),
        resource: 0,
    };
    let mut group = edit::current_group(&game, &ws, location).unwrap();
    let old = group.objects[0].guid;
    let new = Guid(*b"NEXTWAYPOINT0001");
    assert!(candidates(&LevelGroup::new(location, group.clone()), 0).is_empty());
    let copy = group.duplicate_object(0, new).unwrap();
    let mut matrix = group.transform(&group.objects[copy]).unwrap();
    matrix[3][0] += 15.;
    group.set_transform(copy, matrix).unwrap();
    group.add_link(1, old).unwrap();
    let mut cycle = group.clone();
    cycle.add_link(copy, old).unwrap();
    assert!(candidates(&LevelGroup::new(location, cycle.clone()), 0).is_empty());
    assert!(refs::retarget(&mut cycle, old, new, 2).is_err());
    edit::set_group(
        &game,
        &mut ws,
        &edit::GroupAt::Game(location),
        &group,
        "copy door target",
    )
    .unwrap();
    let read = |ws: &Workspace, id: Guid| {
        refs::references_to(&game, ws, &std::collections::HashSet::from([id])).unwrap()
    };
    let before = read(&ws, old);
    assert_eq!(before.len(), 3);
    let mut preview = Redirect::read(&game, &ws, location, 0, old, &before)
        .unwrap()
        .unwrap();
    assert!(preview.choice.is_none());
    assert_eq!(preview.candidates.len(), 1);
    assert_eq!(preview.candidates[0].0, new);
    preview.choice = Some(new);
    let head = ws.head();
    edit::as_one(
        &mut ws,
        |ws| {
            for change in preview.changes() {
                change.record(&game, ws)?;
            }
            edit::remove(&game, ws, location, 0)
        },
        |_| "Remove and redirect".into(),
    )
    .unwrap();
    assert_eq!(ws.head(), head + 1);
    assert!(read(&ws, old).is_empty());
    assert_eq!(read(&ws, new).len(), 3);
    ws.undo().unwrap();
    assert_eq!(read(&ws, old), before);
    assert!(read(&ws, new).is_empty());
}
