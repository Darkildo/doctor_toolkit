use std::sync::Arc;

use super::*;
use crate::testing::venue::*;
use crate::testing::{self as mini, FRONT, RACKET};
use crate::validate::{self, Params};

struct Game {
    _dir: tempfile::TempDir,
    game: Arc<GameInstance>,
    index: ResourceIndex,
    ws: Workspace,
}

fn game() -> Game {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path();
    mini::write_game(root).unwrap();
    mini::write_languages(root).unwrap();
    mini::write_extra_streams(root).unwrap();
    mini::write_tunable_globals(root).unwrap();
    mini::write_characters(root).unwrap();
    write_venue(root).unwrap();
    let game = Arc::new(GameInstance::open(root).unwrap());
    let (index, errors) = game.build_index(|_| {});
    assert!(errors.is_empty(), "{errors:?}");
    let ws = Workspace::for_game(&game, Some(&root.join("ws"))).unwrap();
    Game {
        _dir: dir,
        game,
        index,
        ws,
    }
}

fn plan() -> VenuePlan {
    serde_json::from_value(serde_json::json!({
        "level": VENUE_CITY,
        "like": VENUE,
        "entrance": [110.0, 1.0, 10.0],
        "name": { "text": "Doctor Garage" },
        "income": 700,
        "guards": 4,
        "host": { "name": { "text": "Vito" }, "health": 3000.0 },
    }))
    .unwrap()
}

impl Game {
    fn create(&mut self, plan: &VenuePlan) -> Result<CreatedVenue> {
        create(&self.game, &self.index, &mut self.ws, None, plan, &|_| {
            false
        })
    }

    fn check(&self, id: i32) -> VenueChecked {
        check(&self.game, &self.index, &self.ws, id, false).unwrap()
    }

    fn groups(&self) -> Vec<CityGroup> {
        city_groups(&self.game, &self.index, &self.ws, VENUE_CITY).unwrap()
    }
}

fn problems(found: &VenueChecked) -> Vec<&'static str> {
    let bad = |i: &&crate::npc::CheckItem| i.status == crate::npc::Status::Problem;
    found.items.iter().filter(bad).map(|i| i.what).collect()
}

#[test]
fn a_stream_of_its_own_has_the_number_in_its_name() {
    for name in [
        "x/venue_110",
        "x/zone7/venue115",
        "x/business_007",
        "x/venue_103_int",
    ] {
        assert!(
            [110, 115, 7, 103].iter().any(|&n| own_stream(name, n)),
            "{name}"
        );
    }
    assert!(!own_stream("x/venue_1100", 110));
    assert!(!own_stream("x/zone1", 1));
    assert!(!own_stream("x/venue_110/zone1", 110));
}

#[test]
fn patterns_are_the_venues_that_can_be_copied_whole() {
    let g = game();
    let list = patterns(&g.game, &g.index, &g.ws, VENUE_CITY).unwrap();
    assert_eq!(list.len(), 2);
    let p = &list[0];
    assert_eq!((p.id, p.host.as_deref()), (VENUE, Some(VENUE_HOST)));
    assert_eq!(p.problems, Vec::<String>::new());
    assert_eq!(p.streams, VENUE_STREAMS[..2]);
    // the Building; its waypoint is in a stream of the venue
    assert_eq!(p.objects, [format!("{}#0:0", VENUE_STREAMS[2])]);
    assert!(p.marker.is_some());
    assert!(!list[1].problems.is_empty());
}

#[test]
fn a_new_venue_is_whole_and_one_operation() {
    let mut g = game();
    // The texts of the miniature game have no name for it.
    assert_eq!(problems(&g.check(VENUE)), ["name"]);
    let made = g.create(&plan()).unwrap();
    assert_eq!(g.ws.operations().len(), 1);
    assert!((FIRST_ID..=LAST_ID).contains(&made.id));
    let found = g.check(made.id);
    assert!(found.ok, "{found:?}");
    assert_eq!(found.level.as_deref(), Some(VENUE_CITY));
    let all: Vec<_> = found.items.iter().map(|i| i.what).collect();
    assert_eq!(
        all,
        [
            "record", "economy", "building", "host", "name", "marker", "interior", "doors"
        ]
    );
    assert_eq!(made.economy.income, 700);
    assert_eq!(made.economy.guards, 4);
    assert_eq!(made.economy.owner, "rosato_carmine");
    assert_eq!(made.economy.ring, Some(4));

    // The host of the copy is the new one, that of the original stays.
    let hosts = hosts(&g.game, &g.ws).unwrap();
    let (new, old) = (&hosts[&made.id], &hosts[&VENUE]);
    assert_eq!(new.name, made.host);
    let mut called = Vec::new();
    let mut moved = Vec::new();
    for c in g.groups() {
        for (o, object) in c.group.objects.iter().enumerate() {
            if let Some(sim) = npc::guid(&c.group, object, class::REQUESTER, 1) {
                called.push((numbers(&c.group, o), sim, c.stream.clone()));
            }
            if object.class == BUILDING && numbers(&c.group, o).contains(&made.id) {
                assert_eq!(c.stream, made.streams[0]);
                let message = npc::string(&c.group, object, BUILDING, 25).unwrap();
                assert_eq!(message, format!("v{}_strat_007_player_owned", made.id));
                assert_eq!(
                    npc::guid(&c.group, object, BUILDING, 5)
                        .unwrap()
                        .to_string(),
                    made.guid
                );
                moved.push(c.group.transform(object).unwrap()[3]);
            }
        }
    }
    assert_eq!(moved, [[110.0, 1.0, 15.0, 1.0]]);
    assert!(called.contains(&([made.id].into(), new.sim, made.streams[1].clone())));
    assert!(called.contains(&([VENUE].into(), old.sim, VENUE_STREAMS[1].into())));

    // The ring counts the new racket.
    let table = economy::strategy_table(&g.game, Some(&g.ws)).unwrap().table;
    let ring = table.rings.iter().find(|r| r.id() == 4).unwrap();
    assert_eq!(ring.word(crate::resource::trb::ring::VENUES), 4);

    let report = validate::validate(&g.game, &g.index, &g.ws, &Params::default()).unwrap();
    let about: Vec<_> = report
        .errors
        .iter()
        .chain(&report.warnings)
        .filter(|f| f.check == validate::Check::Venues)
        .collect();
    assert!(about.is_empty(), "{about:?}");

    g.ws.undo().unwrap();
    assert!(g.ws.is_empty());
}

