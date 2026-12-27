//! An editor-only draft, separate from both templates and save snapshots.
//! A link records the author's intended chain of command. Neither the
//! templates nor the save chunk assign an individual's superior.
use super::{BaseKind, Catalog, Kind, Person};
use crate::{
    Error, Result, atomic,
    resource::simgroup::{Guid, Hash32},
    save::{CORLEONE, Families},
};
use serde::{Deserialize, Serialize};
use std::{io::Read, path::Path};

const VERSION: u32 = 1;
const MAX_MEMBERS: usize = 256;
const MAX_BYTES: u64 = 1024 * 1024;
/// (Rank, first story level) for the seven player places. The consigliere
/// unlock at level six does not grant another place.
pub const PLACES: [(u32, u16); 7] = [(3, 1), (3, 2), (3, 3), (3, 5), (4, 4), (4, 7), (5, 8)];

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Assignment {
    pub sim: Guid,
    pub label: String,
    pub rank: u32,
    pub place: Option<u32>,
    pub superior: Option<Guid>,
    pub active: bool,
    pub specialties: u32,
    /// Absent values keep the starting equipment of the template.
    pub weapon: Option<Guid>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub licence: Option<u8>,
    /// Draft responsibility only. Ownership in the city, strategy and
    /// save remains independent of this list.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub venues: Vec<i32>,
}

