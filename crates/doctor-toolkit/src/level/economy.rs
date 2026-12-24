//! What the strategy game knows of a venue: income, guards, crime ring
//! ([`crate::resource::trb`]). List it, change it, and give it to a new venue
//! ([`super::venues`]), which takes part in the strategy game only with a
//! row there.
//!
//! The game takes the numbers of a venue when its table loads
//! (`0x006B6110`): a venue of type 1 needs a row among the rackets, one of
//! type 0 a row among the businesses. A venue of these types without a row
//! crashes the game when the player's family loses it (`0x006B5FF0` reads
//! the row without a check), so the two are changed together here.

use serde::{Deserialize, Serialize};

use super::venues::{all_venue_tables, family_hash};
use crate::game::GameInstance;
use crate::resource::trb::{TYPE_TRB, TrbTable, VenueRow};
use crate::workspace::{ResourceEdit, StorageChoice, Workspace};
use crate::{Error, Result};

/// The stream of the strategy table.
pub const STREAM: &str = "gf2/globals_global";

/// The strategy table as the workspace has it.
#[derive(Debug, Clone)]
pub struct StrategyTable {
    pub stream: usize,
    pub resource: usize,
    pub table: TrbTable,
}

/// New settings of a venue; `None` keeps what is there.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[cfg_attr(feature = "schema", derive(schemars::JsonSchema))]
pub struct VenueEconomy {
    /// Money per day.
    #[serde(default)]
    pub income: Option<i32>,
    /// Crime ring 1..10 (as the list numbers them); 0 for none. The number of
    /// venues a family needs to close a ring follows.
    #[serde(default)]
    pub ring: Option<i32>,
    /// Owner at the start of the game: a family name (`rosato_carmine`,
    /// `corleone`) or its hash as 8 hexadecimal digits.
    #[serde(default)]
    pub owner: Option<String>,
    /// Guards the venue gets at the start and when it changes hands.
    #[serde(default)]
    pub guards: Option<i32>,
    /// Most guards it can have.
    #[serde(default)]
    pub max_guards: Option<i32>,
    /// Three neighbouring venues, for the choice of targets by the rival
    /// families.
    #[serde(default)]
    pub neighbours: Option<[i32; 3]>,
}

/// The strategy table of the game (`trb` in `gf2/globals_global`).
pub fn strategy_table(game: &GameInstance, ws: Option<&Workspace>) -> Result<StrategyTable> {
    let stream = game
        .find_stream(STREAM)
        .ok_or_else(|| Error::InvalidArgument(format!("no stream {STREAM}")))?;
    let opened = game.open_stream(stream)?;
    let resource = opened
        .layout()
        .resources
        .iter()
        .position(|e| e.header.type_id == TYPE_TRB)
        .ok_or_else(|| Error::InvalidArgument(format!("{STREAM} has no strategy table (`trb`)")))?;
    let data = match ws {
        Some(ws) => ws.current_data(game, stream, resource)?,
        None => opened.resource_data(resource)?,
    };
    Ok(StrategyTable {
        stream,
        resource,
        table: TrbTable::parse(&data)?,
    })
}

