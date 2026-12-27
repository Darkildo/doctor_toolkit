//! Venue positions and three separate sources of ownership. A city record
//! may have no owner while the strategy table names one. The two can also
//! disagree. Neither table is a substitute for the current owner in a save.
pub mod defense;
pub mod roads;
use crate::{
    Result,
    game::GameInstance,
    level::{economy, venues},
    npc::bad,
    resource::trb::VenueRow,
    save::{self, SaveFile},
    workspace::Workspace,
};
use std::collections::{BTreeMap, HashSet};

pub const CITIES: [&str; 3] = ["gf2/queens", "gf2/miami", "gf2/cuba"];

#[derive(Debug)]
pub struct Site {
    pub id: i32,
    pub guid: String,
    pub kind: i32,
    pub name: Option<&'static str>,
    pub level: String,
    /// Ground coordinates X/Z. Some stock records have no position.
    pub point: Option<[f32; 2]>,
    /// Point B in bricknmortarres. Separate from the HUD marker.
    pub entrance: Option<[f32; 3]>,
    pub city_owner: u32,
    pub strategy: Option<VenueRow>,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Owner {
    pub first: u32,
    pub current: u32,
}

pub type Owners = BTreeMap<i32, Owner>;

pub(super) fn owners(file: &SaveFile) -> Result<Owners> {
    let chunk = file
        .chunk_named("buildings")
        .ok_or_else(|| bad("save has no building records"))?;
    let mut out = Owners::new();
    for b in save::buildings(&chunk.data)?.buildings {
        let id = i32::try_from(b.id).map_err(|_| bad("building ID outside signed range"))?;
        let owner = Owner {
            first: b.first_owner.0,
            current: b.owner.0,
        };
        if out.insert(id, owner).is_some() {
            return Err(bad(format!("ambiguous building {id} in saved game")));
        }
    }
    Ok(out)
}

#[derive(Default, Debug)]
pub struct Map {
    pub sites: Vec<Site>,
    pub families: Vec<u32>,
    pub unmapped: Vec<i32>,
}

impl Map {
    /// Includes new businesses unknown to the built-in strategy list.
    /// Call on the same workspace snapshot as `read` so staged translations
    /// take precedence. Missing rows keep the built-in name in the UI.
    pub fn localized_names(
        &self,
        game: &GameInstance,
        index: &crate::game::ResourceIndex,
        ws: &Workspace,
        language: &str,
    ) -> BTreeMap<i32, String> {
        let Some((table, column)) = crate::npc::names_in(game, index, ws, language) else {
            return BTreeMap::new();
        };
        self.sites
            .iter()
            .filter_map(|site| {
                let key = crate::level::new_venue::name_string(site.id);
                let row = table.find(crate::hash::string_id(&key))?;
                let label = table.strings.get(column)?.get(row)?.trim();
                (!label.is_empty()).then(|| (site.id, label.to_owned()))
            })
            .collect()
    }

    /// The three campaign levels only. Keep even non-strategy sites and
    /// sites without coordinates in the list. Never guess between IDs.
    pub fn read(game: &GameInstance, ws: &Workspace) -> Result<Self> {
        let table = economy::strategy_table(game, Some(ws))?.table;
        let families = table.families.iter().map(|f| f.id()).collect();
        let rows = table.venues();
        let mut strategy = BTreeMap::new();
        for row in rows {
            let id = row.id;
            if strategy.insert(id, row).is_some() {
                return Err(bad(format!("ambiguous strategy venue {id}")));
            }
        }
        let mut seen = HashSet::new();
        let mut sites = Vec::new();
        for level in CITIES {
            if game.find_stream(level).is_none() {
                continue;
            }
            for v in venues::city_venues(game, ws, level)?.table.venues {
                if !seen.insert(v.id) {
                    return Err(bad(format!("ambiguous campaign venue {}", v.id)));
                }
                let row = strategy.remove(&v.id);
                let [x, _, z] = v.position;
                sites.push(Site {
                    id: v.id,
                    guid: v.guid,
                    kind: v.kind,
                    name: row.as_ref().and_then(|r| economy::VenueInfo::of(r).name),
                    level: level.into(),
                    city_owner: v.owner,
                    point: (x.is_finite() && z.is_finite() && (x != 0.0 || z != 0.0))
                        .then_some([x, z]),
                    entrance: (v.point_b != [0.; 3] && v.point_b.iter().all(|c| c.is_finite()))
                        .then_some(v.point_b),
                    strategy: row,
                });
            }
        }
        sites.sort_by_key(|s| s.id);
        Ok(Self {
            sites,
            families,
            unmapped: strategy.into_keys().collect(),
        })
    }
}
