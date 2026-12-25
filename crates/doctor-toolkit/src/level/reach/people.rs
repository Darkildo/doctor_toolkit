//! Who is sent where, as the objects of the SimGroups say it.
//!
//! A `SpawnPoint` says a message when its character appears (attribute 6),
//! with the character in the data of the message. A `GuardRelay` that hears
//! it gives him a post at its own place, an `InterestingObjectRelay` offers
//! him the scene point of its attribute 1; both also take one named target
//! (`AttributeRelay` attribute 2: the template of the character). Handlers:
//! `data/gf2/class_behavior.toml`. What goes through other messages (a
//! signal minutes later, a script) is not followed: the character may be
//! anywhere by then.

use std::collections::HashMap;

use serde::Serialize;

use crate::hash::string_id;
use crate::npc::{class, guid, string, word};
use crate::resource::simgroup::{Guid, SimGroup};

/// The bit of `GuardRelay` attribute 3: the post is where he stands.
const POST_IS_HERE: u32 = 0x1_0000;

/// What a character is sent to.
#[derive(Debug, Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash, Serialize)]
#[serde(rename_all = "snake_case")]
pub enum Errand {
    /// The post of a `GuardRelay`.
    Post,
    /// The scene point of an `InterestingObjectRelay`.
    Scene,
}

impl Errand {
    pub fn name(self) -> &'static str {
        match self {
            Self::Post => "post",
            Self::Scene => "scene",
        }
    }
}

/// A character who is sent from where he appears to another place.
#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Sent {
    pub errand: Errand,
    /// SimGroup of the place he appears at, among those given.
    #[serde(skip)]
    pub group: usize,
    /// The `SpawnPoint`.
    pub spawn: Guid,
    /// The `GuardRelay` or `InterestingObject`.
    pub place: Guid,
    pub from: [f32; 3],
    pub to: [f32; 3],
    /// How near he has to come, metres.
    pub near: f32,
}

/// Where characters appear and where they are sent.
#[derive(Debug, Clone, Default, PartialEq)]
pub struct People {
    /// Every `SpawnPoint` with a place: its group, GUID and place.
    pub spawns: Vec<(usize, Guid, [f32; 3])>,
    /// Every post (`GuardRelay` with a place of its own).
    pub posts: Vec<(usize, Guid, [f32; 3])>,
    pub sent: Vec<Sent>,
}

/// Reads the people of some SimGroups.
pub fn people(groups: &[&SimGroup]) -> People {
    let mut out = People::default();
    let at = |g: &SimGroup, o| g.transform(o).map(|m| [m[3][0], m[3][1], m[3][2]]);
    // Who appears with a message, and which template he has.
    let mut by_message: HashMap<u32, Vec<usize>> = HashMap::new();
    let mut by_template: HashMap<Guid, Vec<usize>> = HashMap::new();
    let mut sim_of: HashMap<Guid, Guid> = HashMap::new();
    let mut template_of: HashMap<Guid, Guid> = HashMap::new();
    let mut scenes: HashMap<Guid, ([f32; 3], f32)> = HashMap::new();
    for g in groups {
        for o in &g.objects {
            if let Some(sim) = guid(g, o, class::REQUESTER, 1) {
                sim_of.insert(o.guid, sim);
            }
            if let Some(npc) = guid(g, o, class::SIM_NPC, 1) {
                template_of.insert(o.guid, npc);
            }
            if o.class == class::INTEREST
                && let Some(p) = at(g, o)
            {
                let near = word(g, o, class::INTEREST, 19).map_or(0.5, f32::from_bits);
                scenes.insert(o.guid, (p, near));
            }
        }
    }
    for (k, g) in groups.iter().enumerate() {
        for o in g.objects.iter().filter(|o| o.class == class::SPAWN) {
            let Some(p) = at(g, o) else { continue };
            let n = out.spawns.len();
            out.spawns.push((k, o.guid, p));
            if let Some(m) = string(g, o, class::SPAWN, 6) {
                by_message.entry(string_id(m)).or_default().push(n);
            }
            let sim = guid(g, o, class::SPAWN, 0).and_then(|r| sim_of.get(&r));
            if let Some(sim) = sim {
                by_template.entry(*sim).or_default().push(n);
                if let Some(npc) = template_of.get(sim) {
                    by_template.entry(*npc).or_default().push(n);
                }
            }
        }
    }
    for (k, g) in groups.iter().enumerate() {
        for o in &g.objects {
            let (errand, trigger, place) = match o.class {
                class::GUARD => {
                    if word(g, o, class::GUARD, 3).unwrap_or(0) & POST_IS_HERE != 0 {
                        continue;
                    }
                    let Some(p) = at(g, o) else { continue };
                    out.posts.push((k, o.guid, p));
                    let radius = word(g, o, class::GUARD, 0).map_or(15.0, f32::from_bits);
                    let trigger = string(g, o, class::GUARD, 2);
                    (Errand::Post, trigger, Some((o.guid, p, radius.max(1.0))))
                }
                class::INTEREST_RELAY => {
                    let scene = guid(g, o, class::INTEREST_RELAY, 1);
                    let place = scene.and_then(|s| scenes.get(&s).map(|&(p, n)| (s, p, n)));
                    let trigger = string(g, o, class::INTEREST_RELAY, 0);
                    (Errand::Scene, trigger, place)
                }
                _ => continue,
            };
            let Some((place, to, near)) = place else {
                continue;
            };
            let mut who: Vec<usize> = Vec::new();
            // The one who just appeared is in the data of the message.
            let flags = word(g, o, class::RELAY, 0).unwrap_or(0)
                | match errand {
                    Errand::Post => word(g, o, class::GUARD, 3).unwrap_or(0),
                    Errand::Scene => word(g, o, class::INTEREST_RELAY, 2).unwrap_or(0),
                };
            if flags & 0xA != 0
                && let Some(t) = trigger
            {
                who.extend(by_message.get(&string_id(t)).into_iter().flatten());
            }
            if let Some(target) = guid(g, o, class::RELAY, 2) {
                who.extend(by_template.get(&target).into_iter().flatten());
            }
            who.sort_unstable();
            who.dedup();
            for n in who {
                let (group, spawn, from) = out.spawns[n];
                out.sent.push(Sent {
                    errand,
                    group,
                    spawn,
                    place,
                    from,
                    to,
                    near,
                });
            }
        }
    }
    out
}
