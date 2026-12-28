//! From the description to objects, strings and variables.

use std::collections::{BTreeSet, HashSet};

use serde::Serialize;

mod encounters;
mod rehearsal;
pub use rehearsal::{Rehearsal, Trial, rehearse};

use super::{
    CheckpointSpec, GoalKind, MissionSpec, Repeat, Start, bad, check_new_message, parse_guid,
    parse_hash,
};
use crate::game::{GameInstance, ResourceIndex};
use crate::hash::string_id;
use crate::identity;
use crate::level::edit::{GroupAt, add_group, as_one, current_group_at, new_guid, set_group};
use crate::level::{Location, TYPE_SIMGROUP};
use crate::logic_graph::LogicSchema;
use crate::resource::logic::TYPE_VARIABLE_DICTIONARY;
use crate::resource::simgroup::{Guid, Hash32, Object, SimGroup, Value};
use crate::resource::variabledictionary::VariableDictionary;
use crate::text::{self, NewString};
use crate::workspace::Workspace;
use crate::workspace::key::normalize_stream;
use crate::zone_ops::{self, NewStreamParams, StreamLoad};
use crate::{Error, Result};

/// The player character, the target of what a mission hands out.
pub(crate) const PLAYER_GUID: &str = "04bdc758713a65b141545a3032373358";
/// The stream with the `Item` of money.
const GLOBALS: &str = "gf2/globals_global";
/// The heading of an objective, "New Objective:".
const NEW_OBJECTIVE: u32 = 0x03f4_daba;
/// The first line of a failure (`checkpoint_mission_failed`), as in most
/// `CheckpointFailure` objects of the game.
const MISSION_FAILED: u32 = 0xcd89_a4c0;
/// The mesh of an objective's marker, as in every marker of the chapters.
const MARKER_EFFECT: &str = "882532fd882532fd882532fd882532fd";
/// The one message the game's autosave object hears.
const AUTOSAVE: &str = "cp_do_autosave_now";
/// The engine says a venue has a new owner.
const OWNER_CHANGED: &str = "iNeoMsgBuildingChangedOwner";
/// Seconds from the message that shows a goal to the check of its owner.
const OWNER_CHECK: f32 = 0.05;
/// The engine gives the player back after a respawn. Until then it empties the
/// queue of delayed messages (docs/analysis/story.md §3.5), so what follows a
/// restart waits for this one, as in the missions of the game.
pub(super) const RESPAWNED: &str = "iMsgPlayerTeleportControlEnabled";
/// The state between two goals; the goals are 1, 2, …, 0 is no mission.
const STATE_BETWEEN: i32 = 9;

/// The value of an attribute of a planned object.
#[derive(Debug, Clone, PartialEq)]
pub(super) enum Set {
    Value(Value),
    /// The GUID of another planned object.
    Object(usize),
    /// The CommonNPC created for a rescue, resolved during installation.
    Hostage,
}

/// How a planned object is made.
#[derive(Debug, Clone, Copy, PartialEq)]
pub(super) enum Make {
    /// Empty packets, as the schema lays the class out.
    New,
    /// A copy of the `Item` of money.
    Cash,
}

/// An object of the mission.
#[derive(Debug, Clone, PartialEq)]
pub(super) struct Planned {
    pub class: &'static str,
    pub make: Make,
    /// Position and scale, for a class placed in the world.
    pub at: Option<([f32; 3], [f32; 3])>,
    /// Packet class, attribute, value.
    pub set: Vec<(&'static str, u16, Set)>,
}

/// What [`create`] will make, for a look before it does.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Plan {
    /// Class names of the objects, in their order.
    pub objects: Vec<&'static str>,
    #[serde(serialize_with = "string_names")]
    pub strings: Vec<NewString>,
    /// Names of the variables; the first goes into saves.
    pub variables: Vec<String>,
    /// The messages of the mission.
    pub messages: Vec<String>,
    #[serde(skip)]
    pub(super) planned: Vec<Planned>,
}

fn string_names<S: serde::Serializer>(
    strings: &[NewString],
    s: S,
) -> std::result::Result<S::Ok, S::Error> {
    s.collect_seq(strings.iter().map(|n| &n.name))
}

/// What [`create`] made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Created {
    /// The SimGroup with the checkpoint (or with every object):
    /// `gf2/queens#6`, or the key of a new SimGroup.
    pub group: String,
    /// The SimGroup of the other objects, when it is another one.
    pub own_group: Option<String>,
    /// The new stream.
    pub stream: Option<String>,
    pub objects: Vec<CreatedObject>,
    /// The strings: name, tables.
    pub strings: Vec<(String, usize)>,
    /// The saved variable and its hash in saves.
    pub variable: (String, String),
    /// What to know: letters the fonts of the game lack.
    pub warnings: Vec<String>,
}

/// An object [`create`] made.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct CreatedObject {
    pub class: &'static str,
    /// Index in its SimGroup.
    pub object: usize,
    pub guid: String,
    /// Whether it is in the SimGroup of the new stream.
    pub own_stream: bool,
}

impl Created {
    /// The first object of a class.
    pub fn object(&self, class: &str) -> Option<&CreatedObject> {
        self.objects.iter().find(|o| o.class == class)
    }
}

struct Builder<'a> {
    spec: &'a MissionSpec,
    out: Vec<Planned>,
}

