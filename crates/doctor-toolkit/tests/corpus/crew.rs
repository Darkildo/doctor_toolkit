//! Stage 82: the made men of the player's family as the SimGroups hold them
//! (docs/analysis/crew.md §2–§4, §10).

use std::collections::{BTreeMap, BTreeSet};

use doctor_toolkit::game::GameInstance;
use doctor_toolkit::hash::string_id;
use doctor_toolkit::logic_graph::{ScopeSpec, scope};
use doctor_toolkit::resource::simgroup::Value;

/// A GUID as a map key.
type Key = [u8; 16];

/// The recruits: 81 `CommonNPC` templates named `NPC_CRW_0001`…`0081`, each
/// with a `SimNpc` of its own; the hash of the text of the name is
/// `sdbm("name_" + NPC.2)`; the specialties are bits 0x04…0x80 of
/// `NPCCrewComponent.0`; every template belongs to the family `corleone`, with
/// rank 1 (the bruisers: 3). The game places 74 of them in the world with 80
/// `SpecificNpcRequester` objects and has 20 `AddPlayerFamilyMember` objects
/// with ranks 3…5; `UnlockCheck` guards the recruits of the add-ons.
#[test]
fn recruits_and_who_points_at_them() {
    let Some(dir) = super::game_dir() else { return };
    let game = GameInstance::open(&dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let locations = scope::groups(&game, &index, &ScopeSpec::Game).unwrap();
    let (loaded, errors) = scope::load(&game, None, &locations);
    assert!(errors.is_empty(), "{:?}", errors.first());

    let class = |name: &str| string_id(name);
    let (npc, crew, sentient, sim_npc) = (
        class("NPC"),
        class("NPCCrewComponent"),
        class("Sentient"),
        class("SimNpc"),
    );
    let (requester, add_member, unlock) = (
        class("SpecificNpcRequester"),
        class("AddPlayerFamilyMember"),
        class("UnlockCheck"),
    );

    // Templates by GUID: name, specialties.
    let mut templates: BTreeMap<Key, (String, u32)> = BTreeMap::new();
    let mut sims: BTreeMap<Key, Key> = BTreeMap::new();
    let mut requested: Vec<Key> = Vec::new();
    let mut added: Vec<(Key, i32, i32)> = Vec::new();
    let mut unlock_checks = Vec::new();
    let mut crew_words = BTreeMap::new();
    for g in &loaded {
        for o in &g.group.objects {
            let attr = |packet: u32, i: u16| {
                g.group
                    .object_packets(o)
                    .find(|p| p.class.0 == packet)
                    .and_then(|p| p.attrs.iter().find(|a| a.index == i))
                    .map(|a| &a.value)
            };
            let int = |packet: u32, i: u16| match attr(packet, i) {
                Some(Value::Int(n)) => *n,
                _ => 0,
            };
            if g.group.object_packets(o).any(|p| p.class.0 == crew) {
                assert_eq!(o.class, class("CommonNPC"));
                assert!(matches!(attr(crew, 1), Some(Value::Float(f)) if *f == 100.0));
                // Keep absence separate from an explicit zero. Mask out only
                // the six specialty bits, leaving both recruitment flags.
                let flags = match attr(crew, 0) {
                    None => None,
                    Some(Value::Int(n)) => Some(*n & !0xFC),
                    other => panic!("unexpected NPCCrewComponent.0: {other:?}"),
                };
                *crew_words.entry(flags).or_insert(0) += 1;
            }
            if let Some(Value::String(name)) = attr(npc, 2)
                && name.starts_with("NPC_CRW_")
            {
                assert_eq!(g.stream.replace('\\', "/"), "gf2/globals_global", "{name}");
                let Some(Value::Hash(text)) = attr(npc, 18) else {
                    panic!("{name}: no hash of the name")
                };
                assert_eq!(
                    text.0,
                    string_id(&format!("name_{}", name.to_lowercase())),
                    "{name}"
                );
                let Some(Value::Hash(family)) = attr(sentient, 2) else {
                    panic!("{name}: no family")
                };
                assert_eq!(family.0, string_id("corleone"), "{name}");
                let word = int(crew, 0) as u32;
                // Rank 1, but 3 for the eleven who are bruisers and nothing else.
                let rank = if word & 0xFC == 0x80 { 3 } else { 1 };
                assert_eq!(int(sentient, 1), rank, "{name}: rank");
                assert_eq!(word & !0xFC, 0x101, "{name}: bits besides the specialties");
                assert_ne!(word & 0xFC, 0, "{name}: no specialty");
                templates.insert(o.guid.0, (name.clone(), word & 0xFC));
            }
            if o.class == sim_npc
                && let Some(Value::Guid(template)) = attr(sim_npc, 1)
            {
                sims.insert(o.guid.0, template.0);
            }
            if o.class == requester
                && let Some(Value::Guid(sim)) = attr(requester, 1)
            {
                requested.push(sim.0);
            }
            if o.class == add_member {
                let Some(Value::Guid(sim)) = attr(add_member, 1) else {
                    panic!("AddPlayerFamilyMember without a SimNpc")
                };
                added.push((sim.0, int(add_member, 2), int(add_member, 3)));
            }
            if o.class == unlock {
                unlock_checks.push(int(unlock, 2));
            }
        }
    }

    assert_eq!(
        crew_words,
        BTreeMap::from([(None, 3327), (Some(0), 12), (Some(0x101), 93)])
    );

    let names: Vec<&str> = templates.values().map(|(n, _)| n.as_str()).collect();
    let expected: Vec<String> = (1..=81).map(|n| format!("NPC_CRW_{n:04}")).collect();
    let mut sorted = names.clone();
    sorted.sort_unstable();
    assert_eq!(sorted, expected);
    // One, two or four specialties.
    let mut by_count = BTreeMap::new();
    for (_, bits) in templates.values() {
        *by_count.entry(bits.count_ones()).or_insert(0) += 1;
    }
    assert_eq!(
        by_count.into_iter().collect::<Vec<_>>(),
        [(1, 66), (2, 14), (4, 1)]
    );

    // Every template has exactly one SimNpc.
    let crew_sims: BTreeMap<Key, Key> = sims
        .into_iter()
        .filter(|(_, template)| templates.contains_key(template))
        .collect();
    assert_eq!(crew_sims.len(), 81);
    assert_eq!(crew_sims.values().collect::<BTreeSet<_>>().len(), 81);

    let placed: Vec<&Key> = requested
        .iter()
        .filter(|g| crew_sims.contains_key(*g))
        .collect();
    assert_eq!(placed.len(), 80);
    assert_eq!(placed.iter().collect::<BTreeSet<_>>().len(), 74);

    assert_eq!(added.len(), 20);
    for (sim, rank, specialties) in &added {
        assert!(
            crew_sims.contains_key(sim),
            "AddPlayerFamilyMember of a stranger"
        );
        assert!((3..=5).contains(rank), "rank {rank}");
        assert!(
            *specialties != 0 && specialties & !0xFC == 0,
            "specialties {specialties:#x}"
        );
    }
    unlock_checks.sort_unstable();
    assert_eq!(unlock_checks, [0, 0, 1, 1]);
}

#[test]
fn family_catalog_keeps_recruits_and_story_doubles_separate() {
    use doctor_toolkit::{
        npc::{
            BaseKind,
            families::{self, Kind},
        },
        save::CORLEONE,
        workspace::Workspace,
    };
    let Some(dir) = super::game_dir() else { return };
    let temp = tempfile::tempdir().unwrap();
    let game = GameInstance::open(dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let ws = Workspace::for_game(&game, Some(temp.path())).unwrap();
    let catalog = families::Catalog::read(&game, &index, &ws, "en").unwrap();
    assert_eq!(catalog.families.len(), 28);
    assert_eq!(
        catalog
            .families
            .iter()
            .filter(|f| f.kind == Kind::Rival)
            .count(),
        5
    );
    assert_eq!(catalog.family(CORLEONE).unwrap().kind, Kind::Player);
    assert_eq!(
        catalog
            .people
            .iter()
            .filter(|p| p.family == CORLEONE && p.kind == BaseKind::Recruit)
            .count(),
        81
    );
    let rivals: Vec<_> = catalog
        .people
        .iter()
        .filter(|p| p.family == string_id("rosato_carmine") && p.kind == BaseKind::Other)
        .collect();
    assert_eq!(rivals.len(), 2);
    assert_ne!(rivals[0].sim, rivals[1].sim);
    assert_ne!(rivals[0].template, rivals[1].template);
    assert!(rivals.iter().all(|p| p.rank == Some(7)));
    assert!(catalog.draft(CORLEONE).members.is_empty());
    let carmine = catalog.draft(string_id("rosato_carmine"));
    assert_eq!(carmine.members.len(), 4);
    assert!(
        carmine
            .check(&catalog, None)
            .iter()
            .any(|f| f.problem == families::Problem::MissingDon)
    );
    if let Some(path) = std::env::var_os("EARS_GF2_FAMILY_SAVE") {
        let path = std::path::Path::new(&path);
        let before = std::fs::read(path).unwrap();
        let save = families::read_save(path).unwrap();
        for family in &save.families {
            let tree = catalog.snapshot(&save, family.name.0).unwrap();
            assert_eq!(tree.members.len(), family.member_records.len());
            assert!(tree.members.iter().all(|m| m.superior.is_none()));
            for member in &family.member_records {
                let person = catalog.person(member.guid).unwrap();
                assert_eq!(person.family, family.name.0);
            }
        }
        assert_eq!(std::fs::read(path).unwrap(), before);
    }
}

#[test]
fn family_recruit_preview_checks_references_and_preserves_every_other_field() {
    use doctor_toolkit::{
        npc::families::{Catalog, recruit},
        resource::simgroup::Guid,
        save::CORLEONE,
        workspace::Workspace,
    };

    let Some(dir) = super::game_dir() else { return };
    let temp = tempfile::tempdir().unwrap();
    let game = GameInstance::open(dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let mut ws = Workspace::for_game(&game, Some(temp.path())).unwrap();
    let catalog = Catalog::read(&game, &index, &ws, "en").unwrap();
    let recruit = catalog
        .people
        .iter()
        .find(|p| p.designer == "NPC_CRW_0006")
        .unwrap();
    let mut tree = catalog.draft(CORLEONE);
    tree.add(recruit).unwrap();
    let unchanged = recruit::preview(&game, &ws, &tree, 0).unwrap();
    assert_eq!(unchanged.before, unchanged.after);
    assert!(recruit::apply(&game, &mut ws, &tree, 0, &unchanged).is_err());
    let alt_gun = catalog
        .guns
        .iter()
        .find(|(id, _)| Some(*id) != recruit.weapon)
        .unwrap()
        .0;
    let m = &mut tree.members[0];
    m.specialties = 0x40 | 0x08;
    m.licence = Some(if recruit.licence == Some(3) { 1 } else { 3 });
    m.weapon = Some(alt_gun);
    m.rank = 5;
    m.active = true;
    m.place = Some(6);
    let preview = recruit::preview(&game, &ws, &tree, 0).unwrap();
    assert_eq!(preview.template, recruit.template);
    assert_eq!(preview.sim, recruit.sim);
    assert_eq!(preview.before.specialties, recruit.specialties);
    assert!(!preview.before.hired_message.is_empty());
    assert_eq!(preview.after.hired_message, "");
    assert_eq!(preview.after.specialties, 0x48);
    assert_eq!(Some(preview.after.licence), tree.members[0].licence);
    assert_eq!(preview.after.weapon, Some(alt_gun));
    for field in 0..6 {
        let mut bad = tree.clone();
        let m = &mut bad.members[0];
        match field {
            0 => {
                m.sim = catalog
                    .people
                    .iter()
                    .find(|p| p.family == string_id("rosato_carmine"))
                    .unwrap()
                    .sim
            }
            1 => m.weapon = Some(recruit.sim),
            2 => m.weapon = Some(Guid([0xFF; 16])),
            3 => m.licence = Some(255),
            4 => m.specialties = 0,
            _ => m.specialties = u32::MAX,
        }
        assert!(
            recruit::preview(&game, &ws, &bad, 0).is_err(),
            "bad field {field}"
        );
    }
    let mut edited = tree.clone();
    edited.members[0].specialties = 0x20;
    assert!(recruit::apply(&game, &mut ws, &edited, 0, &preview).is_err());
    assert_eq!(ws.head(), 0);
    recruit::apply(&game, &mut ws, &tree, 0, &preview).unwrap();
    assert_eq!(ws.head(), 1);
    assert!(recruit::apply(&game, &mut ws, &tree, 0, &preview).is_err());
    let current = Catalog::read(&game, &index, &ws, "en").unwrap();
    let updated = current.person(recruit.sim).unwrap();
    assert_eq!(updated.rank, recruit.rank);
    assert_eq!(updated.family, recruit.family);
    assert_eq!(updated.specialties, 0x48);
    assert_eq!(updated.weapon, Some(alt_gun));
    assert_eq!(updated.licence, Some(preview.after.licence));
    assert!(ws.undo().unwrap().is_some());
    assert_eq!(recruit::preview(&game, &ws, &tree, 0).unwrap(), preview);
    assert!(ws.redo().unwrap().is_some());
    assert_eq!(
        recruit::preview(&game, &ws, &tree, 0).unwrap().before,
        preview.after
    );
}

#[test]
fn family_links_name_exact_requesters_and_scripted_hires() {
    use doctor_toolkit::{
        npc::{BaseKind, families::Catalog},
        save::CORLEONE,
        workspace::Workspace,
    };
    let Some(dir) = super::game_dir() else { return };
    let temp = tempfile::tempdir().unwrap();
    let game = GameInstance::open(dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let ws = Workspace::for_game(&game, Some(temp.path())).unwrap();
    let catalog = Catalog::read(&game, &index, &ws, "en").unwrap();
    let links = catalog.references(&game, &ws).unwrap();
    let mut placed = 0;
    let mut requests = 0;
    let mut hires = 0;
    for p in catalog
        .people
        .iter()
        .filter(|p| p.family == CORLEONE && p.kind == BaseKind::Recruit)
    {
        let count = |class: &str| {
            links
                .to(p.sim)
                .iter()
                .filter(|r| r.class.eq_ignore_ascii_case(class))
                .count()
        };
        let requesters = count("SpecificNpcRequester");
        placed += usize::from(requesters > 0);
        requests += requesters;
        hires += count("AddPlayerFamilyMember");
        assert!(
            links
                .to(p.template)
                .iter()
                .any(|r| r.class.eq_ignore_ascii_case("SimNpc"))
        );
        assert!(p.dialogue.is_some());
    }
    assert_eq!((placed, requests, hires), (74, 80, 20));
    assert_eq!(ws.head(), 0);
}

#[test]
fn family_influence_keeps_city_strategy_and_saved_owners_separate() {
    use doctor_toolkit::{
        npc::families::{self, influence::Map},
        save::{SaveFile, buildings},
        workspace::Workspace,
    };
    let Some(dir) = super::game_dir() else { return };
    let temp = tempfile::tempdir().unwrap();
    let game = GameInstance::open(dir).unwrap();
    let ws = Workspace::for_game(&game, Some(temp.path())).unwrap();
    let map = Map::read(&game, &ws).unwrap();
    assert!(map.unmapped.is_empty());
    assert_eq!(map.sites.len(), 113);
    assert_eq!(
        map.sites.iter().filter(|s| s.strategy.is_some()).count(),
        42
    );
    assert_eq!(map.sites.iter().filter(|s| s.point.is_none()).count(), 7);
    let queens = map.sites.iter().find(|s| s.id == 16).unwrap();
    assert_eq!(queens.level, "gf2/queens");
    assert_eq!(queens.city_owner, 0);
    assert_eq!(
        queens.strategy.as_ref().unwrap().owner,
        string_id("rosato_carmine")
    );
    let cuba = map.sites.iter().find(|s| s.id == 19).unwrap();
    assert_eq!(cuba.level, "gf2/cuba");
    assert_ne!(cuba.city_owner, 0);
    assert_ne!(cuba.city_owner, cuba.strategy.as_ref().unwrap().owner);
    if let Some(path) = std::env::var_os("EARS_GF2_FAMILY_SAVE") {
        let path = std::path::Path::new(&path);
        let data = std::fs::read(path).unwrap();
        let file = SaveFile::parse(&data).unwrap();
        let source = buildings(&file.chunk_named("buildings").unwrap().data).unwrap();
        let owners = families::read_snapshot(path).unwrap().owners.unwrap();
        assert_eq!(owners.len(), source.buildings.len());
        for b in &source.buildings {
            let record = owners.get(&(b.id as i32)).unwrap();
            assert_eq!(record.current, b.owner.0);
            assert_eq!(record.first, b.first_owner.0);
        }
        assert_eq!(std::fs::read(path).unwrap(), data);
    }
    assert_eq!(ws.head(), 0);
}

#[test]
fn family_defense_stages_both_tables_after_confirmation_in_one_step() {
    use doctor_toolkit::{
        npc::families::influence::{
            Map,
            defense::{self, Defense},
        },
        save::CORLEONE,
        workspace::Workspace,
    };
    let Some(dir) = super::game_dir() else { return };
    let temp = tempfile::tempdir().unwrap();
    let game = GameInstance::open(dir).unwrap();
    let mut ws = Workspace::for_game(&game, Some(temp.path())).unwrap();
    let map = Map::read(&game, &ws).unwrap();
    let site = map.sites.iter().find(|s| s.id == 16).unwrap();
    let before = site.starting_defense().unwrap();
    let desired = Defense {
        owner: CORLEONE,
        guards: 3,
        max_guards: 5,
    };
    let blocked = map
        .sites
        .iter()
        .find(|s| s.strategy.is_some() && s.kind == 6)
        .unwrap();
    assert!(blocked.starting_defense().is_none());
    assert!(defense::preview(&game, &ws, blocked.id, desired).is_err());
    assert!(defense::preview(&game, &ws, 16, before).is_err());
    assert!(
        defense::preview(
            &game,
            &ws,
            16,
            Defense {
                owner: 0,
                ..desired
            }
        )
        .is_err()
    );
    assert!(
        defense::preview(
            &game,
            &ws,
            16,
            Defense {
                guards: 61,
                ..desired
            }
        )
        .is_err()
    );
    let preview = defense::preview(&game, &ws, 16, desired).unwrap();
    assert_eq!(preview.city_owner, 0);
    assert_eq!(preview.before.owner, string_id("rosato_carmine"));
    assert_eq!(preview.after.owner, CORLEONE);
    assert!(
        preview
            .budgets
            .iter()
            .any(|(a, b)| a.family == CORLEONE && b.guards > a.guards)
    );
    let mut stale = preview.clone();
    stale.budgets.clear();
    assert!(defense::apply(&game, &mut ws, &stale).is_err());
    assert_eq!(ws.head(), 0);
    defense::apply(&game, &mut ws, &preview).unwrap();
    assert!(defense::apply(&game, &mut ws, &preview).is_err());
    assert_eq!(ws.head(), 1);
    assert_eq!(ws.changes().count(), 2);
    let next = Map::read(&game, &ws).unwrap();
    for (a, b) in map.sites.iter().zip(&next.sites) {
        if a.id == 16 {
            assert_eq!(b.city_owner, CORLEONE);
            assert_eq!(b.strategy.as_ref(), Some(&preview.after));
        } else {
            assert_eq!(b.city_owner, a.city_owner);
            assert_eq!(b.strategy, a.strategy);
        }
        assert_eq!(a.kind, b.kind);
        assert_eq!(a.guid, b.guid);
    }
    assert!(ws.undo().unwrap().is_some());
    assert_eq!(ws.changes().count(), 0);
    assert_eq!(defense::preview(&game, &ws, 16, desired).unwrap(), preview);
    assert!(ws.redo().unwrap().is_some());
    assert_eq!(ws.changes().count(), 2);
}

#[test]
fn family_map_uses_real_vehicle_links_in_each_campaign_city() {
    use doctor_toolkit::{
        npc::families::influence::{CITIES, roads},
        workspace::Workspace,
    };
    let Some(dir) = super::game_dir() else { return };
    let temp = tempfile::tempdir().unwrap();
    let game = GameInstance::open(dir).unwrap();
    let (index, _) = game.build_index(|_| {});
    let ws = Workspace::for_game(&game, Some(temp.path())).unwrap();
    let layers = roads::read(&game, &index, &ws);
    for (city, roads) in CITIES.into_iter().zip(layers) {
        eprintln!(
            "{city} {} lanes, {} skipped",
            roads.segments.len(),
            roads.skipped
        );
        assert!(roads.segments.len() > 500);
        assert!(
            roads
                .segments
                .iter()
                .flatten()
                .flatten()
                .all(|v| v.is_finite())
        );
        assert!(roads.segments.iter().all(|[a, b]| a != b));
    }
    assert_eq!(ws.head(), 0);
}
