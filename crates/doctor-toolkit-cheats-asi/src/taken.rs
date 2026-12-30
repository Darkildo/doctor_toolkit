//! What the page of cities and the random crew decide: no game here.

use doctor_toolkit_live::addr::PLAYER_FAMILY;

#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Venue {
    pub at: u32,
    pub number: u32,
    pub owner: u32,
    pub kind: u32,
    pub city: u32,
    /// Where it stands on the map: x and z.
    pub place: [f32; 2],
}

/// The business of `city` nearest to the point `x`, `z`. The cities lie on
/// one map in different places, but only the player's own counts.
pub fn nearest(all: &[Venue], city: u32, [x, z]: [f32; 2]) -> Option<Venue> {
    let far = |v: &Venue| (v.place[0] - x).powi(2) + (v.place[1] - z).powi(2);
    all.iter()
        .filter(|v| v.city == city)
        .min_by(|a, b| far(a).total_cmp(&far(b)))
        .copied()
}

/// What this menu took for the player and from whom, to give it back.
#[derive(Default)]
pub struct Taken {
    /// Businesses: the number and the owner.
    venues: Vec<(u32, u32)>,
    /// The families as they were: the hash and what they had lost.
    families: Vec<(u32, u32)>,
}

impl Taken {
    /// Remembers the owner from before the first change and the state of his
    /// family ([`lost`](crate::families::lost)).
    pub fn note(&mut self, venue: &Venue, state: Option<u32>) {
        if !self.venues.iter().any(|v| v.0 == venue.number) {
            self.venues.push((venue.number, venue.owner));
        }
        if let Some(state) = state
            && !self.families.iter().any(|f| f.0 == venue.owner)
        {
            self.families.push((venue.owner, state));
        }
    }

    pub fn count(&self) -> usize {
        self.venues.len()
    }

    /// Forgets everything: another level has owners of its own.
    pub fn clear(&mut self) {
        *self = Self::default();
    }

    /// The families it took from, as they were.
    pub fn families(&mut self) -> Vec<(u32, u32)> {
        std::mem::take(&mut self.families)
    }

    /// The changes that give back what is still the player's.
    pub fn back(&mut self, all: &[Venue]) -> Vec<(u32, u32)> {
        let mut taken = std::mem::take(&mut self.venues);
        taken.retain(|&(number, _)| {
            all.iter()
                .any(|v| v.number == number && v.owner == PLAYER_FAMILY)
        });
        taken
    }
}

/// A man of the crew has one specialty as a soldier, two as a capo, three as
/// an underboss; which ones `random`, any number, says.
pub fn random_specialties(rank: u32, mut random: u64) -> u32 {
    let mut bits = 0u32;
    let wanted = rank.clamp(3, 5) - 2;
    while bits.count_ones() < wanted {
        let free: Vec<u32> = (2..8).map(|k| 1 << k).filter(|b| bits & b == 0).collect();
        bits |= free[(random % free.len() as u64) as usize];
        random /= free.len() as u64;
    }
    bits
}

#[cfg(test)]
mod tests {
    use super::*;

    fn venue(number: u32, owner: u32, city: u32, place: [f32; 2]) -> Venue {
        Venue {
            at: 0x1_0000 + number,
            number,
            owner,
            kind: 0,
            city,
            place,
        }
    }

    #[test]
    fn the_nearest_business_is_of_the_players_city() {
        let all = [
            venue(1, 7, 10, [0.0, 0.0]),
            venue(2, 7, 10, [50.0, 0.0]),
            venue(3, 7, 20, [41.0, 0.0]),
        ];
        assert_eq!(nearest(&all, 10, [40.0, 0.0]).unwrap().number, 2);
        assert_eq!(nearest(&all, 10, [-9.0, 3.0]).unwrap().number, 1);
        assert_eq!(nearest(&all, 30, [0.0, 0.0]), None);
    }

    #[test]
    fn a_new_man_has_as_many_specialties_as_his_rank() {
        for random in [0, 1, 77, u64::MAX] {
            for (rank, count) in [(3, 1), (4, 2), (5, 3)] {
                let bits = random_specialties(rank, random);
                assert_eq!(bits.count_ones(), count);
                assert_eq!(bits & !0xFC, 0);
            }
        }
    }

    #[test]
    fn what_was_taken_goes_back_to_its_first_owner() {
        let mut taken = Taken::default();
        taken.note(&venue(1, 7, 10, [0.0; 2]), Some(0));
        taken.note(&venue(3, 7, 10, [0.0; 2]), Some(64));
        taken.note(&venue(1, PLAYER_FAMILY, 10, [0.0; 2]), None);
        taken.note(&venue(2, 8, 10, [0.0; 2]), None);
        assert_eq!(taken.count(), 3);
        assert_eq!(taken.families(), [(7, 0)], "as before the first change");
        // The second one was lost to somebody since: it stays with him.
        let now = [
            venue(1, PLAYER_FAMILY, 10, [0.0; 2]),
            venue(2, 9, 10, [0.0; 2]),
        ];
        assert_eq!(taken.back(&now), [(1, 7)]);
        assert_eq!(taken.count(), 0);
    }
}