fn s(text: impl Into<String>) -> Set {
    Set::Value(Value::String(text.into()))
}
fn i(value: i32) -> Set {
    Set::Value(Value::Int(value))
}
fn f(value: f32) -> Set {
    Set::Value(Value::Float(value))
}
fn h(value: u32) -> Set {
    Set::Value(Value::Hash(Hash32(value)))
}
fn g(value: Guid) -> Set {
    Set::Value(Value::Guid(value))
}

impl Builder<'_> {
    fn msg(&self, what: &str) -> String {
        self.spec.message(what)
    }

    /// Adds an object whose attributes are all of the packet of its class.
    fn add(&mut self, class: &'static str, set: Vec<(u16, Set)>) -> usize {
        self.out.push(Planned {
            class,
            make: Make::New,
            at: None,
            set: set.into_iter().map(|(n, v)| (class, n, v)).collect(),
        });
        self.out.len() - 1
    }

    /// On `trigger`, every time, sends the messages after their delays.
    fn relay(&mut self, trigger: String, max_fires: i32, sends: &[(String, f32)]) {
        let mut set = vec![(0, s(trigger)), (1, i(max_fires))];
        for (k, (message, delay)) in sends.iter().enumerate() {
            let k = k as u16;
            if !message.is_empty() {
                set.push((3 + 2 * k, s(message.clone())));
            }
            set.push((4 + 2 * k, f(*delay)));
        }
        self.add("MultiManager", set);
    }

    /// Sends `then` once the player is back after the restart that `trigger`
    /// says. The gate forgets the respawns before this one first.
    fn after_respawn(&mut self, trigger: String, then: String) {
        let (rearm, respawn) = (self.msg("rearm"), self.msg("respawn"));
        self.relay(trigger, -1, &[(rearm.clone(), 0.0), (respawn.clone(), 0.0)]);
        self.add(
            "AndEventGate",
            vec![
                (0, s(respawn)),
                (1, s(RESPAWNED)),
                (4, s(then)),
                (6, s(rearm)),
            ],
        );
    }

    /// On `trigger` sends the message of the case the variable is at.
    fn switch(&mut self, trigger: String, variable: u32, cases: &[(i32, String)]) {
        let mut set = vec![(0, s(trigger)), (1, h(variable))];
        for (k, (value, message)) in cases.iter().enumerate() {
            let k = k as u16;
            set.push((5 + 3 * k, i(*value)));
            set.push((6 + 3 * k, s(message.clone())));
        }
        self.add("VariableSwitch", set);
    }

    fn set_variable(&mut self, trigger: String, variable: u32, value: i32) {
        self.add(
            "VariableOperator",
            vec![(0, s(trigger)), (2, h(variable)), (3, i(2)), (4, i(value))],
        );
    }

    fn placed(
        &mut self,
        class: &'static str,
        position: [f32; 3],
        scale: [f32; 3],
        mut set: Vec<(&'static str, u16, Set)>,
    ) {
        set.push(("CSystemCommands", 2, i(1)));
        set.push(("CSystemCommands", 3, i(1)));
        self.out.push(Planned {
            class,
            make: Make::New,
            at: Some((position, scale)),
            set,
        });
    }

    fn marker(&mut self, position: [f32; 3], show: String, hide: String) {
        let class = "UIHudMiniMapMarker";
        let mut set = vec![
            (class, 0, i(48)),
            (class, 4, i(1)),
            (class, 8, i(1)),
            (class, 9, s(show)),
            (class, 11, s(hide)),
            (class, 20, i(2)),
            (class, 23, g(parse_guid(MARKER_EFFECT).expect("a constant"))),
            (class, 24, i(1)),
            (class, 27, f(-1.0)),
            (class, 28, f(-1.0)),
            (class, 29, i(7)),
        ];
        if let Some(city) = city_of(&self.spec.level) {
            set.push((class, 21, s(city)));
        }
        self.placed(class, position, [1.0; 3], set);
    }

    /// A box that hears `enable` and `disable` and says when the player
    /// comes in, on foot or in a car.
    fn trigger_box(
        &mut self,
        position: [f32; 3],
        size: [f32; 3],
        enable: String,
        disable: String,
        entered: String,
    ) {
        self.placed(
            "TriggerBox",
            position,
            size,
            vec![
                ("TriggerBase", 1, s(enable)),
                ("TriggerBase", 2, s(disable)),
                ("TriggerBase", 4, s(entered)),
                ("TriggerBase", 6, i(-1)),
                ("TriggerBase", 10, f(0.2)),
                ("TriggerFilter", 0, i(6)),
            ],
        );
    }

    fn checkpoint(&mut self, cp: CheckpointSpec) -> usize {
        let class = "Checkpoint";
        let set = vec![
            (class, 0, s(self.spec.title.trim())),
            (class, 1, i(cp.number)),
            (class, 3, i(cp.chapter)),
            (class, 7, s(self.msg("start"))),
            (class, 8, s(self.msg("loaded"))),
            (class, 9, s(self.msg("started"))),
            (class, 10, s(self.msg("restarted"))),
            ("CSystemCommands", 2, i(1)),
            ("CSystemCommands", 3, i(1)),
        ];
        self.out.push(Planned {
            class,
            make: Make::New,
            at: None,
            set,
        });
        self.out.len() - 1
    }

    /// The objects of the start. In a mission that remembers its state every
    /// start is an offer: it works while the mission is not done and not on.
    fn start(&mut self, plain: bool, done: u32, state: u32, after: Option<u32>) {
        let spec = self.spec;
        let offer = if plain {
            self.msg("start")
        } else {
            self.msg("offer")
        };
        match &spec.start {
            Start::Load { delay } => {
                self.add("TriggerAuto", vec![(0, s(offer)), (1, f(*delay))]);
            }
            Start::Signal(signal) => {
                let fires = if plain { 1 } else { -1 };
                self.relay(signal.message.clone(), fires, &[(offer, 1.0)]);
            }
            Start::Place(_) => {
                let on_load = if let Some(previous) = after {
                    // Same check when entering the city from a save and
                    // when the previous job fires its completion relay.
                    self.switch(self.msg("unlock"), previous, &[(1, offer)]);
                    self.msg("unlock")
                } else {
                    offer
                };
                self.add("TriggerAuto", vec![(0, s(on_load)), (1, f(2.0))]);
            }
        }
        if plain {
            return;
        }
        let place = matches!(spec.start, Start::Place(_));
        let free = if place {
            self.msg("offered")
        } else {
            self.msg("start")
        };
        if spec.repeat == Repeat::Once {
            self.switch(self.msg("offer"), done, &[(0, self.msg("new"))]);
            self.switch(self.msg("new"), state, &[(0, free.clone())]);
        } else {
            self.switch(self.msg("offer"), state, &[(0, free.clone())]);
        }
        if let Start::Place(p) = &spec.start {
            let taken = self.msg("taken");
            self.marker(p.position, free.clone(), taken.clone());
            self.trigger_box(p.position, p.size, free, taken.clone(), self.msg("start"));
            self.relay(self.msg("start"), -1, &[(taken, 0.0)]);
        }
    }

    /// Opening a door and spawning an NPC are acknowledgements from the
    /// game. Neither event can be replaced by entering a marker.
    fn rescue_goal(
        &mut self,
        state: u32,
        n: usize,
        p: super::Place,
        hide: String,
        done: String,
        rescue: &super::Rescue,
    ) {
        let show = goal_shown(self.spec, n);
        match n {
            0 => {
                self.trigger_box(p.position, p.size, show, hide, self.msg("trydoor"));
                if rescue.bank.is_some() {
                    // The vault has a permanent opening. No Door means no
                    // unlock request and no fabricated Door.18 response.
                    self.relay(self.msg("trydoor"), 1, &[(done, 0.)]);
                } else {
                    self.relay(self.msg("trydoor"), 1, &[(rescue.unlock(), 0.)]);
                    self.switch(self.msg("opened"), state, &[(1, done)]);
                }
            }
            1 => {
                // SpawnPoint sends the actor as message data. The settings
                // and pose need that original message, not a relay.
                let spawn = self.msg("host_spawned");
                self.relay(show, 1, &[(self.msg("request"), 0.1)]);
                self.switch(spawn.clone(), state, &[(2, self.msg("present"))]);
                self.add(
                    "ChangeNPCSettings",
                    vec![(0, s(spawn.clone())), (15, s(self.msg("dead"))), (28, i(3))],
                );
                let fail = self.msg("fail");
                self.switch(
                    self.msg("dead"),
                    state,
                    &[(2, fail.clone()), (STATE_BETWEEN, fail.clone()), (3, fail)],
                );
                let c = "InterestingObject";
                let mut attrs = vec![
                    (c, 1, s(self.msg("freed"))),
                    (c, 2, s(spawn)),
                    (c, 6, s("ambient_watch_nervous")),
                    (c, 10, i(1)),
                    (c, 11, i(0x16)),
                    (c, 12, i(15)),
                    (c, 13, f(3.)),
                    (c, 14, f(-1.)),
                    (c, 16, i(1)),
                    (c, 17, f(1.)),
                    (c, 18, f(-1.)),
                    (c, 19, f(0.5)),
                ];
                attrs.extend((21..=24).map(|k| (c, k, f(100.))));
                self.placed(c, p.position, [1.; 3], attrs);
                self.trigger_box(
                    p.position,
                    p.size,
                    self.msg("present"),
                    hide,
                    self.msg("release"),
                );
                self.switch(self.msg("release"), state, &[(2, done.clone())]);
                self.relay(done, 1, &[(self.msg("freed"), 0.)]);
            }
            _ => {
                if let Some(bank) = rescue.bank.as_ref().filter(|b| b.escort) {
                    self.escort(p, bank.extraction(), show, hide);
                } else {
                    self.trigger_box(p.position, p.size, show, hide, self.msg("exit"));
                }
                self.switch(self.msg("exit"), state, &[(3, done)]);
            }
        }
    }

    /// The goals of a mission that remembers which of them is on.
    fn goals(&mut self, state: u32) -> Result<()> {
        let spec = self.spec;
        for (n, goal) in spec.goals.iter().enumerate() {
            let number = n as i32 + 1;
            let show = goal_shown(spec, n);
            let hide = self.msg(&format!("hide{number}"));
            let done = self.msg(&format!("done{number}"));
            self.set_variable(show.clone(), state, number);
            self.add(
                "UIHudObjective",
                vec![
                    (0, s(show.clone())),
                    (1, s(hide.clone())),
                    (2, h(NEW_OBJECTIVE)),
                    (3, h(string_id(&spec.objective_string(n)))),
                ],
            );
            if let Some(position) = goal.marker() {
                self.marker(position, show.clone(), hide.clone());
            }
            self.encounter(n, state)?;
            match &goal.kind {
                GoalKind::Hold { .. } => self.hold(n, state),
                GoalKind::Reach(p) => {
                    if let Some(rescue) = &spec.rescue {
                        self.rescue_goal(state, n, *p, hide.clone(), done.clone(), rescue);
                    } else {
                        self.trigger_box(p.position, p.size, show, hide.clone(), done.clone());
                    }
                }
                GoalKind::Own { venue, family, .. } => {
                    let family = string_id(family.trim());
                    // It may be so already when the goal appears; later the
                    // engine says when an owner changes. The game can give
                    // `show` to this test before the objective and the marker
                    // have it: a goal done then would hide them first and
                    // leave them on the screen. So the test comes after it.
                    let check = self.msg(&format!("check{number}"));
                    self.relay(show, -1, &[(check.clone(), OWNER_CHECK)]);
                    let owned = self.msg(&format!("owned{number}"));
                    for test in [check, OWNER_CHANGED.into()] {
                        self.add(
                            "TestBuildingOwnership",
                            vec![
                                (0, i(*venue)),
                                (1, h(family)),
                                (2, s(test)),
                                (3, s(owned.clone())),
                            ],
                        );
                    }
                    self.switch(owned, state, &[(number, done.clone())]);
                }
                GoalKind::Signal { signal, .. } => {
                    self.switch(signal.message.clone(), state, &[(number, done.clone())]);
                }
            }
            self.set_variable(hide.clone(), state, STATE_BETWEEN);
            if let Some(route) = spec.alternative(n + 1)
                && let Some(message) = &route.when
            {
                let alternate = self.msg(&format!("alt{number}"));
                self.switch(message.clone(), state, &[(number, alternate.clone())]);
                self.relay(
                    alternate,
                    -1,
                    &[(hide.clone(), 0.0), (goal_shown(spec, route.to - 1), 0.5)],
                );
            }
            let next = match spec.successor(n + 1) {
                Some(to) => (goal_shown(spec, to - 1), 0.5),
                None => (self.msg("reached"), 0.0),
            };
            self.relay(
                done,
                if spec.rescue.is_some() { 1 } else { -1 },
                &[(hide, 0.0), next],
            );
        }
        Ok(())
    }

    /// The failure: the goals go, the player sees why, and it starts again.
    fn failure(&mut self, state: u32, checkpoint: Option<usize>) {
        let spec = self.spec;
        let Some(fail) = &spec.fail else { return };
        let failed = self.msg("fail");
        let reason = string_id(&self.msg("failed"));
        if let Some(seconds) = fail.time_limit {
            self.add(
                "MissionTimer",
                vec![
                    (0, s(self.msg("ready"))),
                    (1, s(self.msg("stop"))),
                    (3, f(seconds)),
                    (5, i(1)),
                    (6, i(1)),
                    (7, s(failed.clone())),
                ],
            );
        }
        for signal in &fail.signals {
            let cases: Vec<(i32, String)> = (1..=spec.goals.len() as i32)
                .map(|n| (n, failed.clone()))
                .collect();
            self.switch(signal.message.clone(), state, &cases);
        }
        // Twice: a goal that was about to appear goes too.
        let reset = self.msg("reset");
        let mut sends = vec![(reset.clone(), 0.0), (reset, 1.0)];
        match checkpoint {
            // The game shows the reason and starts the checkpoint again.
            Some(own) => {
                self.add(
                    "CheckpointFailure",
                    vec![
                        (0, h(MISSION_FAILED)),
                        (1, h(reason)),
                        (2, Set::Object(own)),
                        (3, s(failed.clone())),
                    ],
                );
            }
            None => {
                self.add("UIFanfare", vec![(0, s(failed.clone())), (1, h(reason))]);
                // A place is offered again, everything else starts again.
                let again = if matches!(spec.start, Start::Place(_)) {
                    "offer"
                } else {
                    "start"
                };
                // The specific requester has only one spawn per level load.
                if spec.rescue.is_none() {
                    sends.push((self.msg(again), 5.0));
                }
            }
        }
        self.relay(failed, -1, &sends);
    }

    /// Everything off the screen and the state of a mission that is not on.
    fn reset(&mut self, state: u32) {
        let mut sends: Vec<(String, f32)> = (1..=self.spec.goals.len())
            .map(|n| (self.msg(&format!("hide{n}")), 0.0))
            .collect();
        if self
            .spec
            .fail
            .as_ref()
            .is_some_and(|f| f.time_limit.is_some())
        {
            sends.push((self.msg("stop"), 0.0));
        }
        sends.push((self.msg("idle"), 0.1));
        self.relay(self.msg("reset"), -1, &sends);
        self.set_variable(self.msg("idle"), state, 0);
    }

    fn reward(&mut self) -> Result<()> {
        let player = parse_guid(PLAYER_GUID)?;
        let reached = if self.spec.rescue.is_some() {
            self.relay(
                self.msg("reached"),
                1,
                &[(self.msg("payout"), 0.), (self.msg("host_join"), 0.)],
            );
            self.msg("payout")
        } else {
            self.msg("reached")
        };
        let give = |b: &mut Self, item: Set, flags: i32| {
            b.out.push(Planned {
                class: "GiveItemRelay",
                make: Make::New,
                at: None,
                set: vec![
                    ("AttributeRelay", 2, g(player)),
                    ("GiveItemRelay", 0, s(reached.clone())),
                    ("GiveItemRelay", 1, item),
                    ("GiveItemRelay", 2, i(1)),
                    ("GiveItemRelay", 3, i(flags)),
                ],
            });
        };
        if let Some(amount) = self.spec.reward.money {
            self.out.push(Planned {
                class: "Item",
                make: Make::Cash,
                at: None,
                set: vec![("Item", 4, i(amount))],
            });
            let cash = self.out.len() - 1;
            give(self, Set::Object(cash), 4);
        }
        for weapon in &self.spec.reward.weapons {
            let weapon = parse_guid(weapon)?;
            // In the hand, and given even if the player has one.
            give(self, g(weapon), 5);
        }
        Ok(())
    }

    fn end(&mut self, plain: bool, done: u32) -> Result<()> {
        let spec = self.spec;
        let reached = self.msg("reached");
        self.set_variable(reached.clone(), done, 1);
        if spec.complete.is_some() {
            self.add(
                "UIFanfare",
                vec![
                    (0, s(reached.clone())),
                    (1, h(string_id(&self.msg("complete")))),
                ],
            );
        }
        self.reward()?;
        let mut sends = vec![
            (AUTOSAVE.to_owned(), 3.0),
            (spec.next.clone().unwrap_or_default(), 5.0),
        ];
        if !plain {
            sends.push((self.msg("reset"), 0.0));
            if spec.repeat == Repeat::Always && matches!(spec.start, Start::Place(_)) {
                sends.push((self.msg("offer"), 10.0));
            }
        }
        self.relay(reached, -1, &sends);
        Ok(())
    }
}

