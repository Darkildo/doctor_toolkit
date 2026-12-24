//! Places for the subscriptions of mods: a place is used again after the
//! subscription in it has ended, under another identifier.

/// Most places.
pub const CAPACITY: usize = 4096;
/// An identifier is `(generation << 12 | place) + 1`: above 0, and the first
/// subscription of place `n` is `n + 1`.
const PLACE_BITS: u32 = 12;
const GENERATIONS: u32 = 1 << (30 - PLACE_BITS);

struct Slot {
    generation: u32,
    live: bool,
}

/// Which places are taken. A place given back is free only after
/// [`Slots::settle`], when nothing of the engine can still be going through
/// what was in it.
pub struct Slots {
    slots: Vec<Slot>,
    ended: Vec<usize>,
    free: Vec<usize>,
}

impl Slots {
    pub const fn new() -> Self {
        Self {
            slots: Vec::new(),
            ended: Vec::new(),
            free: Vec::new(),
        }
    }

    /// Takes a place: its number and the identifier. A number equal to how
    /// many there were is a new place.
    pub fn take(&mut self) -> Option<(usize, i32)> {
        let place = match self.free.pop() {
            Some(place) => {
                let slot = &mut self.slots[place];
                slot.generation = (slot.generation + 1) % GENERATIONS;
                slot.live = true;
                place
            }
            None if self.slots.len() < CAPACITY => {
                self.slots.push(Slot {
                    generation: 0,
                    live: true,
                });
                self.slots.len() - 1
            }
            None => return None,
        };
        let id = (self.slots[place].generation << PLACE_BITS | place as u32) + 1;
        Some((place, id as i32))
    }

    /// Ends the subscription `id`: its place, or `None` when there is no
    /// such subscription (any more).
    pub fn end(&mut self, id: i32) -> Option<usize> {
        let bits = u32::try_from(id).ok()?.checked_sub(1)?;
        let place = (bits & (CAPACITY as u32 - 1)) as usize;
        let slot = self.slots.get_mut(place)?;
        if !slot.live || slot.generation != bits >> PLACE_BITS {
            return None;
        }
        slot.live = false;
        self.ended.push(place);
        Some(place)
    }

    /// The places given back until now are free.
    pub fn settle(&mut self) {
        self.free.append(&mut self.ended);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_mod_may_subscribe_and_unsubscribe_all_the_time() {
        let mut slots = Slots::new();
        let mut seen = std::collections::HashSet::new();
        for _ in 0..3 * CAPACITY {
            let (_, id) = slots.take().expect("a place");
            assert!(id > 0 && seen.insert(id), "{id}");
            assert!(slots.end(id).is_some());
            assert!(slots.end(id).is_none(), "ended once");
            slots.settle();
        }
    }

    #[test]
    fn a_place_is_not_used_again_before_it_settles() {
        let mut slots = Slots::new();
        let ids: Vec<i32> = std::iter::from_fn(|| slots.take())
            .map(|(_, id)| id)
            .collect();
        assert_eq!(ids.len(), CAPACITY);
        assert_eq!(ids[..3], [1, 2, 3], "as before places were used again");
        assert_eq!(slots.end(ids[5]), Some(5));
        assert!(slots.take().is_none());
        slots.settle();
        let (place, id) = slots.take().unwrap();
        assert_eq!(place, 5);
        assert_ne!(id, ids[5]);
        assert!(slots.end(ids[5]).is_none(), "the old identifier is dead");
        assert_eq!(slots.end(id), Some(5));
        assert!(slots.end(0).is_none() && slots.end(-3).is_none());
        assert!(slots.end(i32::MAX).is_none());
    }
}
