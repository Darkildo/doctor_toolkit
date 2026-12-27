//! A new venue made after one of the game: the building with its collision
//! and interior, the record, the name, the income and the ring, the host to
//! intimidate and the marker of Don's View, as one undoable operation
//! ([`create`]); what of it is there and works together ([`check`]).
//!
//! What a venue of the game is made of (docs/formats/bricknmortarres.md §4,
//! game-bench.md §80):
//!
//! - its own streams in the city (`high/venue_110`, `interior/venue_110`)
//!   and objects with its number in the shared `medium` and `low` zones of
//!   the district: the shell, the `Building`, its areas, two waypoints;
//! - the record of `bricknmortarres`, a row of the strategy table, the
//!   string `building_name_NNN`, the `ZoneRenderLOD` of Don's View whose
//!   GUID is that of the record;
//! - the host: a `CommonNPC` of the globals with the number in `NPC.17` and
//!   its `SimNpc`, which a `SpecificNpcRequester` of the interior calls. The
//!   number of the template says which venue his fear hands over: a copied
//!   building with the host of the original cannot be taken by intimidation.

use std::collections::{BTreeMap, BTreeSet, HashMap, HashSet};

use rayon::prelude::*;
use serde::{Deserialize, Serialize};

use crate::dialogue::Catalog;
use crate::game::{GameInstance, ResourceIndex};
use crate::game_types::{SemanticType, attr_type};
use crate::level::copy_zone::{ZoneCopy, copy_zone};
use crate::level::economy::{self, VenueEconomy, VenueInfo};
use crate::level::edit::{self, GroupAt, as_one, set_group};
use crate::level::venues::{all_venue_tables, city_venues, family_hash};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::npc::create::{create_unplaced, new_string};
use crate::npc::{self, CharacterSpec, Look, Role, Text, class};
use crate::resource::simgroup::{Guid, SimGroup, Value};
use crate::text;
use crate::workspace::key::normalize_stream;
use crate::workspace::{ResourceKey, Workspace};
use crate::{Error, Result, identity};

mod check;
pub(crate) mod fronts;
mod talk;
#[cfg(test)]
mod tests;

pub use check::{VenueChecked, check, findings};
pub use talk::Conversation;

/// A new venue.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields)]
pub struct VenuePlan {
    /// Root stream of the city (`gf2/queens`).
    pub level: String,
    /// Number of the venue of this city it is made after ([`patterns`]).
    pub like: i32,
    /// Its number [default: a free one].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub id: Option<i32>,
    /// Where its entrance is, `[x, y, z]`, Y up: the point on the ground in
    /// front of the door. The building stands as the pattern does: it is
    /// moved, not turned.
    pub entrance: [f32; 3],
    /// Its name in the game.
    pub name: Text,
    /// Money per day [default: that of the pattern].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub income: Option<i32>,
    /// Crime ring 1..10, 0 for none [default: that of the pattern]. The
    /// number of venues a family needs to close the ring follows.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ring: Option<i32>,
    /// The family that owns it at the start of the game (`rosato_carmine`)
    /// [default: that of the pattern].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub owner: Option<String>,
    /// Guards at the start [default: those of the pattern].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub guards: Option<i32>,
    /// Most guards [default: those of the pattern].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub max_guards: Option<i32>,
    /// Three venues next to it, for the choice of targets by the families
    /// [default: those of the pattern].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub neighbours: Option<[i32; 3]>,
    /// The man to intimidate.
    #[serde(default, skip_serializing_if = "Host::is_default")]
    pub host: Host,
    /// The new stream [default: `<level>/new/venue_NNN`].
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub stream: Option<String>,
}

/// The host of a new venue: that of the pattern, with what is given here
/// changed.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
#[serde(deny_unknown_fields, default)]
pub struct Host {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<Text>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub health: Option<f32>,
    #[serde(skip_serializing_if = "Look::is_default")]
    pub look: Look,
    /// Stream of his conversation (`gf2/globalfolder/dlg/…`), made before.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
    /// A new conversation about handing the venue over.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub conversation: Option<Conversation>,
}

