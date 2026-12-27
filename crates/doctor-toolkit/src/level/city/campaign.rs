//! Optional strategy layer for a city recipe. A reference is a pinned
//! lot in a named block, never an object index or the nearest building.
use super::{Project, bad};
use crate::{
    Result,
    game::{GameInstance, ResourceIndex},
    level::{
        block::{Lot, Purpose},
        block_apply,
        building_access::Leaf,
        edit,
        new_venue::fronts,
        venues,
    },
    npc::Text,
    workspace::Workspace,
};
use serde::{Deserialize, Serialize};
use std::collections::HashSet;
use std::path::Path;

pub const VERSION: u32 = 1;
pub const EXAMPLE: &str = include_str!("../../../../../examples/cities/brooklyn-campaign.json");

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Campaign {
    pub version: u32,
    pub businesses: Vec<Business>,
    /// Points to enter on foot for first aid and stolen cash transfer.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub shelters: Vec<Pin>,
}

#[derive(Debug, Clone, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Pin {
    pub block: String,
    pub lot: u32,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Business {
    pub at: Pin,
    /// Stable through reinstall, matching the game's save key.
    pub id: i32,
    pub name: Text,
    pub owner: String,
    pub income: i32,
    pub guards: i32,
    /// Queens business supplying the shopkeeper's look and conversation.
    pub like: i32,
}

#[derive(Debug, Serialize)]
pub struct Site {
    pub id: i32,
    pub name: String,
    pub stream: String,
    pub entrance: [f32; 3],
    pub host: [f32; 3],
    pub owner: String,
    pub income: i32,
    pub guards: i32,
}

#[derive(Debug, Serialize)]
pub struct Installed {
    pub businesses: Vec<Site>,
    pub shelters: Vec<[f32; 3]>,
    pub notes: Vec<String>,
}

impl Pin {
    pub(crate) fn resolve<'a>(&self, project: &'a Project, kind: Purpose) -> Result<&'a Lot> {
        let lot = project
            .blocks
            .iter()
            .find(|b| b.id == self.block)
            .and_then(|b| b.pins.iter().find(|l| l.id == self.lot))
            .ok_or_else(|| bad(format!("{}:{} is not pinned", self.block, self.lot)))?;
        let b = &lot.building;
        if lot.usage().purpose != kind || b.access.leaf != Leaf::None || !b.access.navigation {
            return Err(bad(format!(
                "{}:{} must be a walkable {kind:?} with a permanent opening",
                self.block, self.lot
            )));
        }
        Ok(lot)
    }
}

/// In metres, positive front faces outdoors. Local horizontal offsets
/// follow the wall when a pin is moved or rotated.
pub(crate) fn point(lot: &Lot, side: f32, front: f32) -> [f32; 3] {
    let [x, y, z] = lot.entrance();
    let [dx, dz] = lot.facing.direction();
    [
        x - dz * side + dx * front,
        y + 0.04,
        z + dx * side + dz * front,
    ]
}

impl Campaign {
    pub fn brooklyn() -> Result<Self> {
        serde_json::from_str(EXAMPLE).map_err(|e| bad(e.to_string()))
    }