/// The message that puts goal `n` (from 0) on the screen.
pub(super) fn goal_shown(spec: &MissionSpec, n: usize) -> String {
    match n {
        0 => spec.message("ready"),
        n => spec.message(&format!("goal{}", n + 1)),
    }
}

/// How the markers of a level name their city.
fn city_of(level: &str) -> Option<&'static str> {
    match normalize_stream(level).as_str() {
        "gf2/queens" => Some("newyork"),
        "gf2/miami" => Some("florida"),
        "gf2/cuba" => Some("cuba"),
        _ => None,
    }
}

/// Hashes of the two variables: given or made from the name, not in `used`.
fn variable_hashes(spec: &MissionSpec, used: &dyn Fn(u32) -> bool) -> Result<(u32, u32)> {
    let free = |name: &str, not: u32| {
        (0u32..)
            .map(|n| string_id(&format!("doctor-toolkit:mission:{name}:{n}")))
            .find(|&h| h != 0 && h != not && !used(h))
            .expect("four milliards of hashes")
    };
    let done = match &spec.variable {
        Some(text) => {
            let given = parse_hash(text)?;
            if used(given) {
                return Err(bad(format!(
                    "the variable hash {given:08x} is taken by another variable of the game: leave it out or give another"
                )));
            }
            given
        }
        None => free(&spec.done_variable(), 0),
    };
    Ok((done, free(&spec.state_variable(), done)))
}