impl VenueEconomy {
    /// Puts the settings into `row`; the checks are of what the game divides
    /// by, indexes with or would read as a negative number.
    fn put(&self, row: &mut VenueRow, table: &TrbTable) -> Result<()> {
        let bad = |what: String| Err(Error::InvalidArgument(what));
        if let Some(ring) = self.ring {
            if ring == 0 {
                if row.ring.take().is_some() {
                    row.extra = 0.05f32.to_bits();
                }
            } else if table.rings.iter().any(|r| r.id() == ring as u32) {
                if row.ring.replace(ring).is_none() {
                    row.extra = 0;
                }
            } else {
                return bad(format!("no crime ring {ring}"));
            }
        }
        if let Some(owner) = &self.owner {
            let hash = family_hash(owner);
            if !table.families.iter().any(|f| f.id() == hash) {
                return bad(format!("{owner} is not a family of the strategy game"));
            }
            row.owner = hash;
        }
        if let Some(income) = self.income {
            if !(0..=1_000_000).contains(&income) {
                return bad(format!("an income of {income}: 0 to 1000000 expected"));
            }
            row.income = income;
        }
        if let Some(n) = self.max_guards {
            row.max_guards = n;
            row.placed_guards = row.placed_guards.min(n);
            if self.guards.is_none() {
                row.guards = row.guards.min(n);
            }
        }
        if let Some(n) = self.guards {
            row.guards = n;
        }
        if row.guards < 0 || row.max_guards > 60 || row.guards > row.max_guards {
            return bad(format!(
                "{} guard(s) of at most {}: 0 to 60 expected, the first not above the second",
                row.guards, row.max_guards
            ));
        }
        if let Some(neighbours) = self.neighbours {
            row.neighbours = neighbours;
        }
        Ok(())
    }
}

/// Changes the settings of venue `id`, or gives a venue without any the ones
/// of venue `like`. The type of the venue record follows the ring (1 racket,
/// 0 business), as does the number of rackets of every ring; one undoable
/// operation. Returns the new settings.
pub fn set_venue_economy(
    game: &GameInstance,
    ws: &mut Workspace,
    id: i32,
    like: Option<i32>,
    change: &VenueEconomy,
) -> Result<VenueRow> {
    let mut strategy = strategy_table(game, Some(ws))?;
    let cities = all_venue_tables(game, ws)?;
    let Some((level, mut city)) = cities
        .into_iter()
        .find(|(_, city)| city.table.find(id).is_some())
    else {
        return Err(Error::InvalidArgument(format!(
            "no city has venue {id}: add its record first (`venue add`)"
        )));
    };
    let current = strategy.table.venue(id);
    let new = current.is_none();
    let mut row = match (current, like) {
        (Some(_), Some(_)) => {
            return Err(Error::InvalidArgument(format!(
                "venue {id} is already in the strategy game: change it without a pattern"
            )));
        }
        (Some(row), None) => row,
        (None, Some(like)) => {
            let mut row = strategy.table.venue(like).ok_or_else(|| {
                Error::InvalidArgument(format!("venue {like} is not in the strategy game"))
            })?;
            row.id = id;
            if let Some(record) = city.table.find(id) {
                row.city = record.city;
                if strategy
                    .table
                    .families
                    .iter()
                    .any(|f| f.id() == record.owner)
                {
                    row.owner = record.owner;
                }
            }
            row
        }
        (None, None) => {
            return Err(Error::InvalidArgument(format!(
                "venue {id} is not in the strategy game: name a venue to take the settings of"
            )));
        }
    };
    change.put(&mut row, &strategy.table)?;
    strategy.table.put_venue(&row);
    strategy.table.recount_rings();

    let mut edits: Vec<(usize, Vec<ResourceEdit>)> = Vec::new();
    let mut edit = |stream: usize, index: usize, data: Vec<u8>| {
        let edit = ResourceEdit {
            index,
            data,
            storage: StorageChoice::Keep,
        };
        match edits.iter_mut().find(|e| e.0 == stream) {
            Some(list) => list.1.push(edit),
            None => edits.push((stream, vec![edit])),
        }
    };
    edit(
        strategy.stream,
        strategy.resource,
        strategy.table.to_bytes()?,
    );
    let kind = i32::from(row.ring.is_some());
    if let Some(record) = city.table.find_mut(id)
        && (record.kind != kind || record.owner != row.owner)
    {
        record.kind = kind;
        record.owner = row.owner;
        edit(city.stream, city.resource, city.table.to_bytes()?);
    }
    let label = if new {
        format!("Venue {id} of {level} joins the strategy game")
    } else {
        format!("Income and guards of venue {id}")
    };
    ws.change_resources(game, &label, &edits, &[])?;
    Ok(row)
}

