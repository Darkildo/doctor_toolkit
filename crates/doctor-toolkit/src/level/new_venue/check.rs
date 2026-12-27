//! Is a venue complete: what of it is there and names the right thing.

use std::collections::BTreeSet;
use std::sync::Arc;

use serde::Serialize;

use super::{
    BUILDING, CityGroup, GroupAt, NPC_REQUESTER, RENDER_LOD, bad, city_groups, hosts, name_string,
    numbers,
};
use crate::Result;
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::{sdbm, string_id};
use crate::level::economy::{self, VenueInfo};
use crate::level::reach::check::LevelPeople;
use crate::level::venues::all_venue_tables;
use crate::level::world_grid;
use crate::npc::{self, CheckItem, Status, class};
use crate::resource::bricknmortar::{TYPE_BRICKNMORTARRES, VenueTable};
use crate::resource::lh2::StringTable;
use crate::text;
use crate::workspace::Workspace;

/// How far the entrance may be above the ground.
const STEP: f32 = 0.6;
/// How far below it: 0.07 m in the game. At 0.2 m the ground lies on the
/// floor inside (game-bench.md §80).
const UNDER: f32 = 0.12;

/// What [`check`] found.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VenueChecked {
    pub id: i32,
    /// The city whose table has it.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub level: Option<String>,
    /// No item is a problem.
    pub ok: bool,
    pub items: Vec<CheckItem>,
}

/// Looks at venue `id` as the workspace has it. With `ground` also at the
/// height of the ground under its entrance (the zones there are read).
pub fn check(
    game: &Arc<GameInstance>,
    index: &ResourceIndex,
    ws: &Workspace,
    id: i32,
    ground: bool,
) -> Result<VenueChecked> {
    let mut found = Look::new(game, index, ws)?.at(id)?;
    if ground
        && let Some(level) = &found.level
        && let Some(record) = crate::level::venues::city_venues(game, ws, level)?
            .table
            .find(id)
    {
        let at = record.point_b;
        let own: BTreeSet<String> = city_groups(game, index, ws, level)?
            .into_iter()
            .filter(|c| matches!(c.at, GroupAt::Added(_)))
            .filter(|c| (0..c.group.objects.len()).any(|o| numbers(&c.group, o).contains(&id)))
            .map(|c| c.stream)
            .collect();
        // A generated district has its roads and paved terrain in the
        // same stream as the shop. Excluding that stream drops the actual
        // street under the entrance and measures the sea bed instead.
        let mut own = own;
        for stream in own.clone() {
            use crate::resource::graph::{Graph, TYPE_GRAPH, graph_flags};
            let mut kinds = 0;
            for c in ws
                .new_stream_resources(&stream)
                .into_iter()
                .filter(|c| !c.removed && c.key.type_id == TYPE_GRAPH)
            {
                if let Some(data) = ws.data(&c.key)? {
                    kinds |= Graph::parse(&data)?.flags;
                }
            }
            if kinds & graph_flags::VEHICULAR != 0 && kinds & graph_flags::GROUND_PATHING != 0 {
                own.remove(&stream);
            }
        }
        // Its other rooms may not carry the number.
        let is_own = |s: &str| {
            own.iter().any(|o| {
                s.strip_prefix(o.as_str())
                    .is_some_and(|r| r.is_empty() || r.starts_with('_'))
            })
        };
        let height = crate::npc::check::ground_height(game, index, ws, level, at, &is_own);
        let (status, text) = match height {
            Err(why) => (Status::NotChecked, why),
            Ok(None) => (
                Status::Problem,
                "there is no ground under the entrance".to_owned(),
            ),
            Ok(Some(h)) if (-UNDER..=STEP).contains(&(at[1] - h)) => (
                Status::Ok,
                format!("the entrance is on the ground ({:.2} m from it)", at[1] - h),
            ),
            Ok(Some(h)) => (
                Status::Problem,
                format!(
                    "the ground at the entrance is at height {h:.2}, the entrance at {:.2}{}",
                    at[1],
                    if at[1] < h {
                        ": the ground comes through the floor"
                    } else {
                        ""
                    }
                ),
            ),
        };
        found.items.push(CheckItem {
            what: "ground",
            status,
            text,
        });
        let people = LevelPeople::load(game, index, Some(ws), level)?;
        let (status, text) = if people.nets.is_empty() {
            (
                Status::NotChecked,
                "the city has no navigation graphs".to_owned(),
            )
        } else {
            match people.place(at).reach {
                None => (
                    Status::Ok,
                    "people can walk to the entrance by the navigation graphs".to_owned(),
                ),
                // The point of a fifth of the venues of the game is off the
                // graphs too (on a roof, behind a fence).
                Some(r) => (
                    Status::NotChecked,
                    format!(
                        "whether people walk to the entrance is not known: {}; the game has \
                         venues like that",
                        r.text()
                    ),
                ),
            }
        };
        found.items.push(CheckItem {
            what: "way",
            status,
            text,
        });
    }
    found.ok = found.items.iter().all(|i| i.status != Status::Problem);
    Ok(found)
}