    pub fn load(path: &Path) -> Result<Self> {
        use std::io::Read;
        const LIMIT: u64 = 1024 * 1024;
        let mut data = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(LIMIT + 1).read_to_end(&mut data))
            .map_err(|e| crate::Error::io(path, e))?;
        if data.len() as u64 > LIMIT {
            return Err(bad("campaign recipe exceeds 1 MiB"));
        }
        serde_json::from_slice(&data).map_err(|e| bad(format!("{}: {e}", path.display())))
    }

    pub fn preview(&self, project: &Project) -> Result<Vec<Site>> {
        if self.version != VERSION
            || project.level != "gf2/queens"
            || !(1..=10).contains(&self.businesses.len())
        {
            return Err(bad(
                "campaign requires version 1, Queens and 1 to 10 fronts",
            ));
        }
        let mut ids = HashSet::new();
        let mut pins = HashSet::new();
        let mut sites = Vec::new();
        for b in &self.businesses {
            if !(260..=996).contains(&b.id) || !ids.insert(b.id) || !pins.insert(&b.at) {
                return Err(bad(format!(
                    "business {} needs a unique number (260–996) and pin",
                    b.id
                )));
            }
            if !matches!(
                b.owner.as_str(),
                "corleone" | "rosato_carmine" | "rosato_tony"
            ) || !matches!(b.like, 7 | 15 | 16)
                || !(1..=5000).contains(&b.income)
                || !(0..=2).contains(&b.guards)
                || std::iter::once(&b.name.text)
                    .chain(b.name.translations.values())
                    .any(|s| {
                        s.trim().is_empty()
                            || s.chars().any(char::is_control)
                            || s.chars().count() > 64
                    })
            {
                return Err(bad(format!(
                    "invalid name, owner, host, income or guards at business {}",
                    b.id
                )));
            }
            let lot = b.at.resolve(project, Purpose::Business)?;
            if lot.building.width < 8. || lot.building.depth < 6. || lot.building.vault {
                return Err(bad(format!(
                    "business {} needs a clear room at least 8 × 6 m",
                    b.id
                )));
            }
            sites.push(Site {
                id: b.id,
                name: b.name.text.clone(),
                stream: format!("{}/new/{}", project.level, b.at.block),
                entrance: point(lot, 0., 1.),
                host: point(lot, 0., -2.),
                owner: b.owner.clone(),
                income: b.income,
                guards: b.guards,
            });
        }
        self.shelter_points(project)?;
        Ok(sites)
    }

    pub fn shelter_points(&self, project: &Project) -> Result<Vec<[f32; 3]>> {
        if self.shelters.len() > 2 {
            return Err(bad("at most two shelters are supported"));
        }
        let mut used = HashSet::new();
        self.shelters
            .iter()
            .map(|pin| {
                let lot = pin.resolve(project, Purpose::Story)?;
                if !used.insert(pin)
                    || lot.building.depth < 6.
                    || lot.building.width < 6.
                    || lot.building.vault
                {
                    return Err(bad(
                        "shelters need distinct, open rooms of at least 6 × 6 m",
                    ));
                }
                Ok(point(lot, 0., -3.))
            })
            .collect()
    }

    /// Build everything as one undoable operation or attach to a matching
    /// district already present in this workspace.
    pub fn install(
        &self,
        project: &Project,
        game: &GameInstance,
        index: &ResourceIndex,
        ws: &mut Workspace,
        existing: bool,
    ) -> Result<Installed> {
        let sites = self.preview(project)?;
        let rows = crate::level::economy::strategy_table(game, Some(ws))?.table;
        let cities = venues::all_venue_tables(game, ws)?;
        for site in &sites {
            if rows.venue(site.id).is_some()
                || cities.iter().any(|(_, c)| c.table.find(site.id).is_some())
            {
                return Err(bad(format!("venue {} is already in use", site.id)));
            }
        }
        let label = format!("Campaign in {} ({} businesses)", project.level, sites.len());
        block_apply::batch(ws, label, |ws| {
            if existing {
                let p = project.preview()?;
                if !p.conflicts.is_empty() {
                    return Err(bad(p.conflicts.join("\n")));
                }
            } else {
                project.create(game, index, ws)?;
            }
            let ids = edit::game_guids(game, index);
            let notes = fronts::install(game, index, ws, project, self, &sites, &ids)?;
            Ok(Installed {
                businesses: sites,
                shelters: self.shelter_points(project)?,
                notes,
            })
        })
    }
}

#[test]
fn pins_are_checked_before_writing() {
    let project = Project::brooklyn().unwrap();
    let demo = Campaign::brooklyn().unwrap();
    let sites = demo.preview(&project).unwrap();
    assert_eq!(sites.len(), 10);
    assert_eq!(sites[0].host, [-566., 6.24, 201.]);
    assert_eq!(demo.shelter_points(&project).unwrap().len(), 2);
    let mut invalid_shelter = demo.clone();
    invalid_shelter.shelters[0] = invalid_shelter.shelters[1].clone();
    assert!(invalid_shelter.preview(&project).is_err());
    let invalid = |change: fn(&mut Business)| {
        let mut recipe = demo.clone();
        change(&mut recipe.businesses[0]);
        assert!(recipe.preview(&project).is_err());
    };
    invalid(|b| b.id = 711);
    invalid(|b| b.id = 16);
    invalid(|b| b.id = 999);
    invalid(|b| b.at.lot = 1);
    invalid(|b| b.at.lot = 3);
    invalid(|b| b.at.block = "missing".into());
    invalid(|b| b.income = -1);
    invalid(|b| b.name.text.clear());
    invalid(|b| b.guards = 3);
    invalid(|b| b.owner = "unknown".into());
    invalid(|b| b.like = 0);
}