impl Host {
    pub fn is_default(&self) -> bool {
        *self == Self::default()
    }
}

/// A venue of the game as something to make a new one after.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VenuePattern {
    pub id: i32,
    pub level: String,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub name: Option<&'static str>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ring: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub ring_name: Option<&'static str>,
    pub income: i32,
    pub entrance: [f32; 3],
    /// Streams of its own.
    pub streams: Vec<String>,
    /// Its objects in the zones it shares, `stream#resource:object`.
    pub objects: Vec<String>,
    /// Designer name of its host.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub host: Option<String>,
    /// Its place in Don's View, `stream#resource:object`.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub marker: Option<String>,
    /// Why no new venue can be made after it; empty when one can.
    pub problems: Vec<String>,
}

/// What [`create`] made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CreatedVenue {
    pub id: i32,
    /// GUID of its record, its `Building` and its marker.
    pub guid: String,
    /// The new streams, the first one with the `Building`.
    pub streams: Vec<String>,
    pub economy: VenueInfo,
    pub entrance: [f32; 3],
    /// Designer name of the host ([`crate::npc::check`] finds him by it).
    pub host: String,
    /// The conversation made for him.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub dialogue: Option<String>,
    /// Name of the string with the name of the venue.
    pub text: String,
    /// It is in Don's View.
    pub marker: bool,
    pub objects: usize,
    /// Messages of the pattern the venue has names of its own for.
    pub messages: Vec<(String, String)>,
    pub notes: Vec<String>,
}

fn bad(what: impl Into<String>) -> Error {
    Error::InvalidArgument(what.into())
}

/// Classes whose objects a venue may have in the zones it shares: they stand
/// alone. Anything else there (people, their posts, missions) belongs to a
/// web of objects a copy of the marked ones would tear.
const SHELL: [&[u8]; 10] = [
    b"zonerenderlod",
    b"building",
    b"buildingarea",
    b"buildingwindow",
    b"buildingaggrobox",
    b"csadestructible",
    b"destructible",
    b"rewarddestructible",
    b"door",
    b"testbuildingownership",
];
const BUILDING: u32 = crate::hash::sdbm(b"building");
const RENDER_LOD: u32 = crate::hash::sdbm(b"zonerenderlod");
const WAYPOINT: u32 = crate::hash::sdbm(b"waypoint");
const NPC_REQUESTER: u32 = crate::hash::sdbm(b"npcrequester");
/// First number a new venue gets: above those of the game.
const FIRST_ID: i32 = 260;
const LAST_ID: i32 = 999;

/// A SimGroup of a city as the workspace has it.
struct CityGroup {
    stream: String,
    /// `stream#resource`, or the key of one the workspace added.
    name: String,
    at: GroupAt,
    group: SimGroup,
}

/// Every SimGroup of the city of root stream `level`.
fn city_groups(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    level: &str,
) -> Result<Vec<CityGroup>> {
    let below = format!("{level}/");
    let inside = |s: &str| s == level || s.starts_with(&below);
    let streams: Vec<Option<String>> = game
        .streams()
        .iter()
        .map(|s| Some(s.stream_name()).filter(|n| inside(n)))
        .collect();
    let wanted: Vec<(&String, Location)> = index
        .entries
        .iter()
        .filter(|e| e.header.type_id == TYPE_SIMGROUP)
        .filter_map(|e| {
            let at = Location {
                stream: e.stream as usize,
                resource: e.resource as usize,
            };
            Some((streams[at.stream].as_ref()?, at))
        })
        .collect();
    // What the workspace added may be in the game files already: applied, or
    // written by a mod made of this workspace.
    let written: HashSet<ResourceKey> = index
        .entries
        .iter()
        .filter(|e| e.header.type_id == TYPE_SIMGROUP)
        .filter_map(|e| {
            let stream = streams[e.stream as usize].as_ref()?;
            Some(ResourceKey::new(stream, &e.header))
        })
        .collect();
    let read = |stream: &String, at: GroupAt, name: String| -> Result<CityGroup> {
        Ok(CityGroup {
            stream: stream.clone(),
            group: edit::current_group_at(game, ws, &at)?,
            name,
            at,
        })
    };
    let mut out: Vec<CityGroup> = wanted
        .into_par_iter()
        .map(|(stream, at)| {
            let name = format!("{stream}#{}", at.resource);
            read(stream, GroupAt::Game(at), name)
        })
        .collect::<Result<_>>()?;
    for c in ws.changes() {
        if c.is_added()
            && !c.removed
            && c.key.type_id == TYPE_SIMGROUP
            && inside(&c.key.stream)
            && !written.contains(&c.key)
        {
            let at = GroupAt::Added(c.key.clone());
            out.push(read(&c.key.stream, at, c.key.to_string())?);
        }
    }
    Ok(out)
}