impl Assignment {
    pub fn from_person(person: &Person) -> Self {
        Self {
            sim: person.sim,
            label: person.name.clone(),
            rank: person.rank.unwrap_or(0),
            place: None,
            superior: None,
            active: false,
            specialties: person.specialties,
            weapon: person.weapon,
            licence: person.licence,
            venues: Vec::new(),
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct Tree {
    pub version: u32,
    pub family: Hash32,
    pub label: String,
    pub members: Vec<Assignment>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Problem {
    UnknownFamily,
    UnknownCharacter,
    Transfer,
    Duplicate,
    WrongRank,
    MissingPlace,
    DuplicatePlace,
    ClosedPlace,
    InvalidCrew,
    DuplicateVenue,
    CuratorRank,
    MissingDon,
    MultipleDons,
    MissingSuperior,
    InvalidSuperior,
    Cycle,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Finding {
    pub member: Option<usize>,
    pub problem: Problem,
}

impl Catalog {
    /// Start with the made men of a rival family. Never infer that a
    /// recruit has been hired or that a story duplicate is the real don.
    pub fn draft(&self, family: u32) -> Tree {
        let f = self.family(family);
        let mut members = Vec::new();
        if f.is_some_and(|f| f.kind == Kind::Rival) {
            let people = || self.people.iter().filter(|p| p.family == family);
            let dons = people().filter(|p| p.rank == Some(7)).count();
            members.extend(
                people()
                    .filter(|p| {
                        if p.rank == Some(7) {
                            dons == 1
                        } else {
                            p.kind == BaseKind::MadeMan
                        }
                    })
                    .map(Assignment::from_person),
            );
        }
        Tree {
            version: VERSION,
            family: Hash32(family),
            label: f.map_or_else(|| format!("{family:08x}"), |f| f.name.clone()),
            members,
        }
    }

    /// Take a copy, preserving unresolved characters (e.g. from another mod).
    pub fn snapshot(&self, save: &Families, family: u32) -> Option<Tree> {
        let roster = save.families.iter().find(|f| f.name.0 == family)?;
        let mut tree = self.draft(family);
        tree.members = roster
            .member_records
            .iter()
            .map(|m| Assignment {
                sim: m.guid,
                label: self
                    .person(m.guid)
                    .map_or_else(|| m.guid.to_string(), |p| p.name.clone()),
                rank: m.rank,
                place: m.place,
                superior: None,
                active: m.flags & 1 != 0,
                specialties: m.specialties,
                weapon: m.weapon,
                licence: None,
                venues: Vec::new(),
            })
            .collect();
        Some(tree)
    }
}

impl Tree {
    /// Assign a player slot. An occupied slot swaps places with the current
    /// one. Moving an unassigned person never evicts an existing occupant.
    pub fn move_to(&mut self, index: usize, place: u32) -> bool {
        if self.family.0 != CORLEONE
            || index >= self.members.len()
            || place as usize >= PLACES.len()
        {
            return false;
        }
        let old = self.members[index].place;
        if old == Some(place) {
            return false;
        }
        if let Some(other) = self.members.iter_mut().find(|m| m.place == Some(place)) {
            let Some(from) = old.filter(|p| (*p as usize) < PLACES.len()) else {
                return false;
            };
            other.place = Some(from);
            other.rank = PLACES[from as usize].0;
        }
        self.members[index].place = Some(place);
        self.members[index].rank = PLACES[place as usize].0;
        true
    }

    /// Try a new member as the next available soldier, capo or underboss.
    /// The author can reassign the place, including to a future story level.
    pub fn add(&mut self, person: &Person) -> Option<usize> {
        if self.members.len() >= MAX_MEMBERS || self.members.iter().any(|m| m.sim == person.sim) {
            return None;
        }
        let mut m = Assignment::from_person(person);
        if self.family.0 == CORLEONE {
            let (place, slot) = PLACES
                .iter()
                .enumerate()
                .filter(|(index, _)| !self.members.iter().any(|m| m.place == Some(*index as u32)))
                .min_by_key(|(_, slot)| slot.1)?;
            m.place = Some(place as u32);
            m.rank = slot.0;
        } else if !(3..=7).contains(&m.rank) {
            m.rank = 3;
        }
        let index = self.members.len();
        self.members.push(m);
        Some(index)
    }

    /// Change the person in a position without breaking the reporting lines.
    /// The new member brings their own specialties, name and weapon.
    pub fn replace(&mut self, index: usize, person: &Person) -> bool {
        if self.members.iter().any(|m| m.sim == person.sim) {
            return false;
        }
        let Some(old) = self.members.get_mut(index) else {
            return false;
        };
        let previous = old.sim;
        *old = Assignment {
            rank: old.rank,
            place: old.place,
            superior: old.superior,
            active: old.active,
            venues: std::mem::take(&mut old.venues),
            ..Assignment::from_person(person)
        };
        for m in &mut self.members {
            if m.superior == Some(previous) {
                m.superior = Some(person.sim);
            }
        }
        true
    }

    pub fn curator(&self, id: i32) -> Option<usize> {
        self.members.iter().position(|m| m.venues.contains(&id))
    }

    /// Reassign a site in the draft only. A replacement keeps the
    /// responsibilities of the post. A promotion or demotion keeps the
    /// links on the person but flags them for review.
    pub fn assign_venue(&mut self, id: i32, index: Option<usize>) -> bool {
        if let Some(i) = index
            && !self.members.get(i).is_some_and(|m| m.rank == 4)
        {
            return false;
        }
        let count = self
            .members
            .iter()
            .flat_map(|m| &m.venues)
            .filter(|v| **v == id)
            .count();
        if self.curator(id) == index && count <= 1 {
            return false;
        }
        for m in &mut self.members {
            m.venues.retain(|v| *v != id);
        }
        if let Some(i) = index {
            self.members[i].venues.push(id);
        }
        true
    }

    pub fn remove(&mut self, index: usize) {
        if index >= self.members.len() {
            return;
        }
        let removed = self.members.remove(index);
        for m in &mut self.members {
            if m.superior == Some(removed.sim) {
                m.superior = None;
            }
        }
    }

    /// The author can keep an unfinished draft. Every incompatible
    /// assignment remains visible, including unknown or closed places.
    pub fn check(&self, catalog: &Catalog, story: Option<u16>) -> Vec<Finding> {
        use Problem::*;
        let mut out = Vec::new();
        let kind = catalog.family(self.family.0).map(|f| f.kind);
        if kind.is_none() {
            out.push(Finding {
                member: None,
                problem: UnknownFamily,
            });
        }
        if kind == Some(Kind::Rival) {
            let dons = self.members.iter().filter(|m| m.rank == 7).count();
            if dons != 1 {
                out.push(Finding {
                    member: None,
                    problem: if dons == 0 { MissingDon } else { MultipleDons },
                });
            }
        }
        let mut by_guid = std::collections::HashMap::new();
        let mut places = std::collections::HashSet::new();
        let mut active = 0;
        let mut venues = std::collections::HashSet::new();
        for (i, m) in self.members.iter().enumerate() {
            let mut add = |problem| {
                out.push(Finding {
                    member: Some(i),
                    problem,
                })
            };
            if by_guid.insert(m.sim, m).is_some() {
                add(Duplicate);
            }
            match catalog.person(m.sim) {
                None => add(UnknownCharacter),
                Some(p) if p.family != self.family.0 => add(Transfer),
                _ => (),
            }
            if !m.venues.is_empty() && m.rank != 4 {
                add(CuratorRank);
            }
            for id in &m.venues {
                if !venues.insert(*id) {
                    add(DuplicateVenue);
                }
            }
            if m.active {
                active += 1;
                if self.family.0 != CORLEONE || active > 3 {
                    add(InvalidCrew);
                }
            }
            if self.family.0 == CORLEONE {
                let Some(slot) = m.place.and_then(|p| PLACES.get(p as usize)) else {
                    add(MissingPlace);
                    continue;
                };
                if !places.insert(m.place) {
                    add(DuplicatePlace);
                }
                if slot.0 != m.rank {
                    add(WrongRank);
                }
                if story.is_some_and(|level| level < slot.1) {
                    add(ClosedPlace);
                }
            } else if !(3..=7).contains(&m.rank) || m.place.is_some() {
                add(WrongRank);
            }
        }
        for (i, m) in self.members.iter().enumerate() {
            let Some(id) = m.superior else { continue };
            let problem = match by_guid.get(&id) {
                None => Some(MissingSuperior),
                Some(parent) => {
                    let mut next = Some(id);
                    let mut seen = std::collections::HashSet::new();
                    while let Some(key) = next {
                        if !seen.insert(key) {
                            break;
                        }
                        next = by_guid.get(&key).and_then(|n| n.superior);
                    }
                    if next.is_some() {
                        Some(Cycle)
                    } else if parent.rank <= m.rank {
                        Some(InvalidSuperior)
                    } else {
                        None
                    }
                }
            };
            if let Some(problem) = problem {
                out.push(Finding {
                    member: Some(i),
                    problem,
                });
            }
        }
        out
    }

    pub(super) fn validate_format(&self) -> Result<()> {
        if self.version != VERSION
            || self.members.len() > MAX_MEMBERS
            || self.members.iter().map(|m| m.venues.len()).sum::<usize>() > 4096
            || self.members.iter().any(|m| m.sim.is_nil())
        {
            return Err(Error::InvalidArgument(
                "unsupported family draft version, invalid SimNpc or too many members".into(),
            ));
        }
        if std::iter::once(&self.label)
            .chain(self.members.iter().map(|m| &m.label))
            .any(|s| s.len() > 512 || s.chars().any(char::is_control))
        {
            return Err(Error::InvalidArgument(
                "family labels must fit 512 bytes without control characters".into(),
            ));
        }
        Ok(())
    }

    pub fn load(path: &Path) -> Result<Self> {
        let mut bytes = Vec::new();
        std::fs::File::open(path)
            .and_then(|f| f.take(MAX_BYTES + 1).read_to_end(&mut bytes))
            .map_err(|e| Error::io(path, e))?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(Error::InvalidArgument("family draft exceeds 1 MiB".into()));
        }
        let mut tree: Self =
            serde_json::from_slice(&bytes).map_err(|e| Error::InvalidArgument(e.to_string()))?;
        tree.validate_format()?;
        // Early v1 drafts copied the entire NPCCrewComponent word from the
        // game. Only strip its documented, non-editable stock bits.
        for m in &mut tree.members {
            if m.specialties & !0xFC == 0x101 {
                m.specialties &= 0xFC;
            }
        }
        Ok(tree)
    }

    pub fn export(&self, path: &Path) -> Result<()> {
        self.validate_format()?;
        if !path
            .extension()
            .is_some_and(|s| s.eq_ignore_ascii_case("json"))
        {
            return Err(Error::InvalidArgument(
                "choose a .json file for the family draft".into(),
            ));
        }
        let data =
            serde_json::to_vec_pretty(self).map_err(|e| Error::InvalidArgument(e.to_string()))?;
        if std::fs::File::open(path).is_ok_and(|f| {
            let mut magic = [0u8; 4];
            f.take(4).read_exact(&mut magic).is_ok() && magic == *b"RGMH"
        }) {
            return Err(Error::InvalidArgument(
                "cannot replace a game save with a family draft".into(),
            ));
        }
        atomic::write(path, &data)
    }
}