fn planned(spec: &MissionSpec, done: u32, state: u32) -> Result<Vec<Planned>> {
    planned_after(spec, done, state, None)
}

fn planned_after(
    spec: &MissionSpec,
    done: u32,
    state: u32,
    after: Option<u32>,
) -> Result<Vec<Planned>> {
    let plain = spec.is_plain();
    if after.is_some()
        && (spec.checkpoint.is_some()
            || spec.repeat != Repeat::Once
            || !matches!(spec.start, Start::Place(_)))
    {
        return Err(bad(
            "a chained job must start at a place, run once and have no checkpoint",
        ));
    }
    let mut b = Builder {
        spec,
        out: Vec::new(),
    };
    let (start, ready) = (spec.message("start"), spec.message("ready"));
    let checkpoint = spec.checkpoint.map(|cp| b.checkpoint(cp));
    b.start(plain, done, state, after);
    let autosave = || (AUTOSAVE.to_owned(), 4.0);
    if checkpoint.is_some() {
        let (started, restarted) = (spec.message("started"), spec.message("restarted"));
        let returned = spec.message("returned");
        b.relay(started.clone(), -1, &[(ready.clone(), 2.0)]);
        if plain {
            b.relay(returned.clone(), -1, &[(ready.clone(), 2.0)]);
        } else {
            // After a death, a failure or a loaded save. A mission already
            // done stays done: its checkpoint is current until the next one.
            let again = if spec.repeat == Repeat::Once {
                let again = spec.message("again");
                b.switch(restarted, done, &[(0, again.clone())]);
                again
            } else {
                restarted
            };
            b.after_respawn(again, returned.clone());
            let mut sends = vec![(spec.message("reset"), 0.0), (ready.clone(), 2.0)];
            if matches!(spec.start, Start::Place(_)) {
                sends.push((spec.message("taken"), 0.0));
            }
            b.relay(returned.clone(), -1, &sends);
        }
        b.relay(started, -1, &[autosave()]);
    } else {
        if !plain {
            // On from now: a second offer finds it taken.
            b.set_variable(start.clone(), state, STATE_BETWEEN);
        }
        b.relay(start.clone(), -1, &[(ready.clone(), 2.0)]);
        if !plain && spec.rescue.is_none() {
            // The game drops the messages that wait when the player comes back
            // from the hospital, and a mission between two of them would stay
            // there: such a one is offered again.
            let (rearm, returned) = (spec.message("rearm"), spec.message("returned"));
            b.after_respawn(start, returned.clone());
            if spec.fail.is_some() {
                let armed = [(rearm.clone(), 0.0), (spec.message("respawn"), 0.0)];
                b.relay(spec.message("fail"), -1, &armed);
            }
            b.relay(ready.clone(), -1, &[(rearm, 0.0)]);
            let sends = [(spec.message("reset"), 0.0), (spec.message("offer"), 2.0)];
            b.relay(returned, -1, &sends);
        }
    }
    if plain {
        let GoalKind::Reach(p) = &spec.goals[0].kind else {
            unreachable!("a plain mission has a place to reach");
        };
        let reached = spec.message("reached");
        b.add(
            "UIHudObjective",
            vec![
                (0, s(ready.clone())),
                (1, s(reached.clone())),
                (2, h(NEW_OBJECTIVE)),
                (3, h(string_id(&spec.objective_string(0)))),
            ],
        );
        b.marker(p.position, ready.clone(), reached.clone());
        b.trigger_box(p.position, p.size, ready, reached.clone(), reached);
    } else {
        b.goals(state)?;
        b.failure(state, checkpoint);
        b.reset(state);
    }
    b.end(plain, done)?;
    if plain {
        // Last: the objects before stay in the order of the first example.
        b.after_respawn(spec.message("restarted"), spec.message("returned"));
    }
    Ok(b.out)
}