/// The numbers of venues object `o` of `g` carries.
fn numbers(g: &SimGroup, o: usize) -> BTreeSet<i32> {
    g.object_packets(&g.objects[o])
        .flat_map(|p| p.attrs.iter().map(move |a| (p.class.0, a)))
        .filter_map(|(c, a)| match a.value {
            Value::Int(n)
                if attr_type(c, a.index).is_some_and(|t| t.ty == SemanticType::Enum("venue")) =>
            {
                Some(n)
            }
            _ => None,
        })
        .collect()
}

/// Whether stream `name` is of venue `id` alone: `venue_110`, `venue115`,
/// `business_007`, also with something behind (`venue_103_int`).
fn own_stream(name: &str, id: i32) -> bool {
    let last = name.rsplit('/').next().unwrap_or(name);
    ["venue", "business"].iter().any(|word| {
        let Some(rest) = last.strip_prefix(word) else {
            return false;
        };
        let rest = rest.strip_prefix('_').unwrap_or(rest);
        let end = rest
            .find(|c: char| !c.is_ascii_digit())
            .unwrap_or(rest.len());
        rest[..end].parse() == Ok(id)
    })
}

/// A host: his template, `SimNpc` and designer name, by the venue's number.
struct HostOf {
    name: String,
    template: Guid,
    sim: Guid,
}

fn hosts(game: &GameInstance, ws: &Workspace) -> Result<HashMap<i32, HostOf>> {
    let mut out = HashMap::new();
    for (_, g) in npc::global_groups(game, ws)? {
        let sims: HashMap<Guid, Guid> = g
            .objects
            .iter()
            .filter(|o| o.class == class::SIM_NPC)
            .filter_map(|o| Some((npc::guid(&g, o, class::SIM_NPC, 1)?, o.guid)))
            .collect();
        for o in g.objects.iter().filter(|o| o.class == class::COMMON_NPC) {
            let Some(id) = npc::word(&g, o, class::NPC, 17).filter(|&n| n != 0) else {
                continue;
            };
            let (Some(name), Some(&sim)) = (npc::string(&g, o, class::NPC, 2), sims.get(&o.guid))
            else {
                continue;
            };
            out.entry(id as i32).or_insert(HostOf {
                name: name.to_owned(),
                template: o.guid,
                sim,
            });
        }
    }
    Ok(out)
}

/// The venues of the city `level` that have a row in the strategy table, as
/// patterns of new ones: those with [`VenuePattern::problems`] cannot be one.
pub fn patterns(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    level: &str,
) -> Result<Vec<VenuePattern>> {
    let level = normalize_stream(level);
    let groups = city_groups(game, index, ws, &level)?;
    let hosts = hosts(game, ws)?;
    find_patterns(game, ws, &level, &groups, &hosts, None)
}