/// Takes venue `id` out of the strategy game; its record becomes a plain one
/// of type 9 (the type of the points of a family). One undoable operation.
pub fn remove_venue_economy(game: &GameInstance, ws: &mut Workspace, id: i32) -> Result<()> {
    let mut strategy = strategy_table(game, Some(ws))?;
    if !strategy.table.remove_venue(id) {
        return Err(Error::InvalidArgument(format!(
            "venue {id} is not in the strategy game"
        )));
    }
    strategy.table.recount_rings();
    let mut edits = vec![(
        strategy.stream,
        vec![ResourceEdit {
            index: strategy.resource,
            data: strategy.table.to_bytes()?,
            storage: StorageChoice::Keep,
        }],
    )];
    for (_, mut city) in all_venue_tables(game, ws)? {
        if let Some(record) = city.table.find_mut(id) {
            record.kind = PLAIN_KIND;
            edits.push((
                city.stream,
                vec![ResourceEdit {
                    index: city.resource,
                    data: city.table.to_bytes()?,
                    storage: StorageChoice::Keep,
                }],
            ));
        }
    }
    ws.change_resources(
        game,
        &format!("Venue {id} leaves the strategy game"),
        &edits,
        &[],
    )?;
    Ok(())
}

/// A venue of the strategy game, for people.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct VenueInfo {
    pub id: i32,
    /// Name in the game, for its own venues.
    pub name: Option<&'static str>,
    /// Money per day.
    pub income: i32,
    /// Crime ring; `None` for a business outside of the rings.
    pub ring: Option<i32>,
    pub ring_name: Option<&'static str>,
    /// Owner at the start of the game, `rosato_carmine`.
    pub owner: String,
    pub city: String,
    pub guards: i32,
    pub max_guards: i32,
    pub neighbours: [i32; 3],
}

impl VenueInfo {
    pub fn of(row: &VenueRow) -> Self {
        let named = |list: &str, hash: u32| {
            crate::game_types::enum_def(list)
                .and_then(|e| e.values.iter().find(|v| v.hash == Some(hash)))
                .and_then(|v| v.name)
                .map_or_else(|| format!("{hash:08x}"), str::to_owned)
        };
        Self {
            id: row.id,
            name: venue_name(row.id),
            income: row.income,
            ring: row.ring,
            ring_name: row.ring.and_then(ring_name),
            owner: named("family", row.owner),
            city: named("city", row.city),
            guards: row.guards,
            max_guards: row.max_guards,
            neighbours: row.neighbours,
        }
    }
}

/// Every venue of the strategy game, by number.
pub fn venue_list(game: &GameInstance, ws: Option<&Workspace>) -> Result<Vec<VenueInfo>> {
    let mut list: Vec<VenueInfo> = strategy_table(game, ws)?
        .table
        .venues()
        .iter()
        .map(VenueInfo::of)
        .collect();
    list.sort_by_key(|v| v.id);
    Ok(list)
}

/// Name of a venue of the game, as the list of game parameters has it.
fn venue_name(id: i32) -> Option<&'static str> {
    crate::tunables::by_id(&format!("economy.venue_{id:03}.income"))
        .ok()?
        .label
        .strip_suffix(": income")
}

/// Venue type of the points of a family: no income, no guards of the
/// strategy game.
const PLAIN_KIND: i32 = 9;

