//! Starting daily net by family (docs/formats/trb.md). No hire costs,
//! intimidation, cash limits, closed venues, story events or save state.

use super::*;
use crate::resource::trb::{family, ring};
use std::collections::{HashMap, HashSet};

/// A change applies to the whole family. Bind it to that family even
/// when the venue's current owner is inherited from a mutable pattern.
#[derive(Clone, Copy, Debug)]
pub struct GuardUpkeep {
    pub owner: u32,
    pub daily: f32,
}

impl GuardUpkeep {
    pub(super) fn apply(self, table: &mut TrbTable, owner: u32) -> Result<()> {
        if owner != self.owner || !(0.0..=100_000.).contains(&self.daily) {
            return Err(Error::InvalidArgument(
                "guard upkeep: owner changed or amount outside 0..100000".into(),
            ));
        }
        let row = table
            .families
            .iter_mut()
            .find(|f| f.id() == owner)
            .ok_or_else(|| Error::InvalidArgument(format!("unknown family {owner:08x}")))?;
        row.set_word(family::GUARD_UPKEEP, self.daily.to_bits());
        Ok(())
    }
}

pub(super) fn copy_row(
    table: &TrbTable,
    id: i32,
    like: i32,
    city: u32,
    owner: u32,
) -> Result<VenueRow> {
    let mut row = table.venue(like).ok_or_else(|| {
        Error::InvalidArgument(format!("venue {like} is not in the strategy game"))
    })?;
    row.id = id;
    row.city = city;
    if table.families.iter().any(|f| f.id() == owner) {
        row.owner = owner;
    }
    Ok(row)
}

#[derive(Clone, Debug, PartialEq)]
pub struct Daily {
    pub family: u32,
    pub base: f64,
    pub bonus: f64,
    pub rate: f32,
    pub guards: i64,
    pub upkeep: f64,
}

impl Daily {
    pub fn net(&self) -> f64 {
        self.base + self.bonus - self.upkeep
    }
}

pub struct Projection {
    pub owner: u32,
    /// Two entries per family, before and after the edit.
    pub families: Vec<(Daily, Daily)>,
}

/// Read once per workspace revision. Changing settings only requires
/// a small in-memory copy, without loading the cities again.
pub struct Snapshot {
    table: TrbTable,
    records: HashMap<i32, (u32, u32)>,
    active: HashSet<i32>,
}

impl Snapshot {
    pub fn read(game: &GameInstance, ws: &Workspace) -> Result<Self> {
        let table = strategy_table(game, Some(ws))?.table;
        let mut records = HashMap::new();
        let mut active = HashSet::new();
        for (_, city) in all_venue_tables(game, ws)? {
            for v in city.table.venues {
                // Independent multiplayer levels reuse e.g. ID 999.
                // Only duplicate strategy rows make this forecast ambiguous.
                if records.insert(v.id, (v.city, v.owner)).is_some() && table.venue(v.id).is_some()
                {
                    return Err(Error::InvalidArgument(format!(
                        "ambiguous venue ID {}",
                        v.id
                    )));
                }
                // E.g. Villa Costa Verde has a strategy row, but kind 6.
                if matches!(v.kind, 0 | 1) {
                    active.insert(v.id);
                }
            }
        }
        Ok(Self {
            table,
            records,
            active,
        })
    }
    /// Forecast a transfer or staffing change without activating a story
    /// location or altering ring membership. The writer also recounts rings,
    /// so do not silently repair an unrelated discrepancy on confirmation.
    pub(crate) fn changing(
        &self,
        before: &VenueRow,
        changes: &VenueEconomy,
    ) -> Result<(VenueRow, Projection)> {
        if self.table.venue(before.id).as_ref() != Some(before) || !self.active.contains(&before.id)
        {
            return Err(Error::InvalidArgument(
                "stale or inactive strategy venue".into(),
            ));
        }
        let mut next = before.clone();
        changes.put(&mut next, &self.table)?;
        let mut table = self.table.clone();
        table.put_venue(&next);
        table.recount_rings();
        if table.rings != self.table.rings || next.ring != before.ring {
            return Err(Error::InvalidArgument(
                "unexpected change to crime rings".into(),
            ));
        }
        let old = balance(&self.table, &self.active)?;
        let new = balance(&table, &self.active)?;
        let projection = Projection {
            owner: next.owner,
            families: old.into_iter().zip(new).collect(),
        };
        Ok((next, projection))
    }