/// Refuses a message of the maker that has the name of one the mission uses
/// inside: `dq_offer` as the start of the mission `dq` would start the offer
/// it is, over and over.
fn own_names(spec: &MissionSpec, done: u32, state: u32) -> Result<()> {
    // The mission with other names in place of the maker's: what is left
    // with its prefix is its own.
    let mut other = spec.clone();
    let mut given: Vec<(String, String)> = Vec::new();
    let mut take = |what: String, message: &mut String| {
        let name = format!("_given_{}", given.len());
        given.push((what, std::mem::replace(message, name)));
    };
    if let Start::Signal(s) = &mut other.start {
        // The plain mission starts once, by the message of this name too.
        if !(spec.is_plain() && s.message.eq_ignore_ascii_case(&spec.message("start"))) {
            take("the start".into(), &mut s.message);
        }
    }
    for (i, goal) in other.goals.iter_mut().enumerate() {
        if let Some(message) = &mut goal.on_complete {
            take(format!("goal {} completion", i + 1), message);
        }
        for call in goal.waves.iter_mut().filter_map(|w| w.call.as_mut()) {
            take(format!("goal {} reinforcement", i + 1), call);
        }
        if let GoalKind::Signal { signal, .. } = &mut goal.kind {
            take(format!("goal {}", i + 1), &mut signal.message);
        }
    }
    for route in &mut other.routes {
        if let Some(message) = &mut route.when {
            take(format!("goal {} branch", route.from), message);
        }
    }
    for s in other.fail.iter_mut().flat_map(|f| &mut f.signals) {
        take("the failure".into(), &mut s.message);
    }
    if given.is_empty() {
        return Ok(());
    }
    let own: std::collections::HashSet<u32> = planned(&other, done, state)?
        .iter()
        .flat_map(|o| &o.set)
        .filter_map(|(_, _, v)| match v {
            Set::Value(Value::String(m)) => Some(string_id(m)),
            _ => None,
        })
        .collect();
    for (what, message) in given {
        if own.contains(&string_id(&message)) {
            return Err(bad(format!(
                "{what}: the mission `{}` uses the message `{message}` itself: take another name",
                spec.id
            )));
        }
    }
    Ok(())
}