/// Name of a crime ring in the game, from its number.
pub fn ring_name(ring: i32) -> Option<&'static str> {
    Some(match ring {
        1 => "Gun Running",
        2 => "Construction",
        3 => "Drugs",
        4 => "Prostitution",
        5 => "Gambling",
        6 => "Chop Shops",
        7 => "Diamond Smuggling",
        9 => "Arms Smuggling",
        10 => "Adult Entertainment",
        _ => return None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing::{self, FRONT, PLAIN_VENUE, RACKET};

    #[test]
    fn settings_change_and_rings_are_counted() {
        let (dir, _) = crate::workspace::tests::fake_game();
        testing::write_extra_streams(dir.path()).unwrap();
        testing::write_tunable_globals(dir.path()).unwrap();
        let game = GameInstance::open(dir.path()).unwrap();
        let mut ws = Workspace::for_game(&game, Some(&dir.path().join("ws"))).unwrap();
        let count = |ws: &Workspace, ring: usize| {
            strategy_table(&game, Some(ws)).unwrap().table.rings[ring]
                .word(crate::resource::trb::ring::VENUES)
        };

        let change = VenueEconomy {
            income: Some(5000),
            max_guards: Some(2),
            ..Default::default()
        };
        let row = set_venue_economy(&game, &mut ws, RACKET, None, &change).unwrap();
        assert_eq!((row.income, row.guards, row.max_guards), (5000, 2, 2));
        assert_eq!(ws.operations().len(), 1);

        let list = venue_list(&game, Some(&ws)).unwrap();
        assert_eq!(list.len(), 2);
        assert_eq!(list[1].name, Some("Sweet Life Bakery"));
        assert_eq!(list[1].ring_name, Some("Prostitution"));
        assert_eq!(list[1].owner, "rosato_carmine");

        // A new venue: a record of the city and no row yet.
        let none = VenueEconomy::default();
        assert!(set_venue_economy(&game, &mut ws, PLAIN_VENUE, None, &none).is_err());
        assert!(set_venue_economy(&game, &mut ws, 999, Some(RACKET), &none).is_err());
        assert!(set_venue_economy(&game, &mut ws, RACKET, Some(FRONT), &none).is_err());
        let change = VenueEconomy {
            ring: Some(3),
            owner: Some("corleone".into()),
            ..Default::default()
        };
        let row = set_venue_economy(&game, &mut ws, PLAIN_VENUE, Some(FRONT), &change).unwrap();
        assert_eq!((row.ring, row.income), (Some(3), 340));
        assert_eq!((count(&ws, 0), count(&ws, 1)), (1, 1));
        let record = |ws: &Workspace| {
            let tables = all_venue_tables(&game, ws).unwrap();
            let v = tables[0].1.table.find(PLAIN_VENUE).unwrap();
            (v.kind, v.owner)
        };
        assert_eq!(record(&ws), (1, family_hash("corleone")));
        assert_eq!(ws.operations().len(), 2, "one operation for both files");

        for bad in [
            VenueEconomy {
                ring: Some(8),
                ..Default::default()
            },
            VenueEconomy {
                owner: Some("innocent".into()),
                ..Default::default()
            },
            VenueEconomy {
                income: Some(-1),
                ..Default::default()
            },
            VenueEconomy {
                guards: Some(50),
                ..Default::default()
            },
        ] {
            assert!(
                set_venue_economy(&game, &mut ws, PLAIN_VENUE, None, &bad).is_err(),
                "{bad:?}"
            );
        }
        // Out of the ring: a business.
        let change = VenueEconomy {
            ring: Some(0),
            ..Default::default()
        };
        let row = set_venue_economy(&game, &mut ws, PLAIN_VENUE, None, &change).unwrap();
        assert_eq!((row.ring, f32::from_bits(row.extra)), (None, 0.05));
        assert_eq!((record(&ws).0, count(&ws, 1)), (0, 0));

        remove_venue_economy(&game, &mut ws, PLAIN_VENUE).unwrap();
        assert!(remove_venue_economy(&game, &mut ws, PLAIN_VENUE).is_err());
        assert_eq!(record(&ws).0, PLAIN_KIND);
        for _ in 0..4 {
            ws.undo().unwrap();
        }
        let table = strategy_table(&game, Some(&ws)).unwrap().table;
        assert_eq!(table, strategy_table(&game, None).unwrap().table);
    }
}
