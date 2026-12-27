//! Evidence for the release report, never a filter for the logic checker.
//! A front has one strategy input, two status outputs and one guard
//! notification shared by the two posts. Other uses stay ordinary messages.
use super::*;
use crate::{
    logic_graph::check::ProblemKind,
    resource::{
        bricknmortar::{TYPE_BRICKNMORTARRES, VenueTable},
        trb::{TYPE_TRB, TrbTable, VenueRow},
    },
};

#[derive(Default)]
pub(crate) struct Notices(HashMap<String, (String, ProblemKind, i32)>);

impl Notices {
    pub(crate) fn venue(&self, name: &str, kind: ProblemKind, groups: &[String]) -> Option<i32> {
        let (key, expected, id) = self.0.get(name)?;
        (kind == *expected && groups == std::slice::from_ref(key)).then_some(*id)
    }

    /// The caller has already checked every new venue (no broken marker,
    /// host, city registration or strategy link). Require that both rows
    /// are new, and that the actual references match in the added group.
    pub(crate) fn read(game: &GameInstance, ws: &Workspace) -> Option<Self> {
        let original = |level: &str, ty: u32| {
            let mut rows = ws
                .changes()
                .filter(|c| c.key.type_id == ty && c.key.stream == level);
            let c = rows.next()?;
            if c.is_added() || c.removed || c.made_on.is_some() || rows.next().is_some() {
                return None;
            }
            ws.original_data(&c.key).ok()?
        };
        const CITY: &str = "gf2/queens";
        let old_city = VenueTable::parse(&original(CITY, TYPE_BRICKNMORTARRES)?).ok()?;
        let old_strategy = TrbTable::parse(&original(economy::STREAM, TYPE_TRB)?).ok()?;
        let city = city_venues(game, ws, CITY).ok()?.table;
        let strategy = economy::strategy_table(game, Some(ws)).ok()?.table;
        let owners = hosts(game, ws).ok()?;
        let mut out = Self::default();
        for change in ws.changes().filter(|c| {
            c.is_added()
                && !c.removed
                && c.key.type_id == TYPE_SIMGROUP
                && ws
                    .new_stream(&c.key.stream)
                    .is_some_and(|s| s.parent == "gf2/queens/local")
        }) {
            let group = SimGroup::parse(&ws.data(&change.key).ok()??).ok()?;
            for b in group.objects.iter().filter(|o| o.class == BUILDING) {
                let Some(id) = npc::word(&group, b, BUILDING, 0).map(|id| id as i32) else {
                    continue;
                };
                if !(FIRST_ID..=996).contains(&id)
                    || old_city.find(id).is_some()
                    || old_strategy.venue(id).is_some()
                {
                    continue;
                }
                let (Some(v), Some(row), Some(host)) =
                    (city.find(id), strategy.venue(id), owners.get(&id))
                else {
                    continue;
                };
                if let Some(names) = confirmed(&group, v, &row, host.sim) {
                    for (n, name) in names.into_iter().enumerate() {
                        let kind = if n == 0 {
                            ProblemKind::HeardNeverSent
                        } else {
                            ProblemKind::SentNeverHeard
                        };
                        if out
                            .0
                            .insert(name, (change.key.to_string(), kind, id))
                            .is_some()
                        {
                            return None;
                        }
                    }
                }
            }
        }
        Some(out)
    }
}