fn find_patterns(
    game: &GameInstance,
    ws: &Workspace,
    level: &str,
    groups: &[CityGroup],
    hosts: &HashMap<i32, HostOf>,
    only: Option<i32>,
) -> Result<Vec<VenuePattern>> {
    let city = city_venues(game, ws, level)?;
    let rows = economy::strategy_table(game, Some(ws))?.table;
    // (group, object) by the number they carry
    let mut marked: BTreeMap<i32, Vec<(usize, usize)>> = BTreeMap::new();
    let mut places: HashMap<Guid, (usize, usize)> = HashMap::new();
    for (k, c) in groups.iter().enumerate() {
        // a copy of a copy would need the streams of the workspace as sources
        if matches!(c.at, GroupAt::Added(_)) {
            continue;
        }
        for (o, object) in c.group.objects.iter().enumerate() {
            for n in numbers(&c.group, o) {
                marked.entry(n).or_default().push((k, o));
            }
            if object.class == WAYPOINT {
                places.insert(object.guid, (k, o));
            }
        }
    }
    let mut out = Vec::new();
    for record in &city.table.venues {
        let id = record.id;
        let Some(row) = rows.venue(id) else { continue };
        if only.is_some_and(|n| n != id) {
            continue;
        }
        let empty = Vec::new();
        let mine = marked.get(&id).unwrap_or(&empty);
        let mut streams: Vec<String> = Vec::new();
        let mut rest: Vec<(usize, usize)> = Vec::new();
        let marker =
            marker_of(groups, &record.guid).map(|(k, o)| format!("{}:{o}", groups[k].name));
        let mut problems: Vec<String> = Vec::new();
        let mut strange: BTreeMap<String, usize> = BTreeMap::new();
        let mut buildings = 0;
        let mut called = false;
        let mut ways: Vec<Guid> = Vec::new();
        for &(k, o) in mine {
            let c = &groups[k];
            let object = &c.group.objects[o];
            if object.class == BUILDING {
                buildings += 1;
                ways.extend(
                    [12, 13]
                        .iter()
                        .filter_map(|&i| npc::guid(&c.group, object, BUILDING, i)),
                );
            }
            called |= object.class == class::REQUESTER
                && hosts.get(&id).is_some_and(|h| {
                    npc::guid(&c.group, object, class::REQUESTER, 1) == Some(h.sim)
                        && own_stream(&c.stream, id)
                });
            if c.stream.contains("/dons_view/") {
                // its marker, see `marker_of`
            } else if own_stream(&c.stream, id) {
                if !streams.contains(&c.stream) {
                    streams.push(c.stream.clone());
                }
            } else if c.stream.contains("/local/") {
                if !SHELL.iter().any(|s| crate::hash::sdbm(s) == object.class) {
                    let name = object.class_name().unwrap_or("?");
                    *strange
                        .entry(format!("{name} in {}", c.stream))
                        .or_default() += 1;
                }
                rest.push((k, o));
            }
        }
        for way in ways {
            if let Some(&(k, o)) = places.get(&way)
                && !own_stream(&groups[k].stream, id)
                && !rest.contains(&(k, o))
            {
                rest.push((k, o));
            }
        }
        // Streams of its name without a number inside: a wall, the sound of
        // the rooms (131, 141). Names alone are not enough: `venue_109` of
        // another district holds venue 108.
        let district = |s: &str| s.rsplitn(3, '/').nth(2).map(str::to_owned);
        let near: BTreeSet<_> = streams.iter().map(|s| district(s)).collect();
        for c in groups {
            if matches!(c.at, GroupAt::Added(_))
                || !own_stream(&c.stream, id)
                || streams.contains(&c.stream)
                || !near.contains(&district(&c.stream))
            {
                continue;
            }
            if groups
                .iter()
                .filter(|g| g.stream == c.stream)
                .all(|g| (0..g.group.objects.len()).all(|o| numbers(&g.group, o).is_empty()))
            {
                streams.push(c.stream.clone());
            }
        }
        // `high` before `interior`: the first stream gets the Building.
        streams.sort_by_key(|s| (s.contains("/interior"), s.clone()));
        rest.sort_unstable();
        if streams.is_empty() {
            problems.push("it has no streams of its own".into());
        }
        if buildings != 1 {
            problems.push(format!("it has {buildings} Building objects"));
        }
        if !hosts.contains_key(&id) {
            problems.push("it has no host to intimidate".into());
        } else if !called && !streams.is_empty() {
            problems.push("its host stands outside of its own streams".into());
        }
        if !strange.is_empty() {
            let list: Vec<String> = strange
                .iter()
                .map(|(what, n)| format!("{n} {what}"))
                .collect();
            problems.push(format!(
                "a part of it is mixed with the district: {}",
                list.join(", ")
            ));
        }
        if streams.iter().filter(|s| s.contains("/interior")).count() > 1 {
            problems.push("its interior has several rooms the game loads one by one".into());
        }
        let info = VenueInfo::of(&row);
        out.push(VenuePattern {
            id,
            level: level.to_owned(),
            name: info.name,
            ring: info.ring,
            ring_name: info.ring_name,
            income: info.income,
            entrance: record.point_b,
            streams,
            objects: rest
                .iter()
                .map(|&(k, o)| format!("{}:{o}", groups[k].name))
                .collect(),
            host: hosts.get(&id).map(|h| h.name.clone()),
            marker,
            problems,
        });
    }
    out.sort_by_key(|p| p.id);
    Ok(out)
}