/// What the mission will be made of. Checks the description and its names;
/// reads nothing of the game.
pub fn plan(spec: &MissionSpec) -> Result<Plan> {
    spec.validate()?;
    let (done, state) = variable_hashes(spec, &|_| false)?;
    own_names(spec, done, state)?;
    let objects = planned(spec, done, state)?;
    let prefix = format!("{}_", spec.id.to_ascii_lowercase());
    let mut messages: Vec<String> = Vec::new();
    for o in &objects {
        for (_, _, v) in &o.set {
            if let Set::Value(Value::String(m)) = v
                && m.to_ascii_lowercase().starts_with(&prefix)
                && !messages.contains(m)
                && *m != spec.title.trim()
            {
                check_new_message(m)?;
                messages.push(m.clone());
            }
        }
    }
    let mut variables = vec![spec.done_variable()];
    if !spec.is_plain() {
        variables.push(spec.state_variable());
    }
    Ok(Plan {
        objects: objects.iter().map(|o| o.class).collect(),
        strings: spec.strings(),
        variables,
        messages,
        planned: objects,
    })
}

const CLASS_CHECKPOINT: u32 = 0xdc24_db08;

/// The SimGroup of the level that a mission goes into: the one with the
/// checkpoints; without any, the first.
fn level_group(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    level: &str,
) -> Result<(Option<Location>, bool)> {
    let Some(stream) = game.find_stream(level) else {
        return Err(bad(format!(
            "there is no level {level} in the game: a mission goes into gf2/queens (New York), gf2/miami or gf2/cuba"
        )));
    };
    let mut first = None;
    for e in &index.entries {
        if e.stream as usize != stream || e.header.type_id != TYPE_SIMGROUP {
            continue;
        }
        let at = Location {
            stream,
            resource: e.resource as usize,
        };
        let group = current_group_at(game, ws, &GroupAt::Game(at))?;
        if group.objects.iter().any(|o| o.class == CLASS_CHECKPOINT) {
            return Ok((Some(at), true));
        }
        first.get_or_insert(at);
    }
    Ok((first, false))
}

