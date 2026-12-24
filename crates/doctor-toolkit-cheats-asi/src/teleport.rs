//! The teleport to the waypoint, step by step, one tick at a time.
//!
//! The ground under the waypoint comes from the game's physics: the player
//! goes there at once when the physics has it. Otherwise the player hangs
//! above the waypoint (the game does not drop a teleported player) while the
//! game loads the zones around, and goes down when the ray finds the ground.
//!
//! Time is counted in the ticks in which the world moves, so a pause of any
//! length changes nothing. A player who hangs is always brought down or back.

use crate::text::T;

/// The game, as the teleport needs it.
pub trait World {
    /// The local player's object.
    fn player(&self) -> Option<u32>;
    fn position(&self) -> Option<[f32; 3]>;
    /// The height of the ground at `x, z`, when the physics has it.
    fn ground(&self, x: f32, z: f32) -> Option<f32>;
    /// Moves the player; `false` when the game refuses now (its own teleport
    /// runs, bench §69): tried again on the next tick.
    fn teleport(&mut self, to: [f32; 3]) -> bool;
    /// A line for the log.
    fn note(&mut self, text: &str);
}

/// The player waits for the ground at least this high.
const HANG: f32 = 40.0;
/// How long the player waits above the waypoint, and how long the whole
/// teleport may take, in ms of the moving world.
const HANG_MS: u32 = 15_000;
const TELEPORT_MS: u32 = 25_000;
/// Most time one tick counts for: the game stands still while it loads.
const TICK_MS: u32 = 250;
/// Above the ground the feet go, as the game's ground snap (`0x007080F0`).
const ABOVE_GROUND: f32 = 0.1;
/// The ray does not see water: ground below this is the sea floor, where
/// the player drowns (bench §69).
const SEA_FLOOR: f32 = -0.5;
/// The world stands while the game is paused: a player farther than this from
/// where he was comes from another save.
const SAME_PLACE: f32 = 10.0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Step {
    /// Looking for the ground under the waypoint.
    Find,
    /// The player hangs above the waypoint since this time.
    Hang(u32),
    /// The player goes to the ground, here.
    Down([f32; 3]),
    /// The player goes back to where he was, then the menu says this.
    Back(T),
}

/// What a tick came to.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum Outcome {
    /// It goes on; the menu says this, when there is something to say.
    Going(Option<T>),
    /// It is over; the menu says this.
    Done(T),
    /// Another game was loaded: the order is void, nobody is moved.
    Void,
}

pub struct Teleport {
    x: f32,
    z: f32,
    /// Who is moved and from where.
    player: u32,
    from: [f32; 3],
    /// Where the mod left the player hanging.
    hung: Option<[f32; 3]>,
    /// Where the player was at the last tick.
    seen: [f32; 3],
    /// The time of the last tick, when the world moved in it.
    last: Option<u32>,
    /// Time of the moving world since the order, ms.
    spent: u32,
    step: Step,
}

fn near(a: [f32; 3], b: [f32; 3]) -> bool {
    a.iter().zip(b).map(|(a, b)| (a - b) * (a - b)).sum::<f32>() <= SAME_PLACE * SAME_PLACE
}

impl Teleport {
    /// An order to go to `x, z`; `None` without a player.
    pub fn new(x: f32, z: f32, world: &impl World) -> Option<Self> {
        let from = world.position()?;
        Some(Self {
            x,
            z,
            player: world.player()?,
            from,
            hung: None,
            seen: from,
            last: None,
            spent: 0,
            step: Step::Find,
        })
    }

    /// Once a tick, also while the game is paused (`running` is `false`);
    /// `now` in ms.
    pub fn tick(&mut self, now: u32, running: bool, world: &mut impl World) -> Outcome {
        let at = match world.position() {
            Some(at) if world.player() == Some(self.player) => at,
            _ => return Outcome::Void,
        };
        if !running {
            self.last = None;
            return Outcome::Going(None);
        }
        match self.last.replace(now) {
            Some(last) => self.spent += now.wrapping_sub(last).min(TICK_MS),
            // After a pause. The game may not have carried out the last
            // move yet: the player is where he was or where he was sent.
            None if !near(at, self.seen) && !self.hung.is_some_and(|h| near(at, h)) => {
                return Outcome::Void;
            }
            None => {}
        }
        self.seen = at;
        self.step(at, world)
    }