    /// Forecast the copy without reserving or depending on its final id.
    pub fn adding(
        &self,
        like: i32,
        changes: &VenueEconomy,
        upkeep: Option<GuardUpkeep>,
    ) -> Result<Projection> {
        let &(city, owner) = self
            .records
            .get(&like)
            .ok_or_else(|| Error::InvalidArgument(format!("unknown venue {like}")))?;
        let mut table = self.table.clone();
        let id = (1..=i32::MAX)
            .find(|id| !self.records.contains_key(id) && table.venue(*id).is_none())
            .ok_or_else(|| Error::InvalidArgument("no free venue number".into()))?;
        let mut row = copy_row(&table, id, like, city, owner)?;
        changes.put(&mut row, &table)?;
        if let Some(rate) = upkeep {
            rate.apply(&mut table, row.owner)?;
        }
        table.put_venue(&row);
        table.recount_rings();
        let before = balance(&self.table, &self.active)?;
        let mut active = self.active.clone();
        active.insert(id);
        let after = balance(&table, &active)?;
        Ok(Projection {
            owner: row.owner,
            families: before.into_iter().zip(after).collect(),
        })
    }
}

fn balance(table: &TrbTable, active: &HashSet<i32>) -> Result<Vec<Daily>> {
    let rows: Vec<_> = table
        .venues()
        .into_iter()
        .filter(|v| active.contains(&v.id))
        .collect();
    let mut out = Vec::new();
    for family in &table.families {
        let id = family.id();
        let mut base = 0.;
        let mut guards = 0i64;
        let mut rackets = 0.;
        let mut share = 0.;
        for v in rows.iter().filter(|v| v.owner == id) {
            base += f64::from(v.income);
            guards += i64::from(v.guards);
            if v.ring.is_some() {
                rackets += f64::from(v.income);
            } else {
                share += f64::from(f32::from_bits(v.extra));
            }
        }
        let mut bonus = rackets * share;
        let rate = family.float(family::GUARD_UPKEEP);
        let mut upkeep = guards as f64 * f64::from(rate);
        for ring in &table.rings {
            let venues: Vec<_> = rows
                .iter()
                .filter(|v| v.ring == Some(ring.id() as i32))
                .collect();
            if venues.is_empty()
                || venues.len() != ring.word(ring::VENUES) as usize
                || venues.iter().any(|v| v.owner != id)
            {
                continue;
            }
            bonus += venues.iter().map(|v| f64::from(v.income)).sum::<f64>()
                * f64::from(ring.float(ring::INCOME));
            upkeep *= f64::from(ring.float(ring::GUARD_COST));
        }
        if !bonus.is_finite() || !upkeep.is_finite() {
            return Err(Error::InvalidArgument(format!(
                "non-finite daily balance for family {id:08x}"
            )));
        }
        out.push(Daily {
            family: id,
            base,
            bonus,
            rate,
            guards,
            upkeep,
        });
    }
    Ok(out)
}

#[test]
fn competing_copy_breaks_the_other_familys_ring_and_guard_discount() {
    use crate::resource::trb::{Row, Section};
    let row = |section: Section, id| {
        let mut r = Row(vec![0; section.row_size() / 4]);
        r.set_word(0, id);
        r
    };
    let mut ring = row(Section::Ring, 4);
    ring.set_word(ring::INCOME, 2f32.to_bits());
    ring.set_word(ring::GUARD_COST, 0.5f32.to_bits());
    let mut family = row(Section::Family, 1);
    family.set_word(family::GUARD_UPKEEP, 10f32.to_bits());
    let mut table = TrbTable {
        version: 20,
        families: vec![family, row(Section::Family, 2)],
        rings: vec![ring],
        rackets: vec![],
        fronts: vec![],
        globals: vec![],
    };
    let racket = VenueRow {
        id: 42,
        income: 200,
        owner: 1,
        city: 3,
        guards: 4,
        max_guards: 5,
        placed_guards: 3,
        ring: Some(4),
        neighbours: [0; 3],
        extra: 0,
        weight: 1.,
    };
    table.put_venue(&racket);
    for id in [43, 44] {
        table.put_venue(&VenueRow {
            id,
            ring: None,
            extra: 0.05f32.to_bits(),
            ..racket
        });
    }
    table.recount_rings();
    let snapshot = Snapshot {
        table,
        records: HashMap::from([(42, (3, 2))]),
        active: HashSet::from([42, 43]),
    };
    let result = snapshot.adding(42, &VenueEconomy::default(), None).unwrap();
    // Inherit the city record owner for the new copy. Existing venues
    // use strategy owners. Ignore inactive venue 44.
    assert_eq!(result.owner, 2);
    let (b, a) = &result.families[0];
    assert_eq!((b.base, b.bonus.round(), b.upkeep), (400., 410., 40.));
    assert_eq!((a.base, a.bonus.round(), a.upkeep), (400., 10., 80.));
    assert_eq!(result.families[1].1.net(), 200.);
}