/// What is wrong with the venues the workspace adds or changes the record
/// of, for the check of the workspace: `(stream of the record, whether the
/// game crashes of it, text)`.
pub fn findings(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
) -> Result<Vec<(String, bool, String)>> {
    let mut wanted = BTreeSet::new();
    for c in ws.changes() {
        if c.key.type_id != TYPE_BRICKNMORTARRES || c.removed {
            continue;
        }
        let Some(data) = ws.data(&c.key)? else {
            continue;
        };
        let now = VenueTable::parse(&data)?;
        let before = match ws.original_data(&c.key)? {
            Some(d) if !d.is_empty() => VenueTable::parse(&d)?.venues,
            _ => Vec::new(),
        };
        wanted.extend(
            now.venues
                .iter()
                .filter(|v| !before.iter().any(|b| b.id == v.id))
                .map(|v| v.id),
        );
    }
    if wanted.is_empty() {
        return Ok(Vec::new());
    }
    let look = Look::new(game, index, ws)?;
    let mut out = Vec::new();
    for id in wanted {
        let found = look.at(id)?;
        let stream = found.level.unwrap_or_default();
        for item in found.items {
            if item.status == Status::Problem {
                let fatal = item.what == FATAL;
                out.push((stream.clone(), fatal, format!("venue {id}: {}", item.text)));
            }
        }
    }
    Ok(out)
}

/// The item whose problem crashes the game.
const FATAL: &str = "record";

/// What the checks of several venues read once.
struct Look<'a> {
    game: &'a GameInstance,
    index: &'a ResourceIndex,
    ws: &'a Workspace,
    cities: Vec<(String, crate::level::venues::CityVenues)>,
    table: crate::resource::trb::TrbTable,
}

impl<'a> Look<'a> {
    fn new(game: &'a GameInstance, index: &'a ResourceIndex, ws: &'a Workspace) -> Result<Self> {
        Ok(Self {
            game,
            index,
            ws,
            cities: all_venue_tables(game, ws)?,
            table: economy::strategy_table(game, Some(ws))?.table,
        })
    }

    fn at(&self, id: i32) -> Result<VenueChecked> {
        let mut items = Vec::new();
        let mut say = |what, status, text: String| items.push(CheckItem { what, status, text });
        let with: Vec<_> = self
            .cities
            .iter()
            .filter(|(_, c)| c.table.find(id).is_some())
            .collect();
        let row = self.table.venue(id);
        let Some((level, city)) = with.first().map(|(l, c)| (l.clone(), c)) else {
            if row.is_none() {
                return Err(bad(format!("no city has venue {id}")));
            }
            say(
                "record",
                Status::Problem,
                "it is in the strategy table, but no city has its record".into(),
            );
            return Ok(VenueChecked {
                id,
                level: None,
                ok: false,
                items,
            });
        };
        let record = city.table.find(id).expect("found above");
        if with.len() > 1 {
            let names: Vec<&str> = with.iter().map(|(l, _)| l.as_str()).collect();
            say(
                "record",
                Status::Problem,
                format!(
                    "{} have a venue of this number: the game crashes when the second one loads",
                    names.join(" and ")
                ),
            );
        } else {
            say("record", Status::Ok, format!("its record is in {level}"));
        }

        // A plain point (type 9 and others) is in no table and has no host.
        let plain = row.is_none() && !(0..=1).contains(&record.kind);
        match &row {
            None if plain => {}
            None => say(
                "economy",
                Status::Problem,
                "it has no row in the strategy table: no income, no guards, no ring".into(),
            ),
            // Records of the game without an owner (110) take that of the table.
            Some(row) if record.owner != 0 && row.owner != record.owner => say(
                "economy",
                Status::Problem,
                "its record and the strategy table name different owners".into(),
            ),
            Some(row) => {
                let missing: Vec<String> = row
                    .neighbours
                    .iter()
                    .filter(|&&n| n > 0 && self.table.venue(n).is_none())
                    .map(|n| n.to_string())
                    .collect();
                let info = VenueInfo::of(row);
                if missing.is_empty() {
                    let ring = match info.ring_name {
                        Some(name) => format!("ring {name}"),
                        None => "no ring".into(),
                    };
                    say(
                        "economy",
                        Status::Ok,
                        format!(
                            "{} a day, {} guard(s) of {}, owner {}, {ring}",
                            info.income, info.guards, info.max_guards, info.owner
                        ),
                    );
                } else {
                    say(
                        "economy",
                        Status::Problem,
                        format!("its neighbours {} are no venues", missing.join(", ")),
                    );
                }
            }
        }

        let groups = city_groups(self.game, self.index, self.ws, &level)?;
        self.building(id, record, &groups, &mut say);
        if !plain {
            self.host(id, &groups, &mut say)?;
        }
        self.name(id, &mut say)?;
        if !plain {
            marker(id, record, &groups, &mut say);
        }
        self.interior(id, &level, &groups, &mut say)?;
        self.doors(id, &groups, &mut say)?;
        Ok(VenueChecked {
            id,
            level: Some(level),
            ok: items.iter().all(|i| i.status != Status::Problem),
            items,
        })
    }