/// A number no venue of any city and no row of the strategy table has. It
/// depends on the identity of the project: two mods with venues of their own
/// rarely get the same one (which would crash the game).
pub fn free_id(game: &GameInstance, ws: &Workspace) -> Result<i32> {
    let mut taken: BTreeSet<i32> = all_venue_tables(game, ws)?
        .iter()
        .flat_map(|(_, c)| c.table.venues.iter().map(|v| v.id))
        .collect();
    let rows = economy::strategy_table(game, Some(ws))?.table.venues();
    taken.extend(rows.iter().map(|v| v.id));
    let count = LAST_ID - FIRST_ID + 1;
    let start =
        (crate::hash::fnv1a(identity::seed(ws, "new venue").as_bytes()) % count as u32) as i32;
    (0..count)
        .map(|k| FIRST_ID + (start + k) % count)
        .find(|n| !taken.contains(n))
        .ok_or_else(|| bad("no venue number is free"))
}

/// The string with the name of venue `id`.
pub fn name_string(id: i32) -> String {
    format!("building_name_{id:03}")
}

impl VenuePlan {
    /// What can be said without the game.
    pub fn validate(&self) -> Result<()> {
        if self.entrance.iter().any(|c| !c.is_finite()) {
            return Err(bad("the entrance is not a finite point"));
        }
        if self.name.text.trim().is_empty() {
            return Err(bad("the venue needs a name"));
        }
        if self.id.is_some_and(|n| !(1..=LAST_ID).contains(&n)) {
            return Err(bad(format!("the number of a venue is 1 to {LAST_ID}")));
        }
        if self.host.dialogue.is_some() && self.host.conversation.is_some() {
            return Err(bad(
                "give the host a dialogue that is there or a new conversation, not both",
            ));
        }
        if let Some(talk) = &self.host.conversation {
            talk.validate()?;
        }
        Ok(())
    }
}

