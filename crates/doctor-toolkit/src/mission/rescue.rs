//! Connect a mission to authored buildings only. A venue, a streaming door
//! or one which opens on approach must keep its own control logic.
use super::{MissionSpec, Rescue, bad, parse_guid};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::string_id;
use crate::level::edit::{GroupAt, current_group_at, set_group};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::npc;
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::workspace::{ResourceKey, Workspace, key::normalize_stream};

pub use crate::npc::create::CrewHint;

/// Only standard player instructions are translated. Other diagnostics
/// remain in the report untouched.
#[derive(Clone, Copy, Debug)]
pub enum Hint<'a> {
    Crew(CrewHint<'a>),
    Escort,
    ExitAlone,
    UnlockDoor,
}

impl Hint<'_> {
    pub(crate) fn english(self) -> String {
        match self {
            Self::Crew(hint) => hint.english(),
            Self::Escort => "One attempt per level load. Leave through the side exit and wait for the recruit. Reserve a free soldier slot.".into(),
            Self::ExitAlone => "One attempt per level load. Extraction checks the player at the side exit, not the NPC. Reserve a free soldier slot.".into(),
            Self::UnlockDoor => "A rescue has one attempt per level load. Open the unlocked door yourself. Reload the level after failure.".into(),
        }
    }
}

pub struct Door {
    pub house: String,
    pub position: [f32; 3],
    pub stream: String,
    key: ResourceKey,
    object: usize,
}

impl Rescue {
    pub(super) fn unlock(&self) -> String {
        format!("dt_{}_unlock", self.house)
    }
}

/// Free locked doors from the building tool in this workspace and city.
pub fn available(ws: &Workspace, level: &str) -> Result<Vec<Door>> {
    let level = normalize_stream(level.trim());
    let prefix = format!("{level}/");
    let mut list = Vec::new();
    for change in ws.changes().filter(|c| {
        c.key.type_id == TYPE_SIMGROUP
            && !c.removed
            && (c.key.stream == level
                || c.key.stream.starts_with(&prefix)
                || ws
                    .new_stream(&c.key.stream)
                    .is_some_and(|s| s.parent == level))
    }) {
        let Some(data) = ws.data(&change.key)? else {
            continue;
        };
        let group = SimGroup::parse(&data)?;
        for (object, o) in group.objects.iter().enumerate() {
            if o.class != string_id("Door")
                || group.model(o).is_none()
                || npc::word(&group, o, o.class, 8) != Some(0x81)
                || npc::word(&group, o, o.class, 9).unwrap_or_default() != 0
                || group.attr(o, o.class, 18).is_some()
                || group.attr(o, o.class, 23).is_some()
            {
                continue;
            }
            let Some(house) = npc::string(&group, o, o.class, 11)
                .and_then(|s| s.strip_prefix("dt_")?.strip_suffix("_open"))
            else {
                continue;
            };
            let unlock = format!("dt_{house}_unlock");
            if parse_guid(house).is_err()
                || npc::string(&group, o, o.class, 15) != Some(&unlock)
                || group.objects.iter().any(|other| {
                    other.class == string_id("MultiManager")
                        && (3..=17)
                            .step_by(2)
                            .any(|n| npc::string(&group, other, other.class, n) == Some(&unlock))
                })
            {
                continue;
            }
            let Some(matrix) = group.transform(o) else {
                continue;
            };
            let [x, y, z, _] = matrix[3];
            list.push(Door {
                house: house.to_owned(),
                position: [x, y, z],
                stream: change.key.stream.clone(),
                key: change.key.clone(),
                object,
            });
        }
    }
    Ok(list)
}

pub(super) fn lookup(
    game: &GameInstance,
    ws: &Workspace,
    spec: &MissionSpec,
    rescue: &Rescue,
) -> Result<Option<Door>> {
    npc::find_character(&npc::global_groups(game, ws)?, &rescue.base)?;
    if let Some(bank) = &rescue.bank {
        bank.check_workspace(ws, &spec.level)?;
        return Ok(None);
    }
    let mut doors = available(ws, &spec.level)?
        .into_iter()
        .filter(|d| d.house == rescue.house);
    let door = doors.next().ok_or_else(|| {
        bad("select a free locked door without an approach trigger in this workspace and city")
    })?;
    if doors.next().is_some() {
        return Err(bad("ambiguous rescue door"));
    }
    let position = spec.goals[0].marker().expect("validated rescue");
    if position
        .iter()
        .zip(door.position)
        .map(|(a, b)| (a - b).powi(2))
        .sum::<f32>()
        > 36.
    {
        return Err(bad(
            "put the first goal within six metres of the locked door",
        ));
    }
    Ok(Some(door))
}

pub(super) fn install(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &MissionSpec,
    rescue: &Rescue,
    taken: &dyn Fn(&Guid) -> bool,
    render: fn(Hint<'_>) -> String,
) -> Result<(Vec<String>, Option<Guid>)> {
    if let Some(door) = lookup(game, ws, spec, rescue)? {
        let at = if ws.change(&door.key).is_some_and(|c| c.is_added()) {
            GroupAt::Added(door.key)
        } else {
            let stream = game
                .find_stream(&door.stream)
                .ok_or_else(|| bad("door stream missing"))?;
            let resource = door
                .key
                .find_in(game.open_stream(stream)?.layout())
                .ok_or_else(|| bad("door group missing"))?;
            GroupAt::Game(Location { stream, resource })
        };
        let mut group = current_group_at(game, ws, &at)?;
        // Door.18 fires only when the player opens it, never on a remote open.
        group.set_class_attr(
            door.object,
            string_id("Door"),
            18,
            Some(Value::String(spec.message("opened"))),
        )?;
        set_group(game, ws, &at, &group, "Link the locked door to the rescue")?;
    }
    let made = npc::create::create_with_hints(
        game,
        index,
        ws,
        &npc::CharacterSpec {
            id: spec.message("host"),
            base: rescue.base.clone(),
            name: rescue.profile.as_ref().map(|p| p.name.clone()),
            look: Default::default(),
            role: npc::Role::Crew(npc::Crew {
                specialties: vec!["medic".into()],
                rank: 3,
                licence: 1,
                biography: rescue.profile.as_ref().map(|p| p.biography.clone()),
                portrait: None,
                join_after: None,
            }),
            place: Some(npc::Place {
                stream: spec.level.clone(),
                group: None,
                position: spec.goals[1].marker().expect("validated rescue"),
                heading: 0.,
                delay: None,
                message: Some(spec.message("request")),
            }),
            health: None,
            weapon: None,
            dialogue: None,
        },
        taken,
        &|hint| render(Hint::Crew(hint)),
    )?;
    let mut notes = made.notes;
    notes.push(render(match &rescue.bank {
        Some(bank) if bank.escort => Hint::Escort,
        Some(_) => Hint::ExitAlone,
        None => Hint::UnlockDoor,
    }));
    Ok((notes, Some(parse_guid(&made.anchors.template)?)))
}