    fn building(
        &self,
        id: i32,
        record: &crate::resource::bricknmortar::Venue,
        groups: &[CityGroup],
        say: &mut impl FnMut(&'static str, Status, String),
    ) {
        let found: Vec<(&CityGroup, usize)> = groups
            .iter()
            .flat_map(|c| (0..c.group.objects.len()).map(move |o| (c, o)))
            .filter(|(c, o)| {
                let object = &c.group.objects[*o];
                object.class == BUILDING
                    && npc::word(&c.group, object, BUILDING, 0) == Some(id as u32)
            })
            .collect();
        let (status, text) = match found.as_slice() {
            [] => (
                Status::Problem,
                "there is no Building with its number: nothing of it is in the world".into(),
            ),
            [(c, o)] => {
                let named = npc::guid(&c.group, &c.group.objects[*o], BUILDING, 5);
                if named.is_none_or(|g| g.to_string() == record.guid) {
                    (Status::Ok, format!("its Building is in {}", c.stream))
                } else {
                    (
                        Status::Problem,
                        format!(
                            "the Building in {} names another record (Building.5): set it to {}",
                            c.stream, record.guid
                        ),
                    )
                }
            }
            many => (
                Status::Problem,
                format!("{} Building objects have its number", many.len()),
            ),
        };
        say("building", status, text);
    }

    fn host(
        &self,
        id: i32,
        groups: &[CityGroup],
        say: &mut impl FnMut(&'static str, Status, String),
    ) -> Result<()> {
        let hosts = hosts(self.game, self.ws)?;
        let called = |sim| {
            groups.iter().any(|c| {
                c.group.objects.iter().any(|o| {
                    o.class == class::REQUESTER
                        && npc::guid(&c.group, o, class::REQUESTER, 1) == Some(sim)
                        && npc::word(&c.group, o, NPC_REQUESTER, 0) == Some(id as u32)
                })
            })
        };
        // The host of another venue that this one's requesters call: a
        // building copied without a man of its own.
        let stranger = || {
            hosts
                .iter()
                .find(|(n, h)| **n != id && called(h.sim))
                .map(|(n, _)| *n)
        };
        let (status, text) = match hosts.get(&id) {
            Some(h) if called(h.sim) => {
                (Status::Ok, format!("{} is there to be intimidated", h.name))
            }
            Some(h) => (
                Status::Problem,
                format!(
                    "no requester of the venue calls its host {}: he is not in the world",
                    h.name
                ),
            ),
            None => (
                Status::Problem,
                match stranger() {
                    Some(n) => format!(
                        "the man in it is the host of venue {n}: it cannot be taken by intimidation"
                    ),
                    None => "it has no host (a CommonNPC with NPC.17 of its number): it cannot be \
                             taken by intimidation"
                        .into(),
                },
            ),
        };
        say("host", status, text);
        Ok(())
    }

    fn name(&self, id: i32, say: &mut impl FnMut(&'static str, Status, String)) -> Result<()> {
        let name = name_string(id);
        let hash = string_id(&name);
        let mut without = Vec::new();
        let mut shown = None;
        for t in text::language_tables(self.game, self.index)? {
            let data = self.ws.current_data(self.game, t.stream, t.resource)?;
            let table = StringTable::parse(&data)?;
            let of = |c: usize| table.strings.get(c).and_then(|s| s.get(table.find(hash)?));
            let columns = table.strings.len();
            for c in 0..columns {
                match of(c).filter(|s| !s.trim().is_empty()) {
                    Some(s) => shown = shown.or(Some(s.clone())),
                    None => without.push(match (&t.language, table.languages.get(c)) {
                        (Some(l), _) => l.clone(),
                        (None, Some(l)) => l.clone(),
                        (None, None) => format!("column {c}"),
                    }),
                }
            }
        }
        let (status, text) = match shown {
            Some(shown) if without.is_empty() => (Status::Ok, format!("its name is `{shown}`")),
            _ => (
                Status::Problem,
                format!("the text {name} is missing in {}", without.join(", ")),
            ),
        };
        say("name", status, text);
        Ok(())
    }

    /// The front doors of a new venue: one opens when the stream it names is
    /// loaded (`Door`, attribute 23), so that must be one of its own.
    fn doors(
        &self,
        id: i32,
        groups: &[CityGroup],
        say: &mut impl FnMut(&'static str, Status, String),
    ) -> Result<()> {
        let door = sdbm(b"door");
        let mut waits = Vec::new();
        for c in groups.iter().filter(|c| matches!(c.at, GroupAt::Added(_))) {
            for o in c.group.objects.iter().filter(|o| o.class == door) {
                if npc::word(&c.group, o, door, 9) == Some(id as u32)
                    && let Some(stream) = npc::guid(&c.group, o, door, 23)
                {
                    waits.push(crate::toc::guid_hash(&stream.0));
                }
            }
        }
        if waits.is_empty() {
            return Ok(());
        }
        let names = world_grid::stream_names(self.game, self.ws)?;
        let others: BTreeSet<String> = waits
            .iter()
            .filter(|&&h| !self.ws.new_streams().any(|s| s.hash == h))
            .map(|h| names.get(h).cloned().unwrap_or(format!("{h:08x}")))
            .collect();
        let (status, text) = if others.is_empty() {
            (
                Status::Ok,
                "its doors open when its interior is loaded".to_owned(),
            )
        } else {
            let list: Vec<String> = others.into_iter().collect();
            (
                Status::Problem,
                format!("a door stays shut until {} is loaded", list.join(", ")),
            )
        };
        say("doors", status, text);
        Ok(())
    }

    /// The interior cells named after the venue: those of a new venue are
    /// turned on by a `ZoneStreamEnable` box only.
    fn interior(
        &self,
        id: i32,
        level: &str,
        groups: &[CityGroup],
        say: &mut impl FnMut(&'static str, Status, String),
    ) -> Result<()> {
        let enable = sdbm(b"zonestreamenable");
        let ours: BTreeSet<&str> = groups
            .iter()
            .filter(|c| matches!(c.at, GroupAt::Added(_)))
            .filter(|c| (0..c.group.objects.len()).any(|o| numbers(&c.group, o).contains(&id)))
            .map(|c| c.stream.as_str())
            .collect();
        let mut dark = Vec::new();
        let mut cells = 0;
        for grid in world_grid::level_grids(self.game, self.ws, level)? {
            for cell in grid.grid.cells.iter().filter(|c| c.kind == 5) {
                let Some(stream) = ours.iter().find(|s| {
                    world_grid::stream_hash(self.game, self.ws, s)
                        .is_ok_and(|h| h == cell.stream_hash.0)
                }) else {
                    continue;
                };
                cells += 1;
                let on = groups.iter().any(|c| {
                    c.group.objects.iter().any(|o| {
                        o.class == enable
                            && npc::string(&c.group, o, enable, 0).is_some_and(|n| {
                                sdbm(n.to_ascii_lowercase().as_bytes()) == cell.name_hash.0
                            })
                    })
                });
                if !on {
                    dark.push(stream.to_string());
                }
            }
        }
        if cells == 0 {
            return Ok(());
        }
        let (status, text) = if dark.is_empty() {
            (Status::Ok, "its interior is loaded near it".to_owned())
        } else {
            (
                Status::Problem,
                format!(
                    "nothing turns on the interior {} (no ZoneStreamEnable with the name of its cell)",
                    dark.join(", ")
                ),
            )
        };
        say("interior", status, text);
        Ok(())
    }
}

fn marker(
    id: i32,
    record: &crate::resource::bricknmortar::Venue,
    groups: &[CityGroup],
    say: &mut impl FnMut(&'static str, Status, String),
) {
    let numbered = groups
        .iter()
        .filter(|c| c.stream.contains("/dons_view/"))
        .any(|c| {
            c.group.objects.iter().any(|o| {
                o.class == RENDER_LOD && npc::word(&c.group, o, RENDER_LOD, 1) == Some(id as u32)
            })
        });
    let (status, text) = if super::marker_of(groups, &record.guid).is_some() {
        (Status::Ok, "it is in Don's View".to_owned())
    } else if numbered {
        (
            Status::Problem,
            "its ZoneRenderLOD in Don's View has not the GUID of its record".into(),
        )
    } else {
        (
            Status::Problem,
            "it is not in Don's View (no ZoneRenderLOD with the GUID of its record)".into(),
        )
    };
    say("marker", status, text);
}