/// Makes the venue `plan` describes: one undoable operation, and an error
/// leaves the workspace as it was. `taken` tells the GUIDs of the game's
/// objects; `catalog` (the dialogues of the game) is needed for a new
/// conversation only.
pub fn create(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    catalog: Option<&Catalog>,
    plan: &VenuePlan,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<CreatedVenue> {
    create_with_upkeep(game, index, ws, catalog, plan, None, taken)
}

/// As [`create`], optionally changing the starting family's daily rate
/// for **all** its guards in the same undoable operation.
pub fn create_with_upkeep(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    catalog: Option<&Catalog>,
    plan: &VenuePlan,
    upkeep: Option<economy::forecast::GuardUpkeep>,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<CreatedVenue> {
    plan.validate()?;
    as_one(
        ws,
        |ws| make(game, index, ws, catalog, plan, upkeep, taken),
        |made| format!("New venue {} ({})", made.id, plan.name.text),
    )
}

fn make(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    catalog: Option<&Catalog>,
    plan: &VenuePlan,
    upkeep: Option<economy::forecast::GuardUpkeep>,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<CreatedVenue> {
    let level = normalize_stream(&plan.level);
    let hosts = hosts(game, ws)?;
    let groups = city_groups(game, index, ws, &level)?;
    let pattern = find_patterns(game, ws, &level, &groups, &hosts, Some(plan.like))?
        .pop()
        .ok_or_else(|| {
            bad(format!(
                "{level} has no venue {} that takes part in the strategy game",
                plan.like
            ))
        })?;
    if !pattern.problems.is_empty() {
        return Err(bad(format!(
            "no venue can be made after {}: {}",
            plan.like,
            pattern.problems.join("; ")
        )));
    }
    let id = match plan.id {
        Some(id) if hosts.contains_key(&id) => {
            return Err(bad(format!(
                "a character is the host of venue {id} already"
            )));
        }
        Some(id) => id,
        None => free_id(game, ws)?,
    };
    let mut notes: Vec<String> = Vec::new();

    // The host first: what is copied then names him.
    let old_host = &hosts[&plan.like];
    let spec = CharacterSpec {
        id: format!("host_{id:03}"),
        base: old_host.template.to_string(),
        name: plan.host.name.clone(),
        look: plan.host.look.clone(),
        role: Role::Passerby {},
        place: None,
        health: plan.host.health,
        weapon: None,
        dialogue: None,
    };
    let host = create_unplaced(game, index, ws, &spec, taken)?;
    notes.extend(host.notes.iter().cloned());
    let template: Guid = host.anchors.template.parse()?;
    let host_at = give_number(game, ws, &template, id, plan.host.dialogue.as_deref())?;

    let offset: [f32; 3] = std::array::from_fn(|a| plan.entrance[a] - pattern.entrance[a]);
    let stream = match &plan.stream {
        Some(name) => normalize_stream(name),
        None => format!("{level}/new/venue_{id:03}"),
    };
    let copied = copy_zone(
        game,
        index,
        ws,
        &ZoneCopy {
            from: pattern.streams.clone(),
            to: stream,
            parent: parent_of(game, &pattern.streams[0]).unwrap_or(format!("{level}/local")),
            level: level.clone(),
            offset,
            venue: Some((plan.like, id)),
            prefix: Some(format!("v{id}_")),
            also: pattern.objects.clone(),
            owner: plan.owner.as_deref().map(family_hash),
            follow: vec![
                (old_host.template, template),
                (old_host.sim, host.anchors.sim_npc.parse()?),
            ],
        },
        taken,
    )?;
    let guid = copied
        .venue_guid
        .clone()
        .ok_or_else(|| bad("the copy has no record"))?;

    let row = economy::set_with_upkeep(
        game,
        ws,
        id,
        Some(plan.like),
        &VenueEconomy {
            income: plan.income,
            ring: plan.ring,
            owner: plan.owner.clone(),
            guards: plan.guards,
            max_guards: plan.max_guards,
            neighbours: plan.neighbours,
        },
        upkeep,
    )?;

    let text = name_string(id);
    let languages = npc::languages(game, index)?;
    let tables = text::language_tables(game, index)?;
    let new = new_string(text.clone(), &plan.name, &languages, &mut notes);
    let added = text::plan_add(game, ws, index, &tables, &new)?;
    if let Some(warning) = added.font_warning(game, ws, index)
        && !notes.contains(&warning)
    {
        notes.push(warning);
    }
    added.commit(ws, game)?;

    let original = city_venues(game, ws, &level)?
        .table
        .find(plan.like)
        .map(|r| r.guid.clone())
        .unwrap_or_default();
    let marker = mark(game, ws, &groups, &original, id, offset, guid.parse()?)?;
    if !marker {
        notes.push("The pattern has no place in Don's View: the new venue has none either.".into());
    }

    let dialogue = match &plan.host.conversation {
        None => None,
        Some(talk) => {
            let catalog = catalog
                .ok_or_else(|| bad("a new conversation needs the dialogues of the game read"))?;
            // with the new host and his voice
            let catalog = catalog.updated(game, Some(ws))?;
            let made = talk::make(game, index, ws, &catalog, talk, id, &host_at, taken)?;
            if !made.recorded.silent.is_empty() {
                notes.push(format!(
                    "{} line(s) of the conversation have no voice yet: subtitles only.",
                    made.recorded.silent.len()
                ));
            }
            Some(made.stream)
        }
    };
    let streams = ws
        .new_streams()
        .filter(|s| s.name == copied.stream || s.name.starts_with(&format!("{}_", copied.stream)))
        .map(|s| s.name.clone())
        .collect();
    Ok(CreatedVenue {
        id,
        guid,
        streams,
        economy: VenueInfo::of(&row),
        entrance: plan.entrance,
        host: host.designer_name,
        dialogue,
        text,
        marker,
        objects: copied.objects,
        messages: copied.messages,
        notes,
    })
}

/// The first parent of a stream of the game in the tables of contents.
fn parent_of(game: &GameInstance, stream: &str) -> Option<String> {
    let parents = game.stream_parents().ok()?;
    parents.get(stream)?.first().cloned()
}

/// Makes the character `template` the host of venue `id`; his SimGroup and
/// object.
fn give_number(
    game: &GameInstance,
    ws: &mut Workspace,
    template: &Guid,
    id: i32,
    dialogue: Option<&str>,
) -> Result<(String, usize)> {
    for (at, mut g) in npc::global_groups(game, ws)? {
        let Some(o) = g.objects.iter().position(|o| o.guid == *template) else {
            continue;
        };
        g.set_class_attr(o, class::NPC, 17, Some(Value::Int(id)))?;
        if let Some(path) = dialogue {
            let path = npc::create::dialogue_path(game, ws, path)?;
            g.set_class_attr(o, class::NPC, 5, Some(Value::String(path)))?;
        }
        let label = format!("Host of venue {id}");
        set_group(game, ws, &GroupAt::Game(at), &g, &label)?;
        return Ok((format!("{}#{}", npc::GLOBALS, at.resource), o));
    }
    Err(bad(format!("the host {template} is gone")))
}

/// The marker of a venue in Don's View (group, object): the object whose
/// GUID is that of the record. A part of them carries the number as well.
fn marker_of(groups: &[CityGroup], record: &str) -> Option<(usize, usize)> {
    let guid: Guid = record.parse().ok()?;
    groups
        .iter()
        .enumerate()
        .filter(|(_, c)| c.stream.contains("/dons_view/"))
        .find_map(|(k, c)| {
            let is =
                |o: &crate::resource::simgroup::Object| o.class == RENDER_LOD && o.guid == guid;
            Some((k, c.group.objects.iter().position(is)?))
        })
}

/// Puts venue `id` into Don's View: a copy of the model of the venue with
/// the record `like` there, moved with the building; its GUID is that of the
/// new record. Whether there was one to copy.
fn mark(
    game: &GameInstance,
    ws: &mut Workspace,
    groups: &[CityGroup],
    like: &str,
    id: i32,
    offset: [f32; 3],
    guid: Guid,
) -> Result<bool> {
    let Some((k, source)) = marker_of(groups, like) else {
        return Ok(false);
    };
    let at = &groups[k].at;
    let mut g = edit::current_group_at(game, ws, at)?;
    let o = g.duplicate_object(source, guid)?;
    if npc::word(&g, &g.objects[o], RENDER_LOD, 1).is_some() {
        g.set_class_attr(o, RENDER_LOD, 1, Some(Value::Int(id)))?;
    }
    if let Some(mut m) = g.transform(&g.objects[o]) {
        for (axis, d) in offset.iter().enumerate() {
            m[3][axis] += d;
        }
        g.set_transform(o, m)?;
    }
    set_group(game, ws, at, &g, &format!("Venue {id} in Don's View"))?;
    Ok(true)
}