    fn step(&mut self, at: [f32; 3], world: &mut impl World) -> Outcome {
        let late = self.spent > TELEPORT_MS;
        let next = match self.step {
            Step::Find | Step::Hang(_) => match world.ground(self.x, self.z) {
                Some(y) if y < SEA_FLOOR => {
                    world.note(&format!(
                        "teleport: water under {:.1}, {:.1} (floor {y:.2})",
                        self.x, self.z
                    ));
                    Step::Back(T::Water)
                }
                Some(y) => {
                    world.note(&format!(
                        "teleport: ground at {y:.2} under {:.1}, {:.1}",
                        self.x, self.z
                    ));
                    Step::Down([self.x, y + ABOVE_GROUND, self.z])
                }
                None => match self.step {
                    Step::Hang(since) if late || self.spent - since > HANG_MS => {
                        world.note("teleport: no ground under the waypoint");
                        Step::Back(T::NoGround)
                    }
                    Step::Find if late => {
                        world.note("teleport: the game did not move the player in time");
                        Step::Back(T::NoTeleport)
                    }
                    Step::Find => {
                        let above = [self.x, at[1].max(HANG), self.z];
                        if world.teleport(above) {
                            world.note(&format!(
                                "teleport: no ground yet under {:.1}, {:.1}; waiting at {:.1}",
                                self.x, self.z, above[1]
                            ));
                            self.hung = Some(above);
                            self.step = Step::Hang(self.spent);
                            return Outcome::Going(Some(T::TeleportWait));
                        }
                        Step::Find
                    }
                    hang => hang,
                },
            },
            Step::Down(to) => {
                if world.teleport(to) {
                    world.note(&format!(
                        "teleport: moved to {:.1}, {:.2}, {:.1}",
                        to[0], to[1], to[2]
                    ));
                    return Outcome::Done(T::Teleported);
                }
                if late {
                    world.note("teleport: the game did not move the player in time");
                    Step::Back(T::NoTeleport)
                } else {
                    Step::Down(to)
                }
            }
            back => back,
        };
        self.step = next;
        let (Step::Back(say), hung) = (next, self.hung) else {
            return Outcome::Going(None);
        };
        // Until the game agrees, however long it takes.
        if hung.is_some() {
            if !world.teleport(self.from) {
                return Outcome::Going(None);
            }
            world.note("teleport: the player is back where he was");
        }
        Outcome::Done(say)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const HOME: [f32; 3] = [10.0, 5.0, 20.0];

    struct Test {
        player: Option<u32>,
        at: [f32; 3],
        ground: Option<f32>,
        /// The game refuses to move the player.
        refuse: bool,
        now: u32,
    }

    impl World for Test {
        fn player(&self) -> Option<u32> {
            self.player
        }
        fn position(&self) -> Option<[f32; 3]> {
            self.player.map(|_| self.at)
        }
        fn ground(&self, _: f32, _: f32) -> Option<f32> {
            self.ground
        }
        fn teleport(&mut self, to: [f32; 3]) -> bool {
            if !self.refuse {
                self.at = to;
            }
            !self.refuse
        }
        fn note(&mut self, _: &str) {}
    }

    fn world() -> Test {
        Test {
            player: Some(1),
            at: HOME,
            ground: None,
            refuse: false,
            now: u32::MAX - 5_000,
        }
    }

    /// Ticks for `ms` of 20 ms each, until something other than going on.
    fn run(t: &mut Teleport, w: &mut Test, ms: u32, running: bool) -> Outcome {
        for _ in 0..ms / 20 {
            w.now = w.now.wrapping_add(20);
            match t.tick(w.now, running, w) {
                Outcome::Going(_) => {}
                over => return over,
            }
        }
        Outcome::Going(None)
    }

    fn hanging() -> (Teleport, Test) {
        let mut w = world();
        let mut t = Teleport::new(500.0, 600.0, &w).unwrap();
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Going(None));
        assert_eq!(w.at, [500.0, HANG, 600.0]);
        (t, w)
    }

