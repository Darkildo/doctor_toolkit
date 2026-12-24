//! What the weapon items hold on the guns of the player: what a gun had
//! before the mod changed it, kept until it is put back.
//!
//! The mod writes only to the gun in the player's hands: one the player has
//! dropped may be gone. So a gun changed and then put away stays changed, and
//! what it had is kept for as long as it takes until it is in the hands
//! again; a gun is never forgotten while it carries a change, or its changed
//! values would pass for its own.

use std::collections::HashMap;

/// Both bits of the game's flag of infinite ammunition.
pub const INFINITE: u32 = 0x60;
/// The GUID of the item a gun is made from: another gun may come to be at the
/// address of one the game has freed.
pub type Id = [u32; 4];
/// Damage, the interval between shots, the two ends of the spread.
pub type Values = [f32; 4];

/// The gun in the hands.
pub trait Gun {
    fn id(&self) -> Id;
    fn flags(&self) -> u32;
    fn set_flags(&mut self, flags: u32);
    /// The base values.
    fn values(&self) -> Values;
    /// Writes the base values and the copies the shooting reads.
    fn set_values(&mut self, values: Values);
    /// The camera at a shot: shake and kick.
    fn camera(&self) -> [f32; 2];
    fn set_camera(&mut self, camera: [f32; 2]);
}

/// What the menu asks for.
#[derive(Clone, Copy, Debug)]
pub struct Wanted {
    pub infinite_ammo: bool,
    pub factors: Values,
    pub no_recoil: bool,
}

/// What the mod changed on one gun, with what was there.
#[derive(Default)]
struct Changed {
    id: Id,
    ammo: Option<u32>,
    /// The gun's own values and what the mod wrote.
    values: Option<(Values, Values)>,
    camera: Option<[f32; 2]>,
}

/// The guns the mod has changed, by address.
#[derive(Default)]
pub struct Guns(HashMap<u32, Changed>);

impl Guns {
    /// Once a tick, on the gun in the hands.
    pub fn tick(&mut self, address: u32, gun: &mut impl Gun, wanted: Wanted) {
        let id = gun.id();
        let mut kept = self
            .0
            .remove(&address)
            .filter(|c| c.id == id)
            .unwrap_or(Changed {
                id,
                ..Changed::default()
            });
        ammo(&mut kept, gun, wanted.infinite_ammo);
        values(&mut kept, gun, wanted.factors);
        camera(&mut kept, gun, wanted.no_recoil);
        if kept.ammo.is_some() || kept.values.is_some() || kept.camera.is_some() {
            self.0.insert(address, kept);
        }
    }
}

fn ammo(kept: &mut Changed, gun: &mut impl Gun, on: bool) {
    let flags = gun.flags();
    if on {
        if flags & INFINITE != INFINITE {
            kept.ammo.get_or_insert(flags & INFINITE);
            gun.set_flags(flags | INFINITE);
        }
    } else if let Some(bits) = kept.ammo.take() {
        gun.set_flags(flags & !INFINITE | bits);
    }
}

fn values(kept: &mut Changed, gun: &mut impl Gun, factors: Values) {
    let now = gun.values();
    // A value is the gun's own unless it is what the mod wrote: the game
    // writes its own over it, one or all, when the gun goes up a level.
    let own = match kept.values {
        Some((own, written)) => {
            std::array::from_fn(|i| if now[i] == written[i] { own[i] } else { now[i] })
        }
        None => now,
    };
    let want: Values = std::array::from_fn(|i| own[i] * factors[i]);
    if now != want {
        gun.set_values(want);
    }
    kept.values = (factors != [1.0; 4]).then_some((own, want));
}

fn camera(kept: &mut Changed, gun: &mut impl Gun, still: bool) {
    if still {
        let now = gun.camera();
        if now != [0.0; 2] {
            // Also when the game has written it anew.
            kept.camera = Some(now);
            gun.set_camera([0.0; 2]);
        }
    } else if let Some(was) = kept.camera.take() {
        gun.set_camera(was);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[derive(Clone, Debug, PartialEq)]
    struct Test {
        id: Id,
        flags: u32,
        values: Values,
        camera: [f32; 2],
    }

    impl Gun for Test {
        fn id(&self) -> Id {
            self.id
        }
        fn flags(&self) -> u32 {
            self.flags
        }
        fn set_flags(&mut self, flags: u32) {
            self.flags = flags;
        }
        fn values(&self) -> Values {
            self.values
        }
        fn set_values(&mut self, values: Values) {
            self.values = values;
        }
        fn camera(&self) -> [f32; 2] {
            self.camera
        }
        fn set_camera(&mut self, camera: [f32; 2]) {
            self.camera = camera;
        }
    }

    fn pistol(id: u32) -> Test {
        Test {
            id: [id, 0, 0, 0],
            flags: 0x10,
            values: [100.0, 0.5, 4.0, 2.0],
            camera: [0.1, 0.15],
        }
    }

    const ON: Wanted = Wanted {
        infinite_ammo: true,
        factors: [10.0, 0.5, 1.0, 1.0],
        no_recoil: true,
    };
    const OFF: Wanted = Wanted {
        infinite_ammo: false,
        factors: [1.0; 4],
        no_recoil: false,
    };

    #[test]
    fn a_gun_put_away_while_many_others_are_used_is_not_multiplied_again() {
        let mut guns = Guns::default();
        let mut mine = pistol(1);
        guns.tick(0x1000, &mut mine, ON);
        assert_eq!(mine.values, [1000.0, 0.25, 4.0, 2.0]);
        assert_eq!((mine.flags, mine.camera), (0x70, [0.0; 2]));
        for i in 0..200 {
            guns.tick(0x2000 + i * 0x600, &mut pistol(2 + i), ON);
        }
        guns.tick(0x1000, &mut mine, ON);
        assert_eq!(mine.values, [1000.0, 0.25, 4.0, 2.0]);
        guns.tick(0x1000, &mut mine, OFF);
        assert_eq!(mine, pistol(1));
    }

    #[test]
    fn another_gun_at_the_same_address_keeps_its_own() {
        let mut guns = Guns::default();
        guns.tick(0x1000, &mut pistol(1), ON);
        // Freed; the game makes another there that happens to have what the
        // mod wrote into the first.
        let mut other = pistol(2);
        other.values = [1000.0, 0.25, 4.0, 2.0];
        other.camera = [0.3, 0.3];
        let was = other.clone();
        guns.tick(0x1000, &mut other, OFF);
        assert_eq!(other, was);
        guns.tick(0x1000, &mut other, ON);
        assert_eq!(other.values[0], 10_000.0);
        guns.tick(0x1000, &mut other, OFF);
        assert_eq!(other, was);
    }

    #[test]
    fn what_the_game_writes_itself_becomes_the_guns_own() {
        let mut guns = Guns::default();
        let mut gun = pistol(1);
        guns.tick(0x1000, &mut gun, ON);
        // A level up: more damage, the rest untouched.
        gun.values[0] = 150.0;
        guns.tick(0x1000, &mut gun, ON);
        assert_eq!(gun.values, [1500.0, 0.25, 4.0, 2.0]);
        // Another factor.
        let mut two = ON;
        two.factors[0] = 2.0;
        guns.tick(0x1000, &mut gun, two);
        assert_eq!(gun.values, [300.0, 0.25, 4.0, 2.0]);
        guns.tick(0x1000, &mut gun, OFF);
        assert_eq!(gun.values, [150.0, 0.5, 4.0, 2.0]);
        assert!(guns.0.is_empty(), "nothing to put back any more");
    }
}