/// Check the exact fields and links produced by `entities`. Counting all
/// matching strings also rejects an unrelated object reusing an output.
fn confirmed(g: &SimGroup, v: &Venue, row: &VenueRow, sim: Guid) -> Option<[String; 4]> {
    let id = v.id;
    if v.kind != 0
        || row.id != id
        || row.ring.is_some()
        || row.city != v.city
        || row.owner != v.owner
        || row.max_guards != 2
    {
        return None;
    }
    let one = |class, packet| {
        let mut objects = g
            .objects
            .iter()
            .filter(|o| o.class == class && npc::word(g, o, packet, 0) == Some(id as u32));
        let o = objects.next()?;
        objects.next().is_none().then_some(o)
    };
    let b = one(BUILDING, BUILDING)?;
    let host = one(class::REQUESTER, NPC_REQUESTER)?;
    let guards = one(string_id("GangsterNpcRequester"), NPC_REQUESTER)?;
    if npc::guid(g, b, BUILDING, 5)?.to_string() != v.guid
        || npc::word(g, b, BUILDING, 3)? != v.city
        || npc::word(g, b, BUILDING, 4)? != v.owner
        || npc::guid(g, host, host.class, 1)? != sim
        || npc::word(g, guards, guards.class, 0)? != 1
        || host.guid == guards.guid
    {
        return None;
    }
    let names = [
        format!("strat_venue_{id:03}_takeover"),
        format!("front_{id}_owned"),
        format!("front_{id}_host"),
        format!("front_{id}_guard"),
    ];
    let hashes = names.each_ref().map(|name| string_id(name));
    let mut counts = [0usize; 4];
    let mut identities = HashSet::new();
    for o in &g.objects {
        if !identities.insert(o.guid) {
            return None;
        }
        let post = o.class == string_id("SpawnPoint")
            && matches!(npc::guid(g, o, o.class, 0), Some(id) if id == host.guid || id == guards.guid);
        let mut matched = false;
        for p in g.object_packets(o) {
            for attr in &p.attrs {
                let Value::String(name) = &attr.value else {
                    continue;
                };
                let Some(n) = hashes.iter().position(|&h| h == string_id(name)) else {
                    continue;
                };
                if p.class.0 != o.class || name != &names[n] {
                    return None;
                }
                if n < 2 {
                    if o.guid != b.guid || o.class != BUILDING || attr.index != [23, 25][n] {
                        return None;
                    }
                } else {
                    if !post
                        || matched
                        || attr.index != 6
                        || g.transform(o).is_none()
                        || npc::guid(g, o, o.class, 0)?
                            != if n == 2 { host.guid } else { guards.guid }
                    {
                        return None;
                    }
                    matched = true;
                }
                counts[n] += 1;
            }
        }
        if post && !matched {
            return None;
        }
    }
    (counts == [1, 1, 1, 2]).then_some(names)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::testing as mini;

    #[test]
    fn exact_event_origin_and_direction_are_required() {
        use ProblemKind::*;
        let key = "market".to_owned();
        let name = "front_710_guard";
        let entries = Notices(HashMap::from([(
            name.to_owned(),
            (key.clone(), SentNeverHeard, 710),
        )]));
        let group = std::slice::from_ref(&key);
        assert_eq!(entries.venue(name, SentNeverHeard, group), Some(710));
        for kind in [HeardNeverSent, HashCollision, HashCollisionInEdit] {
            assert_eq!(entries.venue(name, kind, group), None);
        }
        assert_eq!(entries.venue(name, SentNeverHeard, &["extra".into()]), None);
        assert_eq!(
            entries.venue(name, SentNeverHeard, &[key, "extra".into()]),
            None
        );
    }

    #[test]
    fn familiar_names_alone_do_not_prove_a_front() {
        let dir = tempfile::tempdir().unwrap();
        let root = dir.path();
        mini::write_game(root).unwrap();
        mini::write_extra_streams(root).unwrap();
        mini::write_tunable_globals(root).unwrap();
        let game = GameInstance::open(root).unwrap();
        let ws = Workspace::for_game(&game, Some(&root.join("ws"))).unwrap();
        let mut v = city_venues(&game, &ws, mini::GLOBALS)
            .unwrap()
            .table
            .find(mini::FRONT)
            .unwrap()
            .clone();
        let mut row = economy::strategy_table(&game, Some(&ws))
            .unwrap()
            .table
            .venue(mini::FRONT)
            .unwrap();
        let project = Project::brooklyn().unwrap();
        let campaign = Campaign::brooklyn().unwrap();
        let site = &campaign.preview(&project).unwrap().businesses[0];
        let lot = campaign.businesses[0]
            .at
            .resolve(&project, Purpose::Business)
            .unwrap();
        v.id = site.id;
        row.id = site.id;
        row.guards = site.guards;
        row.max_guards = 2;
        row.placed_guards = site.guards;
        let mut g = SimGroup::empty();
        let sim = Guid([12; 16]);
        entities(&ws, &mut g, lot, &v, site, sim, &HashSet::new()).unwrap();
        assert_eq!(
            confirmed(&g, &v, &row, sim).unwrap(),
            [
                "strat_venue_710_takeover",
                "front_710_owned",
                "front_710_host",
                "front_710_guard"
            ]
        );
        assert!(confirmed(&g, &v, &row, Guid([13; 16])).is_none());
        let index = |class| g.objects.iter().position(|o| o.class == class).unwrap();
        let b = index(BUILDING);
        let guards = index(string_id("GangsterNpcRequester"));
        let spawn = string_id("SpawnPoint");
        let post = g.objects.iter().rposition(|o| o.class == spawn).unwrap();
        let host = g.objects[index(class::REQUESTER)].guid;
        for (i, attr, value) in [
            (b, 5, G(sim)),
            (b, 23, S("strat_venue_711_takeover".into())),
            (b, 25, S("front_711_owned".into())),
            (guards, 0, I(0)),
            (post, 0, G(host)),
            (post, 6, S("front_710_host".into())),
        ] {
            let mut broken = g.clone();
            broken
                .set_class_attr(i, g.objects[i].class, attr, Some(value))
                .unwrap();
            assert!(confirmed(&broken, &v, &row, sim).is_none(), "{i}.{attr}");
        }
        let mut unrelated = g.clone();
        let i = place(&ws, &mut unrelated, "TriggerAuto", None, &HashSet::new()).unwrap();
        unrelated
            .set_class_attr(
                i,
                string_id("TriggerAuto"),
                0,
                Some(S("front_710_owned".into())),
            )
            .unwrap();
        assert!(confirmed(&unrelated, &v, &row, sim).is_none());
        row.owner ^= 1;
        assert!(confirmed(&g, &v, &row, sim).is_none());
    }
}
