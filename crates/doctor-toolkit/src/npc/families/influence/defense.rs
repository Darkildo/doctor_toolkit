//! Editable starting conditions, limited to active city businesses.
//! Author-assigned capos and current save ownership never feed this edit.
use super::{
    Map, Site,
    economy::{
        self, VenueEconomy,
        forecast::{Daily, Snapshot},
    },
};
use crate::{Result, game::GameInstance, npc::bad, resource::trb::VenueRow, workspace::Workspace};

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Defense {
    pub owner: u32,
    pub guards: i32,
    pub max_guards: i32,
}

impl From<&VenueRow> for Defense {
    fn from(row: &VenueRow) -> Self {
        Self {
            owner: row.owner,
            guards: row.guards,
            max_guards: row.max_guards,
        }
    }
}

impl Defense {
    fn settings(self) -> VenueEconomy {
        VenueEconomy {
            owner: Some(format!("{:08x}", self.owner)),
            guards: Some(self.guards),
            max_guards: Some(self.max_guards),
            ..Default::default()
        }
    }
}

impl Site {
    /// The standard writer derives the city kind from the ring. Never let
    /// an ownership change turn a special location into a regular shop.
    pub fn starting_defense(&self) -> Option<Defense> {
        self.strategy
            .as_ref()
            .filter(|row| self.kind == i32::from(row.ring.is_some()))
            .map(Defense::from)
    }
}

#[derive(Debug, Clone, PartialEq)]
pub struct Preview {
    pub id: i32,
    pub level: String,
    pub guid: String,
    pub city_owner: u32,
    pub before: VenueRow,
    pub after: VenueRow,
    pub budgets: Vec<(Daily, Daily)>,
}

pub fn preview(game: &GameInstance, ws: &Workspace, id: i32, change: Defense) -> Result<Preview> {
    let map = Map::read(game, ws)?;
    let site = map
        .sites
        .into_iter()
        .find(|s| s.id == id)
        .ok_or_else(|| bad("unknown campaign site"))?;
    if site.starting_defense().is_none() {
        return Err(bad(
            "only active businesses with matching city and strategy types can be changed",
        ));
    }
    let before = site.strategy.ok_or_else(|| bad("no strategy record"))?;
    if change == Defense::from(&before) {
        return Err(bad("no change in owner or guards"));
    }
    let (after, balance) = Snapshot::read(game, ws)?.changing(&before, &change.settings())?;
    Ok(Preview {
        id,
        level: site.level,
        guid: site.guid,
        city_owner: site.city_owner,
        before,
        after,
        budgets: balance
            .families
            .into_iter()
            .filter(|(a, b)| a != b)
            .collect(),
    })
}

/// Reload from the locked workspace and reject a stale projection. A
/// single operation writes both the city and the strategy table.
pub fn apply(game: &GameInstance, ws: &mut Workspace, confirmed: &Preview) -> Result<()> {
    let desired = Defense::from(&confirmed.after);
    let fresh = preview(game, ws, confirmed.id, desired)?;
    if fresh != *confirmed {
        return Err(bad(
            "venue, ownership or family budgets changed: preview again",
        ));
    }
    economy::set_venue_economy(game, ws, confirmed.id, None, &desired.settings())?;
    Ok(())
}