    #[test]
    fn to_loaded_ground_at_once() {
        let mut w = world();
        w.ground = Some(8.9);
        let mut t = Teleport::new(500.0, 600.0, &w).unwrap();
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Done(T::Teleported));
        assert_eq!(w.at, [500.0, 9.0, 600.0]);
    }

    #[test]
    fn a_long_pause_above_the_waypoint_changes_nothing() {
        let (mut t, mut w) = hanging();
        assert_eq!(run(&mut t, &mut w, 600_000, false), Outcome::Going(None));
        assert_eq!(run(&mut t, &mut w, 5_000, true), Outcome::Going(None));
        w.ground = Some(3.0);
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Done(T::Teleported));
        // The order itself may wait for the end of the pause as well.
        let mut w = world();
        w.ground = Some(3.0);
        let mut t = Teleport::new(500.0, 600.0, &w).unwrap();
        assert_eq!(run(&mut t, &mut w, 600_000, false), Outcome::Going(None));
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Done(T::Teleported));
    }

    #[test]
    fn without_ground_or_over_water_the_player_goes_back() {
        let (mut t, mut w) = hanging();
        assert_eq!(
            run(&mut t, &mut w, HANG_MS + 1_000, true),
            Outcome::Done(T::NoGround)
        );
        assert_eq!(w.at, HOME);

        let (mut t, mut w) = hanging();
        w.ground = Some(-12.0);
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Done(T::Water));
        assert_eq!(w.at, HOME);

        // Water seen at once: nobody is moved.
        let mut w = world();
        w.ground = Some(-12.0);
        w.refuse = true;
        let mut t = Teleport::new(500.0, 600.0, &w).unwrap();
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Done(T::Water));
    }

    #[test]
    fn the_way_back_is_tried_until_the_game_agrees() {
        let (mut t, mut w) = hanging();
        w.refuse = true;
        let long = 4 * TELEPORT_MS;
        assert_eq!(run(&mut t, &mut w, long, true), Outcome::Going(None));
        assert_eq!(w.at, [500.0, HANG, 600.0]);
        w.refuse = false;
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Done(T::NoGround));
        assert_eq!(w.at, HOME);

        // The ground is there but the game never lets the player down.
        let (mut t, mut w) = hanging();
        w.refuse = true;
        w.ground = Some(3.0);
        assert_eq!(run(&mut t, &mut w, long, true), Outcome::Going(None));
        w.refuse = false;
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Done(T::NoTeleport));
        assert_eq!(w.at, HOME);
    }

    #[test]
    fn a_player_never_moved_is_left_alone() {
        let mut w = world();
        w.refuse = true;
        let mut t = Teleport::new(500.0, 600.0, &w).unwrap();
        assert_eq!(
            run(&mut t, &mut w, TELEPORT_MS + 1_000, true),
            Outcome::Done(T::NoTeleport)
        );
        assert_eq!(w.at, HOME);
        w.player = None;
        assert!(Teleport::new(500.0, 600.0, &w).is_none());
    }

    #[test]
    fn an_order_does_not_outlive_the_game_it_was_made_in() {
        // Another save, the same object of the player.
        let mut w = world();
        w.ground = Some(3.0);
        let mut t = Teleport::new(500.0, 600.0, &w).unwrap();
        run(&mut t, &mut w, 1_000, false);
        w.at = [-300.0, 2.0, 80.0];
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Void);
        assert_eq!(w.at, [-300.0, 2.0, 80.0]);
        // Another object, or none while the game loads.
        for player in [Some(2), None] {
            let (mut t, mut w) = hanging();
            w.player = player;
            assert_eq!(run(&mut t, &mut w, 100, false), Outcome::Void);
        }
        // The same while the player hangs: he is not taken back.
        let (mut t, mut w) = hanging();
        run(&mut t, &mut w, 1_000, false);
        w.at = [-300.0, 2.0, 80.0];
        assert_eq!(run(&mut t, &mut w, 100, true), Outcome::Void);
    }
}