/// The `Item` of money of the game.
fn cash(game: &GameInstance, index: &ResourceIndex, ws: &Workspace) -> Result<(SimGroup, usize)> {
    let item = string_id("Item");
    let is_cash = |g: &SimGroup, o: &Object| {
        o.class == item
            && matches!(g.attr(o, item, 0), Some(Value::String(n)) if n.eq_ignore_ascii_case("cash"))
    };
    if let Some(stream) = game.find_stream(GLOBALS) {
        for e in &index.entries {
            if e.stream as usize != stream || e.header.type_id != TYPE_SIMGROUP {
                continue;
            }
            let at = GroupAt::Game(Location {
                stream,
                resource: e.resource as usize,
            });
            let group = current_group_at(game, ws, &at)?;
            if let Some(n) = group.objects.iter().position(|o| is_cash(&group, o)) {
                return Ok((group, n));
            }
        }
    }
    Err(bad(format!(
        "the money of the reward needs the item `Cash` of {GLOBALS}, and it is not there"
    )))
}

/// The dictionary of the level and the hashes every dictionary uses.
fn dictionaries(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &Workspace,
    level: usize,
) -> Result<(Option<usize>, HashSet<u32>, HashSet<String>)> {
    let mut own = None;
    let (mut hashes, mut names) = (HashSet::new(), HashSet::new());
    for e in &index.entries {
        if e.header.type_id != TYPE_VARIABLE_DICTIONARY {
            continue;
        }
        let (stream, resource) = (e.stream as usize, e.resource as usize);
        if stream == level {
            own.get_or_insert(resource);
        }
        let dict = VariableDictionary::parse(&ws.current_data(game, stream, resource)?)?;
        for v in dict.variables {
            hashes.insert(v.hash.0);
            names.insert(v.name.to_ascii_lowercase());
        }
    }
    Ok((own, hashes, names))
}

fn write_object(
    group: &mut SimGroup,
    planned: &Planned,
    guid: Guid,
    guids: &[Guid],
    cash: Option<&(SimGroup, usize)>,
    host: Option<Guid>,
) -> Result<usize> {
    let class = string_id(planned.class);
    let object = match (planned.make, cash) {
        (Make::Cash, Some((source, n))) => group.copy_object_from(source, *n, guid)?,
        (Make::Cash, None) => return Err(bad("the item of money was not read")),
        (Make::New, _) => {
            let layout = LogicSchema::gf2()
                .layout(class)
                .ok_or_else(|| bad(format!("the schema has no layout of {}", planned.class)))?;
            group.push_object(class, guid, layout)?
        }
    };
    if let Some((position, scale)) = planned.at {
        let mut m = [[0.0; 4]; 4];
        for k in 0..3 {
            m[k][k] = scale[k];
            m[3][k] = position[k];
        }
        m[3][3] = 1.0;
        group.set_transform(object, m)?;
    }
    for (packet, index, set) in &planned.set {
        let value = match set {
            Set::Value(v) => v.clone(),
            Set::Object(n) => Value::Guid(guids[*n]),
            Set::Hostage => Value::Guid(host.ok_or_else(|| bad("rescue has no recruit"))?),
        };
        group.set_class_attr(object, string_id(packet), *index, Some(value))?;
    }
    Ok(object)
}

/// Makes the mission in the workspace, as one undoable operation; an error
/// leaves the workspace as it was. `taken` says which object GUIDs the game
/// has.
pub fn create(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &MissionSpec,
    taken: &dyn Fn(&Guid) -> bool,
) -> Result<Created> {
    create_after(game, index, ws, spec, taken, None, |hint| hint.english())
}