#[test]
fn a_second_venue_gets_another_number() {
    let mut g = game();
    let first = g.create(&plan()).unwrap();
    let second = g.create(&plan()).unwrap();
    assert_ne!(first.id, second.id);
    for id in [first.id, second.id] {
        assert_eq!(problems(&g.check(id)), Vec::<&str>::new(), "{id}");
    }
}

#[test]
fn what_cannot_be_made_leaves_nothing() {
    let mut g = game();
    let refused = |g: &mut Game, change: &dyn Fn(&mut VenuePlan), says: &str| {
        let mut p = plan();
        change(&mut p);
        let error = g.create(&p).unwrap_err().to_string();
        assert!(error.contains(says), "{error}");
        assert!(g.ws.is_empty(), "{says}");
    };
    refused(&mut g, &|p| p.like = MIXED_VENUE, "mixed with the district");
    refused(&mut g, &|p| p.like = 99, "no venue 99");
    refused(&mut g, &|p| p.id = Some(RACKET), "already in");
    refused(&mut g, &|p| p.id = Some(MIXED_VENUE), "the host of venue 8");
    refused(&mut g, &|p| p.name.text.clear(), "needs a name");
    refused(&mut g, &|p| p.owner = Some("nobody".into()), "not a family");
    refused(&mut g, &|p| p.ring = Some(9), "no crime ring 9");
    refused(&mut g, &|p| p.entrance[1] = f32::NAN, "not a finite point");
    let talk = Conversation {
        greeting: Some(Text {
            text: "Yes?".into(),
            ..Default::default()
        }),
        ..Default::default()
    };
    refused(
        &mut g,
        &|p| p.host.conversation = Some(talk.clone()),
        "the dialogues",
    );
}

/// Its workspace over a game that has the venue already: the building is
/// there once.
#[test]
fn a_new_venue_in_the_game_files_is_there_once() {
    let mut g = game();
    let made = g.create(&plan()).unwrap();
    g.ws.apply(&g.game, Default::default()).unwrap();
    let game = Arc::new(GameInstance::open(g.game.root()).unwrap());
    let index = game.build_index(|_| {}).0;
    let empty = Workspace::for_game(&game, Some(&g._dir.path().join("other"))).unwrap();
    for ws in [&g.ws, &empty] {
        let found = check(&game, &index, ws, made.id, false).unwrap();
        assert!(found.ok, "{found:?}");
    }
}

/// A copy of the place alone, as `level copy-zone` makes it, is not a venue
/// that can be taken: the check says what is missing.
#[test]
fn the_check_names_what_a_bare_copy_lacks() {
    let mut g = game();
    copy_zone(
        &g.game,
        &g.index,
        &mut g.ws,
        &ZoneCopy {
            from: VENUE_STREAMS[..2].iter().map(|s| (*s).to_owned()).collect(),
            to: "gf2/vegas/new/bare".into(),
            parent: "gf2/vegas/local".into(),
            level: VENUE_CITY.into(),
            offset: [50.0, 0.0, 0.0],
            venue: Some((VENUE, 400)),
            prefix: None,
            also: Vec::new(),
            owner: None,
            follow: Vec::new(),
        },
        &|_| false,
    )
    .unwrap();
    let found = g.check(400);
    assert_eq!(
        problems(&found),
        ["economy", "building", "host", "name", "marker"]
    );
    let host = found.items.iter().find(|i| i.what == "host").unwrap();
    assert!(
        host.text.contains(&format!("host of venue {VENUE}")),
        "{host:?}"
    );
    let report = validate::validate(&g.game, &g.index, &g.ws, &Params::default()).unwrap();
    let ours = |f: &&validate::Finding| f.check == validate::Check::Venues;
    assert_eq!(report.warnings.iter().filter(ours).count(), 5);
    assert_eq!(report.errors.iter().filter(ours).count(), 0);
}

/// A plain point of the map is no racket: nothing is missing in it.
#[test]
fn a_venue_of_the_table_of_another_level_is_found() {
    let g = game();
    let found = g.check(FRONT);
    assert_eq!(found.level.as_deref(), Some(mini::GLOBALS));
    assert!(check(&g.game, &g.index, &g.ws, 999, false).is_err());
}