/// The immediately preceding job must have been installed in this batch.
/// Use its actual key, including any collision resolved by the dictionary.
pub(crate) fn create_after(
    game: &GameInstance,
    index: &ResourceIndex,
    ws: &mut Workspace,
    spec: &MissionSpec,
    taken: &dyn Fn(&Guid) -> bool,
    previous: Option<&Created>,
    render: fn(super::rescue::Hint<'_>) -> String,
) -> Result<Created> {
    let checked = plan(spec)?;
    let level = normalize_stream(spec.level.trim());
    let (at, has_checkpoints) = level_group(game, index, ws, &level)?;
    let level_index = game.find_stream(&level).expect("level_group found it");
    if spec.checkpoint.is_some() && !has_checkpoints {
        return Err(bad(format!(
            "{level} has no checkpoints: a mission of the story goes into the root stream of a city (gf2/queens, gf2/miami, gf2/cuba); leave the checkpoint out for a mission beside the story"
        )));
    }
    if let Some(cp) = &spec.checkpoint
        && let Some(taken) = super::check::checkpoints(game, index, ws)?
            .into_iter()
            .find(|c| c.number == cp.number)
    {
        return Err(bad(format!(
            "the checkpoint number {} is taken by `{}`: choose a free one (105 to 108 are free between 104 and 109 of New York)",
            cp.number, taken.title
        )));
    }
    let (dictionary, used_hashes, used_names) = dictionaries(game, index, ws, level_index)?;
    let dictionary = dictionary.ok_or_else(|| {
        bad(format!(
            "{level} has no variable dictionary, so a mission in it could not be saved: choose gf2/queens, gf2/miami or gf2/cuba"
        ))
    })?;
    if used_names.contains(&spec.done_variable().to_ascii_lowercase()) {
        return Err(bad(format!(
            "there is already a mission `{}` (the variable `{}`): choose another short name, or undo the first one",
            spec.id,
            spec.done_variable()
        )));
    }
    let (done, state) = variable_hashes(spec, &|h| used_hashes.contains(&h))?;
    let after = previous.map(|p| parse_hash(&p.variable.1)).transpose()?;
    let objects = planned_after(spec, done, state, after)?;
    let cash = objects
        .iter()
        .any(|o| o.make == Make::Cash)
        .then(|| cash(game, index, ws))
        .transpose()?;

    as_one(
        ws,
        |ws| {
            let (notes, host) = if let Some(rescue) = &spec.rescue {
                super::rescue::install(game, index, ws, spec, rescue, taken, render)?
            } else {
                (Vec::new(), None)
            };
            // Where the objects go.
            let own_stream = spec
                .stream
                .as_deref()
                .map(str::trim)
                .filter(|s| !s.is_empty())
                .map(normalize_stream);
            let own = match &own_stream {
                Some(name) => {
                    if game.find_stream(name).is_none() && ws.new_stream(name).is_none() {
                        zone_ops::add_stream(
                            game,
                            ws,
                            &NewStreamParams {
                                name: name.clone(),
                                parent: level.clone(),
                                load: StreamLoad::AutoLoad,
                                ..NewStreamParams::default()
                            },
                        )?;
                    }
                    Some(add_group(game, index, ws, name, None, taken)?.key)
                }
                None => None,
            };
            let root = match at {
                Some(at) => GroupAt::Game(at),
                None => GroupAt::Added(add_group(game, index, ws, &level, None, taken)?.key),
            };
            let in_root = |o: &Planned| own.is_none() || o.class == "Checkpoint";

            // GUIDs first: objects name each other.
            let mut root_group = current_group_at(game, ws, &root)?;
            let seed = format!("{level}/mission/{}", spec.id.to_ascii_lowercase());
            let mut guids: Vec<Guid> = Vec::new();
            for n in 0..objects.len() {
                let guid = new_guid(ws, &root_group, &format!("{seed}/{n}"), &|g| {
                    taken(g) || guids.contains(g)
                });
                guids.push(guid);
            }
            let mut own_group = match &own {
                Some(key) => Some(current_group_at(game, ws, &GroupAt::Added(key.clone()))?),
                None => None,
            };
            let mut made = Vec::new();
            for (o, guid) in objects.iter().zip(&guids) {
                let here = in_root(o);
                let group = if here {
                    &mut root_group
                } else {
                    own_group.as_mut().expect("the own SimGroup was made")
                };
                let object = write_object(group, o, *guid, &guids, cash.as_ref(), host)?;
                made.push(CreatedObject {
                    class: o.class,
                    object,
                    guid: guid.to_string(),
                    own_stream: !here,
                });
            }

            // Strings, variables, objects.
            let tables = text::language_tables(game, index)?;
            let strings = text::plan_add_all(game, ws, index, &tables, &checked.strings)?;
            strings.commit(ws, game)?;
            let mut dict =
                VariableDictionary::parse(&ws.current_data(game, level_index, dictionary)?)?;
            // Kind 1 goes into saves (docs/formats/save.md §4).
            dict.insert(&spec.done_variable(), done, 1, 0)?;
            if checked.variables.len() > 1 {
                dict.insert(&spec.state_variable(), state, 0, 0)?;
            }
            ws.set_resource(
                game,
                level_index,
                dictionary,
                dict.encode(),
                &format!("Add the variables of the mission {}", spec.id),
            )?;
            let label = format!("Add the objects of the mission {}", spec.id);
            if made.iter().any(|o| !o.own_stream) {
                set_group(game, ws, &root, &root_group, &label)?;
            }
            if let (Some(key), Some(group)) = (&own, &own_group) {
                set_group(game, ws, &GroupAt::Added(key.clone()), group, &label)?;
            }
            identity::keep(ws);

            // Missing language tables are reported below. Checking their
            // unused translations against the installed fonts gives false
            // alarms (for example Cyrillic on a Latin-only installation).
            let texts = strings
                .added
                .iter()
                .flat_map(|a| &a.tables)
                .flat_map(|(_, rows)| rows.iter().map(|(_, text)| text.as_str()));
            let mut warnings = notes;
            if !texts.clone().all(str::is_ascii) {
                warnings.extend(text::FontCoverage::read(game, ws, index).warning(texts));
            }
            let there: BTreeSet<&str> = strings
                .added
                .iter()
                .flat_map(|a| &a.tables)
                .flat_map(|(_, texts)| texts.iter().map(|(code, _)| code.as_str()))
                .collect();
            let asked: BTreeSet<&str> = checked
                .strings
                .iter()
                .flat_map(|n| n.translations.keys().map(String::as_str))
                .collect();
            let unused: Vec<&str> = asked.difference(&there).copied().collect();
            if !unused.is_empty() {
                let there: Vec<&str> = there.into_iter().collect();
                warnings.push(format!(
                    "the game has no strings in {}: these translations are left out (it has {})",
                    unused.join(", "),
                    there.join(", ")
                ));
            }
            Ok(Created {
                group: match &root {
                    GroupAt::Game(at) => format!("{level}#{}", at.resource),
                    GroupAt::Added(key) => key.to_string(),
                },
                own_group: own.as_ref().map(ToString::to_string),
                stream: own_stream,
                objects: made,
                strings: strings
                    .added
                    .iter()
                    .map(|a| (a.name.clone(), a.tables.len()))
                    .collect(),
                variable: (spec.done_variable(), format!("{done:08x}")),
                warnings,
            })
        },
        |_| format!("Create the mission {}: {}", spec.id, spec.title.trim()),
    )
    .map_err(|e| match e {
        Error::InvalidArgument(t) => bad(format!("the mission was not made: {t}")),
        other => other,
    })
}
